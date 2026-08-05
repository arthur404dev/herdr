#[cfg(unix)]
use std::ffi::{CStr, CString};
use std::fmt;
#[cfg(any(unix, windows))]
use std::fs;
use std::fs::File;
use std::io::Write;
#[cfg(any(unix, windows))]
use std::io::{Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::Path;
use std::path::PathBuf;

use prost::Message;
use sha2::{Digest, Sha256};
#[cfg(any(unix, windows))]
use tracing::warn;

use crate::protocol::axis_link_v1::generated::{
    ActivatedSequence, SignedUpdateManifest, UpdateArtifactIdentity, UpdateChannel,
    UpdateJournalEvent, UpdateJournalRecord, UpdatePhase, UpdateStatusState, UpdateTransaction,
};
use crate::protocol::axis_link_v1::update_manifest_verifier::{
    configured_update_manifest_verifier, ConfiguredUpdateManifestKeyPolicy,
    ConfiguredUpdateManifestKeyState, UpdateManifestKeyPolicy, UpdateManifestKeyState,
    UpdateManifestVerifier,
};

const FORMAT_VERSION: u32 = 1;
const MAX_RECORD_BYTES: usize = 65_536;
const MAX_JOURNAL_BYTES: u64 = 64 * 1024 * 1024;
const ZERO_HASH: [u8; 32] = [0; 32];
const JOURNAL: &str = "update.journal";
const ACTIVE_TRANSACTION: &str = "active-transaction.pb";
const COORDINATOR_LOCK: &str = "coordinator.lock";
const MAX_PARTICIPANTS: usize = 4096;
const MAX_PARTICIPANT_ID_BYTES: usize = 256;
const STAGED_INDEX: &str = "staged-artifacts.pb";
const MAX_STAGED_ARTIFACTS: usize = 64;
const MAX_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;
const STAGED_FORMAT_VERSION: u32 = 1;
const ACTIVE_RELEASE: &str = "active-release.pb";
const PRIOR_RELEASE: &str = "prior-release.pb";
const INSTALLED_FORMAT_VERSION: u32 = 1;
const RELEASE_KEY_STATE: &str = "release-key-state.pb";
const RELEASE_KEY_STATE_FORMAT_VERSION: u32 = 1;

#[derive(Debug)]
pub(crate) enum UpdateError {
    Io(std::io::Error),
    InvalidRoot(&'static str),
    CorruptJournal(&'static str),
    InvalidTransition,
    Busy,
    RollbackRejected {
        highest: u64,
        requested: u64,
    },
    MismatchedTransaction,
    MismatchedPriorArtifact,
    InvalidStagedArtifact(&'static str),
    StagedArtifactNotFound,
    StagedArtifactLimit,
    #[cfg(not(unix))]
    #[cfg_attr(
        windows,
        expect(
            dead_code,
            reason = "Windows secure storage is supported while activation remains fail-closed"
        )
    )]
    UnsupportedPlatform,
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "update durability I/O error: {error}"),
            Self::InvalidRoot(reason) => write!(f, "invalid update root: {reason}"),
            Self::CorruptJournal(reason) => write!(f, "corrupt update journal: {reason}"),
            Self::InvalidTransition => f.write_str("illegal update transition"),
            Self::Busy => f.write_str("another update transaction is active"),
            Self::RollbackRejected { highest, requested } => write!(
                f,
                "anti-rollback sequence {requested} is not above durable highest {highest}"
            ),
            Self::MismatchedTransaction => f.write_str("update transaction does not match"),
            Self::MismatchedPriorArtifact => {
                f.write_str("rollback artifact is not the recorded prior artifact")
            }
            Self::InvalidStagedArtifact(reason) => {
                write!(f, "invalid staged artifact: {reason}")
            }
            Self::StagedArtifactNotFound => f.write_str("staged artifact not found"),
            Self::StagedArtifactLimit => f.write_str("staged artifact limit reached"),
            #[cfg(not(unix))]
            Self::UnsupportedPlatform => {
                f.write_str("secure update-root validation is unsupported on this platform")
            }
        }
    }
}

impl std::error::Error for UpdateError {}

impl From<std::io::Error> for UpdateError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

type Result<T> = std::result::Result<T, UpdateError>;

#[derive(Clone, PartialEq, Message)]
struct StagedArtifactRecord {
    #[prost(bytes = "vec", tag = "1")]
    owner_attachment_id: Vec<u8>,
    #[prost(message, optional, tag = "2")]
    signed_manifest: Option<SignedUpdateManifest>,
    #[prost(message, optional, tag = "3")]
    identity: Option<UpdateArtifactIdentity>,
    #[prost(uint64, tag = "4")]
    declared_size: u64,
    #[prost(string, tag = "5")]
    artifact_filename: String,
    #[prost(bytes = "vec", tag = "6")]
    artifact_sha256: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
struct StagedArtifactIndex {
    #[prost(uint32, tag = "1")]
    format_version: u32,
    #[prost(message, repeated, tag = "2")]
    records: Vec<StagedArtifactRecord>,
}

#[derive(Clone, PartialEq, Message)]
struct ReleaseKeyStateEntry {
    #[prost(string, tag = "1")]
    key_id: String,
    #[prost(uint64, tag = "2")]
    admitted_at_sequence: u64,
    #[prost(uint64, optional, tag = "3")]
    retired_after_sequence: Option<u64>,
}

#[derive(Clone, PartialEq, Message)]
struct ReleaseKeyStateCache {
    #[prost(uint32, tag = "1")]
    format_version: u32,
    #[prost(uint64, tag = "2")]
    journal_sequence: u64,
    #[prost(bytes = "vec", tag = "3")]
    journal_hash: Vec<u8>,
    #[prost(message, repeated, tag = "4")]
    entries: Vec<ReleaseKeyStateEntry>,
}

#[derive(Clone, PartialEq, Message)]
struct InstalledReleaseRecord {
    #[prost(uint32, tag = "1")]
    format_version: u32,
    #[prost(string, tag = "2")]
    artifact_filename: String,
    #[prost(uint64, tag = "3")]
    declared_size: u64,
    #[prost(bytes = "vec", tag = "4")]
    artifact_sha256: Vec<u8>,
    #[prost(message, optional, tag = "5")]
    signed_manifest: Option<SignedUpdateManifest>,
    #[prost(message, optional, tag = "6")]
    identity: Option<UpdateArtifactIdentity>,
}

#[derive(Debug)]
pub(crate) struct ResolvedActiveExecutable {
    pub(crate) file: File,
    pub(crate) path: PathBuf,
    pub(crate) identity: (u64, u64),
    pub(crate) digest: Vec<u8>,
    #[cfg(unix)]
    pub(crate) artifact: UpdateArtifactIdentity,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DurableInstalledArtifact {
    pub(crate) signed_manifest: SignedUpdateManifest,
    pub(crate) identity: UpdateArtifactIdentity,
    pub(crate) declared_size: u64,
    pub(crate) artifact_sha256: Vec<u8>,
    pub(crate) path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateRecoveryAction {
    None,
    ResumePrepare,
    ResumeVerify,
    ResumeReady,
    CommitPointerOld,
    CommitPointerNew,
    ResumeRollback,
    FinishOwned,
    FinishFailed,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DurableStagedArtifact {
    pub(crate) owner_attachment_id: Vec<u8>,
    pub(crate) signed_manifest: SignedUpdateManifest,
    pub(crate) identity: UpdateArtifactIdentity,
    pub(crate) declared_size: u64,
    pub(crate) artifact_sha256: Vec<u8>,
    pub(crate) path: PathBuf,
}

#[derive(Clone)]
struct ActiveTransaction {
    transaction: UpdateTransaction,
    signed_manifest_sha256: Vec<u8>,
    artifact: UpdateArtifactIdentity,
}

pub(crate) struct UpdateCoordinator {
    root: File,
    root_path: PathBuf,
    #[cfg(any(unix, windows))]
    root_identity: (u64, u64),
    _lock: File,
    journal: File,
    next_sequence: u64,
    previous_hash: [u8; 32],
    highest: [u64; 2],
    active: Option<ActiveTransaction>,
    staged: Vec<StagedArtifactRecord>,
    installed_active: Option<InstalledReleaseRecord>,
    installed_prior: Option<InstalledReleaseRecord>,
    key_policies: Vec<ConfiguredUpdateManifestKeyPolicy>,
    effective_key_states: std::collections::BTreeMap<String, UpdateManifestKeyState>,
}

/// Resolve the durable active release without creating update state or taking the
/// coordinator lifetime lock. Every component is opened relative to a retained,
/// no-follow root and revalidated before returning.
#[cfg(any(unix, windows))]
pub(crate) fn resolve_active_executable(
    root_path: impl AsRef<Path>,
) -> Result<Option<ResolvedActiveExecutable>> {
    let root_path = root_path.as_ref().to_path_buf();
    let root = match open_existing_update_root(&root_path) {
        Ok(root) => root,
        Err(UpdateError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let root_identity = file_identity(&root)?;
    let Some(record) = load_installed_release(&root, ACTIVE_RELEASE)? else {
        return Ok(None);
    };
    validate_installed_record(&record)?;
    let file = open_verified_artifact(
        &root,
        &record.artifact_filename,
        record.declared_size,
        &record.artifact_sha256,
    )?;
    verify_named_executable(&root, &record.artifact_filename, &file)?;
    let current_root = open_existing_update_root(&root_path)?;
    if file_identity(&current_root)? != root_identity || file_identity(&root)? != root_identity {
        return Err(UpdateError::InvalidRoot("update root identity changed"));
    }
    let identity = file_identity(&file)?;
    Ok(Some(ResolvedActiveExecutable {
        file,
        path: root_path.join(&record.artifact_filename),
        identity,
        digest: record.artifact_sha256,
        #[cfg(unix)]
        artifact: record
            .identity
            .ok_or(UpdateError::InvalidStagedArtifact("identity missing"))?,
    }))
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn resolve_active_executable(
    _root_path: impl AsRef<Path>,
) -> Result<Option<ResolvedActiveExecutable>> {
    Err(UpdateError::UnsupportedPlatform)
}

#[cfg(any(unix, windows))]
pub(crate) fn executable_matches_active(active: &ResolvedActiveExecutable) -> Result<bool> {
    let mut current = File::open(std::env::current_exe()?)?;
    if file_identity(&current)? != active.identity
        || current.metadata()?.len() != active.file.metadata()?.len()
    {
        return Ok(false);
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut current, &mut hash)?;
    Ok(hash.finalize().as_slice() == active.digest)
}

impl UpdateCoordinator {
    pub(crate) fn open(root_path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_policies(
            root_path,
            crate::protocol::axis_link_v1::update_manifest_verifier::production_update_key_policies(
            ),
        )
    }

    fn open_with_policies(
        root_path: impl AsRef<Path>,
        key_policies: Vec<ConfiguredUpdateManifestKeyPolicy>,
    ) -> Result<Self> {
        #[cfg(not(any(unix, windows)))]
        {
            let _ = root_path;
            return Err(UpdateError::UnsupportedPlatform);
        }
        #[cfg(any(unix, windows))]
        {
            let root_path = root_path.as_ref().to_path_buf();
            let root = open_update_root(&root_path)?;
            let root_identity = file_identity(&root)?;
            let lock = open_private_file(&root, COORDINATOR_LOCK, true, true)?;
            #[cfg(unix)]
            if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return Err(UpdateError::Busy);
            }
            #[cfg(windows)]
            lock_coordinator_file(&lock)?;
            let mut journal = open_private_file(&root, JOURNAL, true, false)?;
            journal.sync_all()?;
            root.sync_all()?;
            let (records, previous_hash) = recover_journal(&root, &mut journal)?;
            validate_configured_key_policies(&key_policies)?;
            let (effective_key_states, cache_needs_write) =
                recover_release_key_state(&root, &records, &key_policies)?;
            if cache_needs_write {
                persist_release_key_state(&root, &records, &effective_key_states)?;
            }
            let last_sequence = records.last().map_or(0, |record| record.journal_sequence);
            let mut highest = [
                read_highest(&root, UpdateChannel::Stable)?,
                read_highest(&root, UpdateChannel::Preview)?,
            ];
            reconcile_highest(&root, &records, &mut highest)?;
            let terminal = records.last().is_some_and(|record| {
                matches!(
                    phase(record.resulting_phase),
                    Ok(UpdatePhase::Owned | UpdatePhase::Failed)
                )
            });
            let durable = if records.is_empty() || terminal {
                remove_named(&root, ACTIVE_TRANSACTION)?;
                None
            } else {
                read_active_transaction(&root)?
            };
            let active = replay(records.clone(), durable)?;
            if active.is_none() {
                remove_named(&root, ACTIVE_TRANSACTION)?;
            }
            let next_sequence = last_sequence
                .checked_add(1)
                .ok_or(UpdateError::CorruptJournal("sequence overflow"))?;
            let staged = load_staged_index(&root)?;
            let installed_active = load_installed_release(&root, ACTIVE_RELEASE)?;
            let installed_prior = load_installed_release(&root, PRIOR_RELEASE)?;
            validate_pointer_state(
                active.as_ref(),
                installed_active.as_ref(),
                installed_prior.as_ref(),
            )?;
            garbage_collect_staged(
                &root,
                &staged,
                installed_active.as_ref(),
                installed_prior.as_ref(),
            )?;
            Ok(Self {
                root,
                root_path,
                root_identity,
                _lock: lock,
                journal,
                next_sequence,
                previous_hash,
                highest,
                active,
                staged,
                installed_active,
                installed_prior,
                key_policies,
                effective_key_states,
            })
        }
    }

    #[cfg(test)]
    pub(crate) fn open_with_key_policies_for_test(
        root_path: impl AsRef<Path>,
        policies: Vec<ConfiguredUpdateManifestKeyPolicy>,
    ) -> Result<Self> {
        Self::open_with_policies(root_path, policies)
    }

    pub(crate) fn manifest_verifier(&self) -> Result<UpdateManifestVerifier> {
        UpdateManifestVerifier::from_key_policies(self.key_policies.iter().map(|configured| {
            UpdateManifestKeyPolicy {
                key_id: configured.key_id.clone(),
                verifying_key: configured.verifying_key,
                channel: configured.channel,
                state: self
                    .effective_key_states
                    .get(&configured.key_id)
                    .cloned()
                    .unwrap_or(match configured.initial_state {
                        ConfiguredUpdateManifestKeyState::Candidate {
                            admissible_at_sequence,
                        } => UpdateManifestKeyState::Candidate {
                            admissible_at_sequence,
                        },
                        ConfiguredUpdateManifestKeyState::Owned {
                            admitted_at_sequence,
                        } => UpdateManifestKeyState::Owned {
                            admitted_at_sequence,
                            pending_retirement_sequence: configured.retire_at_sequence,
                        },
                    }),
            }
        }))
        .map_err(|_| UpdateError::CorruptJournal("effective release key policy is invalid"))
    }

    pub(crate) fn admit_sequence(&self, channel: UpdateChannel, requested: u64) -> Result<()> {
        let highest = self.highest_for(channel)?;
        if requested <= highest {
            return Err(UpdateError::RollbackRejected { highest, requested });
        }
        Ok(())
    }

    pub(crate) fn begin(
        &mut self,
        transaction_id: String,
        signed_manifest: SignedUpdateManifest,
        artifact: UpdateArtifactIdentity,
        participant_attachment_ids: Vec<Vec<u8>>,
        ownership_epoch: u64,
    ) -> Result<()> {
        if self.active.is_some() {
            return Err(UpdateError::Busy);
        }
        validate_admission(
            &transaction_id,
            &signed_manifest,
            &artifact,
            &participant_attachment_ids,
            ownership_epoch,
        )?;
        self.admit_sequence(channel(artifact.channel)?, artifact.anti_rollback_sequence)?;
        let signed_manifest_sha256 = Sha256::digest(signed_manifest.encode_to_vec()).to_vec();
        let transaction = UpdateTransaction {
            transaction_id,
            phase: UpdatePhase::Idle as i32,
            signed_manifest: Some(signed_manifest),
            staged_object_id: artifact.object_id.clone(),
            participant_attachment_ids,
            error: None,
            verified_runnable_binary: false,
            live_runtime_owner: false,
            pane_pty_owner: false,
            prior_signed_artifact: None,
            journal_sequence: 0,
            ownership_epoch,
        };
        self.active = Some(ActiveTransaction {
            transaction,
            signed_manifest_sha256,
            artifact,
        });
        // The complete snapshot must reach stable storage before PREPARE makes it authoritative.
        if let Err(error) = self.persist_active() {
            self.active = None;
            return Err(error);
        }
        if let Err(error) = self.transition(UpdateJournalEvent::Prepare, None) {
            let _ = self.remove_active_file();
            self.active = None;
            return Err(error);
        }
        self.persist_active()
    }

    pub(crate) fn verified(&mut self, transaction_id: &str) -> Result<()> {
        self.require(transaction_id, UpdatePhase::Prepare)?;
        if let Some(active) = self.active.as_mut() {
            active.transaction.verified_runnable_binary = true;
        }
        self.persist_active()?;
        self.transition(UpdateJournalEvent::Verified, None)?;
        self.persist_active()
    }

    #[cfg(unix)]
    pub(crate) fn ready(
        &mut self,
        transaction_id: &str,
        prior_signed_artifact: UpdateArtifactIdentity,
    ) -> Result<()> {
        self.require(transaction_id, UpdatePhase::Verify)?;
        validate_artifact(&prior_signed_artifact)?;
        let active = self.active.as_ref().ok_or(UpdateError::InvalidTransition)?;
        if prior_signed_artifact.channel != active.artifact.channel
            || prior_signed_artifact.anti_rollback_sequence
                >= active.artifact.anti_rollback_sequence
        {
            return Err(UpdateError::MismatchedPriorArtifact);
        }
        self.transition(
            UpdateJournalEvent::Ready,
            Some(prior_signed_artifact.clone()),
        )?;
        if let Some(active) = self.active.as_mut() {
            active.transaction.prior_signed_artifact = Some(prior_signed_artifact);
        }
        self.persist_active()
    }

    pub(crate) fn commit(&mut self, transaction_id: &str) -> Result<()> {
        self.require(transaction_id, UpdatePhase::Ready)?;
        self.transition(UpdateJournalEvent::Commit, None)?;
        let active = self.active.as_ref().ok_or(UpdateError::InvalidTransition)?;
        let channel = channel(active.artifact.channel)?;
        let sequence = active.artifact.anti_rollback_sequence;
        self.persist_highest(channel, sequence)?;
        self.persist_active()
    }

    pub(crate) fn owned(
        &mut self,
        transaction_id: &str,
        live_runtime_owner: bool,
        pane_pty_owner: bool,
    ) -> Result<()> {
        self.require(transaction_id, UpdatePhase::Commit)?;
        let active = self.active.as_mut().ok_or(UpdateError::InvalidTransition)?;
        if !active.transaction.verified_runnable_binary
            || !live_runtime_owner
            || !pane_pty_owner
            || active.transaction.ownership_epoch == 0
        {
            return Err(UpdateError::InvalidTransition);
        }
        active.transaction.live_runtime_owner = true;
        active.transaction.pane_pty_owner = true;
        // Ownership proofs are durable before the terminal OWNED record.
        self.persist_active()?;
        self.transition(UpdateJournalEvent::Owned, None)?;
        self.active = None;
        self.remove_active_file()
    }

    #[cfg(unix)]
    pub(crate) fn rollback_begin(
        &mut self,
        transaction_id: &str,
        exact_prior: &UpdateArtifactIdentity,
    ) -> Result<()> {
        self.require(transaction_id, UpdatePhase::Commit)?;
        let prior = self
            .active
            .as_ref()
            .and_then(|active| active.transaction.prior_signed_artifact.as_ref())
            .ok_or(UpdateError::MismatchedPriorArtifact)?;
        if prior != exact_prior {
            return Err(UpdateError::MismatchedPriorArtifact);
        }
        self.transition(UpdateJournalEvent::RollbackBegin, Some(exact_prior.clone()))?;
        self.persist_active()
    }

    pub(crate) fn rollback_owned(
        &mut self,
        transaction_id: &str,
        exact_prior: &UpdateArtifactIdentity,
    ) -> Result<()> {
        self.require(transaction_id, UpdatePhase::Rollback)?;
        let prior = self
            .active
            .as_ref()
            .and_then(|active| active.transaction.prior_signed_artifact.as_ref())
            .ok_or(UpdateError::MismatchedPriorArtifact)?;
        if prior != exact_prior {
            return Err(UpdateError::MismatchedPriorArtifact);
        }
        self.transition(UpdateJournalEvent::RollbackOwned, Some(exact_prior.clone()))?;
        self.persist_active()
    }

    pub(crate) fn fail(&mut self, transaction_id: &str) -> Result<()> {
        let phase = self.active_phase(transaction_id)?;
        if matches!(phase, UpdatePhase::Owned | UpdatePhase::Failed) {
            return Err(UpdateError::InvalidTransition);
        }
        self.transition(UpdateJournalEvent::Failed, None)?;
        self.active = None;
        self.remove_active_file()
    }

    pub(crate) fn status(&self) -> UpdateStatusState {
        UpdateStatusState {
            active: self
                .active
                .as_ref()
                .map(|active| active.transaction.clone()),
            activated_sequences: vec![
                ActivatedSequence {
                    channel: "stable".into(),
                    highest_sequence: self.highest[0],
                },
                ActivatedSequence {
                    channel: "preview".into(),
                    highest_sequence: self.highest[1],
                },
            ],
        }
    }

    #[cfg(test)]
    pub(crate) fn prior_artifact(
        &self,
        transaction_id: &str,
    ) -> Result<Option<UpdateArtifactIdentity>> {
        self.validate_retained_root()?;
        let active = self
            .active
            .as_ref()
            .ok_or(UpdateError::MismatchedTransaction)?;
        if active.transaction.transaction_id != transaction_id {
            return Err(UpdateError::MismatchedTransaction);
        }
        Ok(active.transaction.prior_signed_artifact.clone())
    }

    #[cfg(test)]
    pub(crate) fn staged_count(&self) -> usize {
        self.staged.len()
    }

    pub(crate) fn active_artifact(&self) -> Result<Option<DurableInstalledArtifact>> {
        self.validate_retained_root()?;
        self.installed_active
            .as_ref()
            .map(|record| self.durable_installed(record))
            .transpose()
    }

    #[cfg(test)]
    pub(crate) fn prior_installed_artifact(&self) -> Result<Option<DurableInstalledArtifact>> {
        self.validate_retained_root()?;
        self.installed_prior
            .as_ref()
            .map(|record| self.durable_installed(record))
            .transpose()
    }

    #[cfg(test)]
    pub(crate) fn install_initial_active(
        &mut self,
        owner_attachment_id: &[u8],
        staged_object_id: &str,
    ) -> Result<()> {
        if self.installed_active.is_some() || self.active.is_some() {
            return Err(UpdateError::InvalidTransition);
        }
        let index = self.stage_index(owner_attachment_id, staged_object_id)?;
        let record = installed_from_stage(&self.staged[index])?;
        persist_installed_release(&self.root, ACTIVE_RELEASE, &record)?;
        self.installed_active = Some(record);
        self.remove_stage_index_only(index)?;
        self.root.sync_all()?;
        Ok(())
    }

    pub(crate) fn prepare_initial_activation(
        &mut self,
        transaction_id: String,
        owner_attachment_id: &[u8],
        staged_object_id: &str,
        ownership_epoch: u64,
    ) -> Result<()> {
        if self.installed_active.is_some() || self.active.is_some() {
            return Err(UpdateError::InvalidTransition);
        }
        let index = self.stage_index(owner_attachment_id, staged_object_id)?;
        let staged = self.durable_staged(&self.staged[index])?;
        self.begin(
            transaction_id.clone(),
            staged.signed_manifest,
            staged.identity,
            Vec::new(),
            ownership_epoch,
        )?;
        self.verified(&transaction_id)?;
        self.transition(UpdateJournalEvent::Ready, None)?;
        self.persist_active()
    }

    pub(crate) fn commit_initial_activation_pointer(&mut self, transaction_id: &str) -> Result<()> {
        self.commit(transaction_id)?;
        let candidate = self.candidate_installed_record()?;
        persist_installed_release(&self.root, ACTIVE_RELEASE, &candidate)?;
        self.installed_active = Some(candidate);
        self.root.sync_all()?;
        Ok(())
    }

    fn remove_initial_candidate(&mut self, transaction_id: &str) -> Result<()> {
        self.require(transaction_id, UpdatePhase::Commit)?;
        if self.installed_prior.is_some()
            || self
                .active
                .as_ref()
                .and_then(|active| active.transaction.prior_signed_artifact.as_ref())
                .is_some()
        {
            return Err(UpdateError::InvalidTransition);
        }
        let candidate = self.candidate_installed_record()?;
        if self.installed_active.as_ref() != Some(&candidate) {
            return Err(UpdateError::InvalidTransition);
        }
        let filename = candidate.artifact_filename.clone();
        remove_named(&self.root, ACTIVE_RELEASE)?;
        self.installed_active = None;
        self.fail(transaction_id)?;
        self.remove_matching_stage_metadata(&candidate)?;
        if !self
            .staged
            .iter()
            .any(|value| value.artifact_filename == filename)
        {
            remove_named(&self.root, &filename)?;
        }
        self.root.sync_all()?;
        Ok(())
    }

    #[cfg(unix)]
    pub(crate) fn validate_running_bootstrap_candidate(
        &self,
        transaction_id: &str,
        ownership_epoch: u64,
    ) -> Result<()> {
        let active = self.active.as_ref().ok_or(UpdateError::InvalidTransition)?;
        let installed = self
            .installed_active
            .as_ref()
            .ok_or(UpdateError::InvalidTransition)?;
        let candidate = self.candidate_installed_record()?;
        if phase(active.transaction.phase)? != UpdatePhase::Commit
            || active.transaction.transaction_id != transaction_id
            || active.transaction.ownership_epoch != ownership_epoch
            || !active.transaction.participant_attachment_ids.is_empty()
            || installed != &candidate
        {
            return Err(UpdateError::MismatchedTransaction);
        }
        let signed = installed
            .signed_manifest
            .as_ref()
            .ok_or(UpdateError::InvalidStagedArtifact("manifest missing"))?;
        let manifest = crate::protocol::axis_link_v1::generated::UpdateManifest::decode(
            signed.manifest_protobuf.as_slice(),
        )
        .map_err(|_| UpdateError::InvalidStagedArtifact("manifest is not decodable"))?;
        if manifest.encode_to_vec() != signed.manifest_protobuf
            || manifest.version != crate::build_info::version()
            || manifest.build_id != crate::build_info::build_id().unwrap_or_default()
            || manifest.channel != running_update_channel() as i32
            || manifest.target_triple != crate::build_info::TARGET_TRIPLE
            || manifest.target_os != running_target_os() as i32
            || manifest.target_arch != running_target_arch() as i32
            || manifest.protocol_major_min
                != crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR
            || manifest.protocol_major_max
                != crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR
            || manifest.protocol_minor_max != 0
        {
            return Err(UpdateError::InvalidStagedArtifact(
                "manifest product identity does not match running binary",
            ));
        }
        let resolved =
            resolve_active_executable(&self.root_path)?.ok_or(UpdateError::InvalidTransition)?;
        if resolved.artifact != active.artifact || !executable_matches_active(&resolved)? {
            return Err(UpdateError::InvalidStagedArtifact(
                "running executable does not match active pointer",
            ));
        }
        Ok(())
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn reopen_active_executable(&self) -> Result<(File, PathBuf)> {
        self.validate_retained_root()?;
        let record = self
            .installed_active
            .as_ref()
            .ok_or(UpdateError::InvalidTransition)?;
        let file = open_verified_artifact(
            &self.root,
            &record.artifact_filename,
            record.declared_size,
            &record.artifact_sha256,
        )?;
        verify_named_executable(&self.root, &record.artifact_filename, &file)?;
        Ok((file, self.root_path.join(&record.artifact_filename)))
    }

    pub(crate) fn prepare_activation(
        &mut self,
        transaction_id: String,
        owner_attachment_id: &[u8],
        staged_object_id: &str,
        participant_attachment_ids: Vec<Vec<u8>>,
        ownership_epoch: u64,
    ) -> Result<()> {
        let prior = self
            .installed_active
            .as_ref()
            .and_then(|record| record.identity.as_ref())
            .ok_or(UpdateError::InvalidTransition)?;
        let index = self.stage_index(owner_attachment_id, staged_object_id)?;
        let staged = self.durable_staged(&self.staged[index])?;
        if staged.identity.channel != prior.channel
            || staged.identity.anti_rollback_sequence <= prior.anti_rollback_sequence
        {
            return Err(UpdateError::RollbackRejected {
                highest: prior.anti_rollback_sequence,
                requested: staged.identity.anti_rollback_sequence,
            });
        }
        self.begin(
            transaction_id.clone(),
            staged.signed_manifest,
            staged.identity,
            participant_attachment_ids,
            ownership_epoch,
        )?;
        // Reopen and hash after PREPARE; admission never trusts the import-time handle.
        if let Err(error) = self.durable_staged(&self.staged[index]) {
            self.fail(&transaction_id)?;
            return Err(error);
        }
        self.verified(&transaction_id)
    }

    /// READY is recorded only after Headless has drained the frozen participant
    /// set and verified that no pre-update stream or request remains live.
    #[cfg(unix)]
    pub(crate) fn mark_activation_ready(&mut self, transaction_id: &str) -> Result<()> {
        let prior = self
            .installed_active
            .as_ref()
            .and_then(|record| record.identity.clone())
            .ok_or(UpdateError::InvalidTransition)?;
        self.ready(transaction_id, prior)
    }

    #[cfg(unix)]
    pub(crate) fn commit_activation_pointer(&mut self, transaction_id: &str) -> Result<()> {
        self.require(transaction_id, UpdatePhase::Commit)?;
        let candidate = self.candidate_installed_record()?;
        let current = self
            .installed_active
            .clone()
            .ok_or(UpdateError::InvalidTransition)?;
        persist_installed_release(&self.root, PRIOR_RELEASE, &current)?;
        self.installed_prior = Some(current);
        persist_installed_release(&self.root, ACTIVE_RELEASE, &candidate)?;
        self.installed_active = Some(candidate);
        Ok(())
    }

    pub(crate) fn finish_activation_owned(
        &mut self,
        transaction_id: &str,
        live_runtime_owner: bool,
        pane_pty_owner: bool,
    ) -> Result<()> {
        let candidate = self.candidate_installed_record()?;
        let artifact = candidate
            .identity
            .clone()
            .ok_or(UpdateError::InvalidTransition)?;
        let mut next_key_states = self.effective_key_states.clone();
        apply_owned_artifact(&self.key_policies, &mut next_key_states, &artifact)?;
        self.owned(transaction_id, live_runtime_owner, pane_pty_owner)?;
        self.effective_key_states = next_key_states;
        persist_release_key_state_from_position(
            &self.root,
            self.next_sequence.saturating_sub(1),
            &self.previous_hash,
            &self.effective_key_states,
        )?;
        self.remove_matching_stage_metadata(&candidate)?;
        garbage_collect_staged(
            &self.root,
            &self.staged,
            self.installed_active.as_ref(),
            self.installed_prior.as_ref(),
        )
    }

    #[cfg(unix)]
    pub(crate) fn begin_pointer_rollback(&mut self, transaction_id: &str) -> Result<()> {
        let prior = self
            .installed_prior
            .clone()
            .ok_or(UpdateError::MismatchedPriorArtifact)?;
        let prior_identity = prior
            .identity
            .clone()
            .ok_or(UpdateError::InvalidStagedArtifact("prior identity missing"))?;
        self.rollback_begin(transaction_id, &prior_identity)?;
        let failed_candidate = self
            .installed_active
            .clone()
            .ok_or(UpdateError::InvalidTransition)?;
        persist_installed_release(&self.root, ACTIVE_RELEASE, &prior)?;
        self.installed_active = Some(prior);
        persist_installed_release(&self.root, PRIOR_RELEASE, &failed_candidate)?;
        self.installed_prior = Some(failed_candidate);
        Ok(())
    }

    pub(crate) fn finish_pointer_rollback(&mut self, transaction_id: &str) -> Result<()> {
        let restored = self
            .installed_active
            .as_ref()
            .and_then(|record| record.identity.clone())
            .ok_or(UpdateError::MismatchedPriorArtifact)?;
        let failed_candidate = self
            .installed_prior
            .clone()
            .ok_or(UpdateError::MismatchedPriorArtifact)?;
        self.rollback_owned(transaction_id, &restored)?;
        self.fail(transaction_id)?;
        self.remove_matching_stage_metadata(&failed_candidate)?;
        garbage_collect_staged(
            &self.root,
            &self.staged,
            self.installed_active.as_ref(),
            self.installed_prior.as_ref(),
        )
    }

    pub(crate) fn recover_failed_startup(&mut self) -> Result<bool> {
        let Some(active) = self.active.as_ref() else {
            return Ok(false);
        };
        let transaction_id = active.transaction.transaction_id.clone();
        match self.recovery_action()? {
            UpdateRecoveryAction::ResumePrepare
            | UpdateRecoveryAction::ResumeVerify
            | UpdateRecoveryAction::ResumeReady
            | UpdateRecoveryAction::CommitPointerOld => {
                self.fail(&transaction_id)?;
                Ok(true)
            }
            UpdateRecoveryAction::CommitPointerNew
                if active.transaction.prior_signed_artifact.is_none() =>
            {
                self.remove_initial_candidate(&transaction_id)?;
                Ok(true)
            }
            UpdateRecoveryAction::ResumeRollback => {
                let exact_prior = active
                    .transaction
                    .prior_signed_artifact
                    .clone()
                    .ok_or(UpdateError::MismatchedPriorArtifact)?;
                let active_is_prior = self
                    .installed_active
                    .as_ref()
                    .and_then(|record| record.identity.as_ref())
                    == Some(&exact_prior);
                if !active_is_prior {
                    let prior = self
                        .installed_prior
                        .clone()
                        .filter(|record| record.identity.as_ref() == Some(&exact_prior))
                        .ok_or(UpdateError::MismatchedPriorArtifact)?;
                    let candidate = self
                        .installed_active
                        .clone()
                        .ok_or(UpdateError::InvalidTransition)?;
                    persist_installed_release(&self.root, ACTIVE_RELEASE, &prior)?;
                    persist_installed_release(&self.root, PRIOR_RELEASE, &candidate)?;
                    self.installed_active = Some(prior);
                    self.installed_prior = Some(candidate);
                }
                self.finish_pointer_rollback(&transaction_id)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub(crate) fn recovery_action(&self) -> Result<UpdateRecoveryAction> {
        let Some(active) = self.active.as_ref() else {
            return Ok(UpdateRecoveryAction::None);
        };
        match phase(active.transaction.phase)? {
            UpdatePhase::Prepare => Ok(UpdateRecoveryAction::ResumePrepare),
            UpdatePhase::Verify => Ok(UpdateRecoveryAction::ResumeVerify),
            UpdatePhase::Ready => Ok(UpdateRecoveryAction::ResumeReady),
            UpdatePhase::Commit => {
                let candidate = self.candidate_installed_record()?;
                if self.installed_active.as_ref() == Some(&candidate) {
                    Ok(UpdateRecoveryAction::CommitPointerNew)
                } else {
                    Ok(UpdateRecoveryAction::CommitPointerOld)
                }
            }
            UpdatePhase::Rollback => Ok(UpdateRecoveryAction::ResumeRollback),
            UpdatePhase::Owned => Ok(UpdateRecoveryAction::FinishOwned),
            UpdatePhase::Failed => Ok(UpdateRecoveryAction::FinishFailed),
            UpdatePhase::Idle | UpdatePhase::Unspecified => Err(UpdateError::InvalidTransition),
        }
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn import_verified_artifact(
        &mut self,
        source: &Path,
        object_id: String,
        owner_attachment_id: &[u8],
        signed_manifest: SignedUpdateManifest,
        mut identity: UpdateArtifactIdentity,
        declared_size: u64,
        artifact_sha256: &[u8],
    ) -> Result<DurableStagedArtifact> {
        self.validate_retained_root()?;
        validate_owner(owner_attachment_id)?;
        if declared_size > MAX_ARTIFACT_BYTES || artifact_sha256.len() != 32 {
            return Err(UpdateError::InvalidStagedArtifact(
                "size or digest outside bounds",
            ));
        }
        identity.object_id = object_id;
        validate_artifact(&identity)
            .map_err(|_| UpdateError::InvalidStagedArtifact("identity invariant failed"))?;
        validate_manifest_binding(&signed_manifest, &identity)
            .map_err(|_| UpdateError::InvalidStagedArtifact("manifest binding mismatch"))?;
        if identity.artifact_sha256 != artifact_sha256 {
            return Err(UpdateError::InvalidStagedArtifact(
                "artifact digest binding mismatch",
            ));
        }
        if self.staged.iter().any(|record| {
            record.owner_attachment_id == owner_attachment_id
                && record
                    .identity
                    .as_ref()
                    .is_some_and(|value| value.object_id == identity.object_id)
        }) {
            return Err(UpdateError::InvalidStagedArtifact(
                "owner/object already staged",
            ));
        }
        if self.staged.len() >= MAX_STAGED_ARTIFACTS {
            return Err(UpdateError::StagedArtifactLimit);
        }

        let mut source = open_source_artifact(source)?;
        let source_identity = file_identity(&source)?;
        let filename = artifact_filename(artifact_sha256)?;
        let (mut temporary, temporary_name) = create_artifact_temp(&self.root)?;
        let import_result = (|| {
            let (size, digest) = copy_bounded_hash(&mut source, &mut temporary)?;
            verify_source_file(&source)?;
            if file_identity(&source)? != source_identity {
                return Err(UpdateError::InvalidStagedArtifact(
                    "source identity changed",
                ));
            }
            if size != declared_size || digest.as_slice() != artifact_sha256 {
                return Err(UpdateError::InvalidStagedArtifact(
                    "copied size or digest mismatch",
                ));
            }
            temporary.sync_all()?;
            set_executable(&temporary)?;
            temporary.sync_all()?;
            verify_named_executable(&self.root, &temporary_name, &temporary)?;
            let installed_new = match link_named_noreplace(&self.root, &temporary_name, &filename) {
                Ok(()) => {
                    remove_named(&self.root, &temporary_name)?;
                    true
                }
                Err(UpdateError::Io(error))
                    if error.kind() == std::io::ErrorKind::AlreadyExists =>
                {
                    remove_named(&self.root, &temporary_name)?;
                    let existing = open_verified_artifact(
                        &self.root,
                        &filename,
                        declared_size,
                        artifact_sha256,
                    )?;
                    verify_named_executable(&self.root, &filename, &existing)?;
                    false
                }
                Err(error) => return Err(error),
            };
            self.root.sync_all()?;
            let installed =
                open_verified_artifact(&self.root, &filename, declared_size, artifact_sha256)?;
            verify_named_executable(&self.root, &filename, &installed)?;
            let record = StagedArtifactRecord {
                owner_attachment_id: owner_attachment_id.to_vec(),
                signed_manifest: Some(signed_manifest),
                identity: Some(identity),
                declared_size,
                artifact_filename: filename.clone(),
                artifact_sha256: artifact_sha256.to_vec(),
            };
            self.staged.push(record);
            if let Err(error) = persist_staged_index(&self.root, &self.staged) {
                self.staged.pop();
                if installed_new
                    && !self
                        .staged
                        .iter()
                        .any(|record| record.artifact_filename == filename)
                {
                    let _ = remove_named(&self.root, &filename);
                }
                return Err(error);
            }
            self.durable_staged(
                self.staged
                    .last()
                    .ok_or(UpdateError::InvalidStagedArtifact("missing staged record"))?,
            )
        })();
        if import_result.is_err() {
            let _ = remove_named(&self.root, &temporary_name);
        }
        import_result
    }

    #[cfg(not(any(unix, windows)))]
    pub(crate) fn import_verified_artifact(
        &mut self,
        _source: &Path,
        _object_id: String,
        _owner_attachment_id: &[u8],
        _signed_manifest: SignedUpdateManifest,
        _identity: UpdateArtifactIdentity,
        _declared_size: u64,
        _artifact_sha256: &[u8],
    ) -> Result<DurableStagedArtifact> {
        Err(UpdateError::UnsupportedPlatform)
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn receive_verified_artifact(
        &mut self,
        input: &mut impl Read,
        object_id: String,
        owner_attachment_id: &[u8],
        signed_manifest: SignedUpdateManifest,
        identity: UpdateArtifactIdentity,
        declared_size: u64,
        artifact_sha256: &[u8],
    ) -> Result<DurableStagedArtifact> {
        self.validate_retained_root()?;
        let (mut temporary, temporary_name) = create_artifact_temp(&self.root)?;
        let result = (|| {
            let mut remaining = declared_size;
            let mut hash = Sha256::new();
            let mut buffer = [0_u8; 65_536];
            while remaining != 0 {
                let amount = usize::try_from(remaining.min(buffer.len() as u64))
                    .map_err(|_| UpdateError::InvalidStagedArtifact("declared size overflow"))?;
                input.read_exact(&mut buffer[..amount])?;
                temporary.write_all(&buffer[..amount])?;
                hash.update(&buffer[..amount]);
                remaining -= amount as u64;
            }
            temporary.sync_all()?;
            if hash.finalize().as_slice() != artifact_sha256 {
                return Err(UpdateError::InvalidStagedArtifact(
                    "received artifact digest mismatch",
                ));
            }
            drop(temporary);
            self.import_verified_artifact(
                &self.root_path.join(&temporary_name),
                object_id,
                owner_attachment_id,
                signed_manifest,
                identity,
                declared_size,
                artifact_sha256,
            )
        })();
        let _ = remove_named(&self.root, &temporary_name);
        result
    }

    #[cfg(not(any(unix, windows)))]
    pub(crate) fn receive_verified_artifact(
        &mut self,
        _input: &mut impl Read,
        _object_id: String,
        _owner_attachment_id: &[u8],
        _signed_manifest: SignedUpdateManifest,
        _identity: UpdateArtifactIdentity,
        _declared_size: u64,
        _artifact_sha256: &[u8],
    ) -> Result<DurableStagedArtifact> {
        Err(UpdateError::UnsupportedPlatform)
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn staged_artifact(
        &self,
        owner_attachment_id: &[u8],
        object_id: &str,
    ) -> Result<Option<DurableStagedArtifact>> {
        self.validate_retained_root()?;
        validate_owner(owner_attachment_id)?;
        self.staged
            .iter()
            .find(|record| stage_key_matches(record, owner_attachment_id, object_id))
            .map(|record| self.durable_staged(record))
            .transpose()
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn remove_staged_artifact(
        &mut self,
        owner_attachment_id: &[u8],
        object_id: &str,
    ) -> Result<bool> {
        self.validate_retained_root()?;
        validate_owner(owner_attachment_id)?;
        let Some(index) = self
            .staged
            .iter()
            .position(|record| stage_key_matches(record, owner_attachment_id, object_id))
        else {
            return Ok(false);
        };
        let removed = self.staged.remove(index);
        if let Err(error) = persist_staged_index(&self.root, &self.staged) {
            self.staged.insert(index, removed);
            return Err(error);
        }
        if !self
            .staged
            .iter()
            .any(|record| record.artifact_filename == removed.artifact_filename)
        {
            remove_named(&self.root, &removed.artifact_filename)?;
        }
        Ok(true)
    }

    #[cfg(unix)]
    pub(crate) fn reopen_staged_executable(
        &self,
        owner_attachment_id: &[u8],
        object_id: &str,
    ) -> Result<(File, PathBuf)> {
        self.validate_retained_root()?;
        validate_owner(owner_attachment_id)?;
        let record = self
            .staged
            .iter()
            .find(|record| stage_key_matches(record, owner_attachment_id, object_id))
            .ok_or(UpdateError::StagedArtifactNotFound)?;
        let file = open_verified_artifact(
            &self.root,
            &record.artifact_filename,
            record.declared_size,
            &record.artifact_sha256,
        )?;
        verify_named_executable(&self.root, &record.artifact_filename, &file)?;
        Ok((file, self.root_path.join(&record.artifact_filename)))
    }

    #[cfg(not(any(unix, windows)))]
    pub(crate) fn staged_artifact(
        &self,
        _owner_attachment_id: &[u8],
        _object_id: &str,
    ) -> Result<Option<DurableStagedArtifact>> {
        Err(UpdateError::UnsupportedPlatform)
    }

    #[cfg(not(any(unix, windows)))]
    pub(crate) fn remove_staged_artifact(
        &mut self,
        _owner_attachment_id: &[u8],
        _object_id: &str,
    ) -> Result<bool> {
        Err(UpdateError::UnsupportedPlatform)
    }

    #[cfg(not(any(unix, windows)))]
    pub(crate) fn reopen_staged_executable(
        &self,
        _owner_attachment_id: &[u8],
        _object_id: &str,
    ) -> Result<(File, PathBuf)> {
        Err(UpdateError::UnsupportedPlatform)
    }

    #[cfg(any(unix, windows))]
    fn durable_staged(&self, record: &StagedArtifactRecord) -> Result<DurableStagedArtifact> {
        let identity = record
            .identity
            .clone()
            .ok_or(UpdateError::InvalidStagedArtifact("identity missing"))?;
        let signed_manifest = record
            .signed_manifest
            .clone()
            .ok_or(UpdateError::InvalidStagedArtifact("manifest missing"))?;
        let file = open_verified_artifact(
            &self.root,
            &record.artifact_filename,
            record.declared_size,
            &record.artifact_sha256,
        )?;
        verify_named_executable(&self.root, &record.artifact_filename, &file)?;
        Ok(DurableStagedArtifact {
            owner_attachment_id: record.owner_attachment_id.clone(),
            signed_manifest,
            identity,
            declared_size: record.declared_size,
            artifact_sha256: record.artifact_sha256.clone(),
            path: self.root_path.join(&record.artifact_filename),
        })
    }

    #[cfg(any(unix, windows))]
    fn durable_installed(
        &self,
        record: &InstalledReleaseRecord,
    ) -> Result<DurableInstalledArtifact> {
        validate_installed_record(record)?;
        let file = open_verified_artifact(
            &self.root,
            &record.artifact_filename,
            record.declared_size,
            &record.artifact_sha256,
        )?;
        verify_named_executable(&self.root, &record.artifact_filename, &file)?;
        Ok(DurableInstalledArtifact {
            signed_manifest: record
                .signed_manifest
                .clone()
                .ok_or(UpdateError::InvalidStagedArtifact("manifest missing"))?,
            identity: record
                .identity
                .clone()
                .ok_or(UpdateError::InvalidStagedArtifact("identity missing"))?,
            declared_size: record.declared_size,
            artifact_sha256: record.artifact_sha256.clone(),
            path: self.root_path.join(&record.artifact_filename),
        })
    }

    #[cfg(any(unix, windows))]
    fn stage_index(&self, owner: &[u8], object_id: &str) -> Result<usize> {
        validate_owner(owner)?;
        self.staged
            .iter()
            .position(|record| stage_key_matches(record, owner, object_id))
            .ok_or(UpdateError::StagedArtifactNotFound)
    }

    #[cfg(any(unix, windows))]
    fn remove_stage_index_only(&mut self, index: usize) -> Result<()> {
        let removed = self.staged.remove(index);
        if let Err(error) = persist_staged_index(&self.root, &self.staged) {
            self.staged.insert(index, removed);
            return Err(error);
        }
        Ok(())
    }

    #[cfg(any(unix, windows))]
    fn candidate_installed_record(&self) -> Result<InstalledReleaseRecord> {
        let active = self.active.as_ref().ok_or(UpdateError::InvalidTransition)?;
        let matches = self
            .staged
            .iter()
            .filter(|record| {
                record.identity.as_ref() == Some(&active.artifact)
                    && record.signed_manifest.as_ref()
                        == active.transaction.signed_manifest.as_ref()
            })
            .collect::<Vec<_>>();
        if matches.len() != 1 {
            return Err(UpdateError::InvalidStagedArtifact(
                "candidate stage is missing or ambiguous",
            ));
        }
        let record = installed_from_stage(matches[0])?;
        self.durable_installed(&record)?;
        Ok(record)
    }

    #[cfg(any(unix, windows))]
    fn remove_matching_stage_metadata(&mut self, installed: &InstalledReleaseRecord) -> Result<()> {
        let Some(index) = self.staged.iter().position(|record| {
            record.identity == installed.identity
                && record.signed_manifest == installed.signed_manifest
                && record.artifact_filename == installed.artifact_filename
        }) else {
            return Err(UpdateError::StagedArtifactNotFound);
        };
        self.remove_stage_index_only(index)
    }

    fn transition(
        &mut self,
        event: UpdateJournalEvent,
        prior: Option<UpdateArtifactIdentity>,
    ) -> Result<()> {
        let active = self.active.as_ref().ok_or(UpdateError::InvalidTransition)?;
        let current = phase(active.transaction.phase)?;
        let resulting = legal_transition(current, event)?;
        let record = UpdateJournalRecord {
            format_version: FORMAT_VERSION,
            transaction_id: active.transaction.transaction_id.clone(),
            journal_sequence: self.next_sequence,
            event: event as i32,
            resulting_phase: resulting as i32,
            previous_record_sha256: self.previous_hash.to_vec(),
            signed_manifest_sha256: active.signed_manifest_sha256.clone(),
            artifact: Some(active.artifact.clone()),
            prior_signed_artifact: prior
                .or_else(|| active.transaction.prior_signed_artifact.clone()),
            ownership_epoch: active.transaction.ownership_epoch,
        };
        self.append(&record)?;
        if let Some(active) = self.active.as_mut() {
            active.transaction.phase = resulting as i32;
            active.transaction.journal_sequence = record.journal_sequence;
        }
        Ok(())
    }

    fn append(&mut self, record: &UpdateJournalRecord) -> Result<()> {
        self.validate_retained_root()?;
        #[cfg(any(unix, windows))]
        verify_named_inode(&self.root, JOURNAL, &self.journal)?;
        if self.next_sequence == u64::MAX {
            return Err(UpdateError::CorruptJournal("sequence overflow"));
        }
        let bytes = record.encode_to_vec();
        if bytes.is_empty() || bytes.len() > MAX_RECORD_BYTES {
            return Err(UpdateError::CorruptJournal("record length outside bounds"));
        }
        let hash: [u8; 32] = Sha256::digest(&bytes).into();
        self.journal
            .write_all(&(bytes.len() as u32).to_be_bytes())?;
        self.journal.write_all(&bytes)?;
        self.journal.write_all(&hash)?;
        self.journal.sync_all()?;
        self.previous_hash = hash;
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(UpdateError::CorruptJournal("sequence overflow"))?;
        Ok(())
    }

    fn require(&self, transaction_id: &str, expected: UpdatePhase) -> Result<()> {
        if self.active_phase(transaction_id)? != expected {
            return Err(UpdateError::InvalidTransition);
        }
        Ok(())
    }

    fn active_phase(&self, transaction_id: &str) -> Result<UpdatePhase> {
        let active = self
            .active
            .as_ref()
            .ok_or(UpdateError::MismatchedTransaction)?;
        if active.transaction.transaction_id != transaction_id {
            return Err(UpdateError::MismatchedTransaction);
        }
        phase(active.transaction.phase)
    }

    fn highest_for(&self, channel: UpdateChannel) -> Result<u64> {
        Ok(self.highest[channel_index(channel)?])
    }

    fn persist_active(&self) -> Result<()> {
        self.validate_retained_root()?;
        let active = self.active.as_ref().ok_or(UpdateError::InvalidTransition)?;
        atomic_write(
            &self.root,
            ACTIVE_TRANSACTION,
            &active.transaction.encode_to_vec(),
        )
    }

    fn remove_active_file(&self) -> Result<()> {
        self.validate_retained_root()?;
        remove_named(&self.root, ACTIVE_TRANSACTION)
    }

    #[cfg(unix)]
    fn validate_retained_root(&self) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        verify_root_file(&self.root)?;
        let current = fs::symlink_metadata(&self.root_path)?;
        if current.file_type().is_symlink()
            || !current.file_type().is_dir()
            || (current.dev(), current.ino()) != self.root_identity
            || file_identity(&self.root)? != self.root_identity
        {
            return Err(UpdateError::InvalidRoot(
                "update root path identity changed",
            ));
        }
        Ok(())
    }

    #[cfg(windows)]
    fn validate_retained_root(&self) -> Result<()> {
        verify_root_file(&self.root)?;
        let current = crate::platform::secure_update_open(&self.root_path, true, false, false)?;
        if file_identity(&current)? != self.root_identity
            || file_identity(&self.root)? != self.root_identity
        {
            return Err(UpdateError::InvalidRoot(
                "update root path identity changed",
            ));
        }
        Ok(())
    }

    #[cfg(not(any(unix, windows)))]
    fn validate_retained_root(&self) -> Result<()> {
        Err(UpdateError::UnsupportedPlatform)
    }

    fn persist_highest(&mut self, channel: UpdateChannel, value: u64) -> Result<()> {
        self.validate_retained_root()?;
        let index = channel_index(channel)?;
        if value < self.highest[index] {
            return Err(UpdateError::RollbackRejected {
                highest: self.highest[index],
                requested: value,
            });
        }
        if value == self.highest[index] {
            return Ok(());
        }
        atomic_write(&self.root, highest_name(channel), &value.to_be_bytes())?;
        self.highest[index] = value;
        Ok(())
    }
}

fn validate_configured_key_policies(policies: &[ConfiguredUpdateManifestKeyPolicy]) -> Result<()> {
    configured_update_manifest_verifier(policies)
        .map(|_| ())
        .map_err(|_| {
            UpdateError::CorruptJournal("ambiguous or impossible configured release key policy")
        })
}

fn initial_effective_key_states(
    policies: &[ConfiguredUpdateManifestKeyPolicy],
) -> std::collections::BTreeMap<String, UpdateManifestKeyState> {
    policies
        .iter()
        .map(|policy| {
            let state = match policy.initial_state {
                ConfiguredUpdateManifestKeyState::Owned {
                    admitted_at_sequence,
                } => UpdateManifestKeyState::Owned {
                    admitted_at_sequence,
                    pending_retirement_sequence: policy.retire_at_sequence,
                },
                ConfiguredUpdateManifestKeyState::Candidate {
                    admissible_at_sequence,
                } => UpdateManifestKeyState::Candidate {
                    admissible_at_sequence,
                },
            };
            (policy.key_id.clone(), state)
        })
        .collect()
}

fn apply_owned_artifact(
    policies: &[ConfiguredUpdateManifestKeyPolicy],
    states: &mut std::collections::BTreeMap<String, UpdateManifestKeyState>,
    artifact: &UpdateArtifactIdentity,
) -> Result<()> {
    if policies.is_empty() {
        return Ok(());
    }
    let channel = channel(artifact.channel)?;
    let sequence = artifact.anti_rollback_sequence;
    let listed: std::collections::BTreeSet<_> = artifact.verified_key_ids.iter().collect();
    if listed.iter().any(|id| !states.contains_key(id.as_str())) {
        return Err(UpdateError::CorruptJournal(
            "OWNED artifact names unknown release key",
        ));
    }
    let before = states.clone();
    let previously_owned = |except: &str| {
        listed.iter().any(|id| {
            id.as_str() != except
                && policies
                    .iter()
                    .find(|policy| policy.key_id == id.as_str())
                    .is_some_and(|policy| policy.channel == channel)
                && match before.get(id.as_str()) {
                    Some(UpdateManifestKeyState::Owned { .. }) => true,
                    Some(UpdateManifestKeyState::Retired {
                        retired_after_sequence,
                        ..
                    }) => sequence <= *retired_after_sequence,
                    _ => false,
                }
        })
    };
    for policy in policies.iter().filter(|policy| policy.channel == channel) {
        match before.get(&policy.key_id) {
            Some(UpdateManifestKeyState::Candidate {
                admissible_at_sequence,
            }) if *admissible_at_sequence == sequence && listed.contains(&policy.key_id) => {
                if !previously_owned(&policy.key_id) {
                    return Err(UpdateError::CorruptJournal(
                        "candidate admission lacks prior OWNED countersigner",
                    ));
                }
                states.insert(
                    policy.key_id.clone(),
                    UpdateManifestKeyState::Owned {
                        admitted_at_sequence: sequence,
                        pending_retirement_sequence: policy.retire_at_sequence,
                    },
                );
            }
            Some(UpdateManifestKeyState::Owned {
                admitted_at_sequence,
                pending_retirement_sequence: Some(retirement),
            }) if *retirement == sequence && listed.contains(&policy.key_id) => {
                if !previously_owned(&policy.key_id) {
                    return Err(UpdateError::CorruptJournal(
                        "release key retirement lacks different OWNED countersigner",
                    ));
                }
                states.insert(
                    policy.key_id.clone(),
                    UpdateManifestKeyState::Retired {
                        admitted_at_sequence: *admitted_at_sequence,
                        retired_after_sequence: sequence,
                    },
                );
            }
            _ => {}
        }
    }
    Ok(())
}

fn replay_release_key_state(
    records: &[UpdateJournalRecord],
    policies: &[ConfiguredUpdateManifestKeyPolicy],
) -> Result<std::collections::BTreeMap<String, UpdateManifestKeyState>> {
    let mut states = initial_effective_key_states(policies);
    let mut last_owned = [0_u64; 2];
    for record in records {
        if UpdateJournalEvent::try_from(record.event).ok() != Some(UpdateJournalEvent::Owned) {
            continue;
        }
        let artifact = record
            .artifact
            .as_ref()
            .ok_or(UpdateError::CorruptJournal("OWNED record lacks artifact"))?;
        let index = channel_index(channel(artifact.channel)?)?;
        if artifact.anti_rollback_sequence <= last_owned[index] {
            return Err(UpdateError::CorruptJournal(
                "OWNED release key transitions are out of order",
            ));
        }
        last_owned[index] = artifact.anti_rollback_sequence;
        apply_owned_artifact(policies, &mut states, artifact)?;
    }
    Ok(states)
}

fn key_state_entries(
    states: &std::collections::BTreeMap<String, UpdateManifestKeyState>,
) -> Vec<ReleaseKeyStateEntry> {
    states
        .iter()
        .filter_map(|(key_id, state)| match state {
            UpdateManifestKeyState::Owned {
                admitted_at_sequence,
                ..
            } => Some(ReleaseKeyStateEntry {
                key_id: key_id.clone(),
                admitted_at_sequence: *admitted_at_sequence,
                retired_after_sequence: None,
            }),
            UpdateManifestKeyState::Retired {
                admitted_at_sequence,
                retired_after_sequence,
            } => Some(ReleaseKeyStateEntry {
                key_id: key_id.clone(),
                admitted_at_sequence: *admitted_at_sequence,
                retired_after_sequence: Some(*retired_after_sequence),
            }),
            UpdateManifestKeyState::Candidate { .. } => None,
        })
        .collect()
}

#[cfg(any(unix, windows))]
fn recover_release_key_state(
    root: &File,
    records: &[UpdateJournalRecord],
    policies: &[ConfiguredUpdateManifestKeyPolicy],
) -> Result<(
    std::collections::BTreeMap<String, UpdateManifestKeyState>,
    bool,
)> {
    let final_states = replay_release_key_state(records, policies)?;
    let mut file = match open_private_file(root, RELEASE_KEY_STATE, false, false) {
        Ok(file) => file,
        Err(UpdateError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((final_states, true));
        }
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let cache = ReleaseKeyStateCache::decode(bytes.as_slice())
        .map_err(|_| UpdateError::CorruptJournal("release key cache is malformed"))?;
    if cache.encode_to_vec() != bytes || cache.format_version != RELEASE_KEY_STATE_FORMAT_VERSION {
        return Err(UpdateError::CorruptJournal(
            "release key cache is noncanonical",
        ));
    }
    let last = records.last().map_or(0, |record| record.journal_sequence);
    if cache.journal_sequence > last {
        return Err(UpdateError::CorruptJournal(
            "release key cache is ahead of journal",
        ));
    }
    let prefix_len = usize::try_from(cache.journal_sequence)
        .map_err(|_| UpdateError::CorruptJournal("release key cache sequence overflow"))?;
    let prefix = &records[..prefix_len.min(records.len())];
    if prefix.len() != prefix_len {
        return Err(UpdateError::CorruptJournal(
            "release key cache is ahead of journal",
        ));
    }
    let expected_hash = prefix.last().map_or(ZERO_HASH.as_slice(), |record| {
        // The frame hash is the next record's previous hash, or recovered below for the final cache.
        record.previous_record_sha256.as_slice()
    });
    let actual_checkpoint_hash = if prefix_len == records.len() {
        records.last().map_or(ZERO_HASH.to_vec(), |record| {
            Sha256::digest(record.encode_to_vec()).to_vec()
        })
    } else {
        records[prefix_len].previous_record_sha256.clone()
    };
    let _ = expected_hash;
    if cache.journal_hash != actual_checkpoint_hash {
        return Err(UpdateError::CorruptJournal(
            "release key cache journal hash mismatch",
        ));
    }
    let prefix_states = replay_release_key_state(prefix, policies)?;
    if cache.entries != key_state_entries(&prefix_states) {
        return Err(UpdateError::CorruptJournal(
            "release key cache state mismatch",
        ));
    }
    Ok((final_states, cache.journal_sequence != last))
}

#[cfg(any(unix, windows))]
fn persist_release_key_state(
    root: &File,
    records: &[UpdateJournalRecord],
    states: &std::collections::BTreeMap<String, UpdateManifestKeyState>,
) -> Result<()> {
    let sequence = records.last().map_or(0, |record| record.journal_sequence);
    let hash = records.last().map_or(ZERO_HASH.to_vec(), |record| {
        Sha256::digest(record.encode_to_vec()).to_vec()
    });
    persist_release_key_state_from_position(root, sequence, &hash, states)
}

#[cfg(any(unix, windows))]
fn persist_release_key_state_from_position(
    root: &File,
    journal_sequence: u64,
    journal_hash: &[u8],
    states: &std::collections::BTreeMap<String, UpdateManifestKeyState>,
) -> Result<()> {
    let cache = ReleaseKeyStateCache {
        format_version: RELEASE_KEY_STATE_FORMAT_VERSION,
        journal_sequence,
        journal_hash: journal_hash.to_vec(),
        entries: key_state_entries(states),
    };
    atomic_write(root, RELEASE_KEY_STATE, &cache.encode_to_vec())
}

#[cfg(any(unix, windows))]
fn validate_owner(owner: &[u8]) -> Result<()> {
    if owner.len() != 16 || owner.iter().all(|byte| *byte == 0) {
        return Err(UpdateError::InvalidStagedArtifact(
            "owner attachment ID must be 16 nonzero bytes",
        ));
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn validate_owner(_owner: &[u8]) -> Result<()> {
    Err(UpdateError::UnsupportedPlatform)
}

fn stage_key_matches(record: &StagedArtifactRecord, owner: &[u8], object_id: &str) -> bool {
    record.owner_attachment_id == owner
        && record
            .identity
            .as_ref()
            .is_some_and(|identity| identity.object_id == object_id)
}

#[cfg(any(unix, windows))]
fn artifact_filename(digest: &[u8]) -> Result<String> {
    if digest.len() != 32 {
        return Err(UpdateError::InvalidStagedArtifact("artifact digest length"));
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push(HEX[(byte >> 4) as usize] as char);
        hex.push(HEX[(byte & 0x0f) as usize] as char);
    }
    #[cfg(unix)]
    return Ok(format!("artifact-{hex}.bin"));
    #[cfg(windows)]
    return Ok(format!("artifact-{hex}.exe"));
}

#[cfg(any(unix, windows))]
fn validate_staged_record(record: &StagedArtifactRecord) -> Result<()> {
    validate_owner(&record.owner_attachment_id)?;
    let manifest = record
        .signed_manifest
        .as_ref()
        .ok_or(UpdateError::InvalidStagedArtifact("manifest missing"))?;
    let identity = record
        .identity
        .as_ref()
        .ok_or(UpdateError::InvalidStagedArtifact("identity missing"))?;
    validate_artifact(identity)
        .map_err(|_| UpdateError::InvalidStagedArtifact("identity invariant failed"))?;
    validate_manifest_binding(manifest, identity)
        .map_err(|_| UpdateError::InvalidStagedArtifact("manifest binding mismatch"))?;
    if record.declared_size > MAX_ARTIFACT_BYTES
        || record.artifact_sha256.len() != 32
        || identity.artifact_sha256 != record.artifact_sha256
        || artifact_filename(&record.artifact_sha256)? != record.artifact_filename
    {
        return Err(UpdateError::InvalidStagedArtifact(
            "record binding mismatch",
        ));
    }
    Ok(())
}

#[cfg(any(unix, windows))]
fn installed_from_stage(record: &StagedArtifactRecord) -> Result<InstalledReleaseRecord> {
    validate_staged_record(record)?;
    Ok(InstalledReleaseRecord {
        format_version: INSTALLED_FORMAT_VERSION,
        artifact_filename: record.artifact_filename.clone(),
        declared_size: record.declared_size,
        artifact_sha256: record.artifact_sha256.clone(),
        signed_manifest: record.signed_manifest.clone(),
        identity: record.identity.clone(),
    })
}

#[cfg(any(unix, windows))]
fn validate_installed_record(record: &InstalledReleaseRecord) -> Result<()> {
    let staged = StagedArtifactRecord {
        owner_attachment_id: vec![1; 16],
        signed_manifest: record.signed_manifest.clone(),
        identity: record.identity.clone(),
        declared_size: record.declared_size,
        artifact_filename: record.artifact_filename.clone(),
        artifact_sha256: record.artifact_sha256.clone(),
    };
    if record.format_version != INSTALLED_FORMAT_VERSION {
        return Err(UpdateError::InvalidStagedArtifact("format version"));
    }
    validate_staged_record(&staged)
        .map_err(|_| UpdateError::InvalidStagedArtifact("record binding mismatch"))
}

#[cfg(any(unix, windows))]
fn load_installed_release(root: &File, name: &str) -> Result<Option<InstalledReleaseRecord>> {
    let file = match open_private_file(root, name, false, false) {
        Ok(file) => file,
        Err(UpdateError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None)
        }
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take((MAX_RECORD_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    let record = InstalledReleaseRecord::decode(bytes.as_slice())
        .map_err(|_| UpdateError::InvalidStagedArtifact("invalid protobuf"))?;
    if bytes.is_empty() || bytes.len() > MAX_RECORD_BYTES || record.encode_to_vec() != bytes {
        return Err(UpdateError::InvalidStagedArtifact("noncanonical protobuf"));
    }
    validate_installed_record(&record)?;
    let artifact = open_verified_artifact(
        root,
        &record.artifact_filename,
        record.declared_size,
        &record.artifact_sha256,
    )?;
    verify_named_executable(root, &record.artifact_filename, &artifact)?;
    Ok(Some(record))
}

#[cfg(any(unix, windows))]
fn persist_installed_release(
    root: &File,
    name: &str,
    record: &InstalledReleaseRecord,
) -> Result<()> {
    validate_installed_record(record)?;
    atomic_write(root, name, &record.encode_to_vec())
}

#[cfg(unix)]
fn running_update_channel() -> UpdateChannel {
    if crate::build_info::channel() == "preview" {
        UpdateChannel::Preview
    } else {
        UpdateChannel::Stable
    }
}

#[cfg(unix)]
fn running_target_os() -> crate::protocol::axis_link_v1::generated::TargetOs {
    #[cfg(target_os = "linux")]
    return crate::protocol::axis_link_v1::generated::TargetOs::Linux;
    #[cfg(target_os = "macos")]
    return crate::protocol::axis_link_v1::generated::TargetOs::Macos;
    #[cfg(windows)]
    return crate::protocol::axis_link_v1::generated::TargetOs::Windows;
    #[allow(unreachable_code)]
    crate::protocol::axis_link_v1::generated::TargetOs::Unspecified
}

#[cfg(unix)]
fn running_target_arch() -> crate::protocol::axis_link_v1::generated::TargetArch {
    #[cfg(target_arch = "x86_64")]
    return crate::protocol::axis_link_v1::generated::TargetArch::X8664;
    #[cfg(target_arch = "aarch64")]
    return crate::protocol::axis_link_v1::generated::TargetArch::Aarch64;
    #[allow(unreachable_code)]
    crate::protocol::axis_link_v1::generated::TargetArch::Unspecified
}

fn validate_pointer_state(
    transaction: Option<&ActiveTransaction>,
    active: Option<&InstalledReleaseRecord>,
    prior: Option<&InstalledReleaseRecord>,
) -> Result<()> {
    let Some(active_record) = active else {
        if prior.is_some() {
            return Err(UpdateError::InvalidStagedArtifact("prior without active"));
        }
        return Ok(());
    };
    if let Some(prior_record) = prior {
        let active_identity = active_record.identity.as_ref();
        let prior_identity = prior_record.identity.as_ref();
        if active_identity == prior_identity {
            let split_write = transaction.is_some_and(|value| {
                matches!(
                    phase(value.transaction.phase),
                    Ok(UpdatePhase::Commit | UpdatePhase::Rollback)
                ) && value.transaction.prior_signed_artifact.as_ref() == active_identity
            });
            if !split_write {
                return Err(UpdateError::InvalidStagedArtifact(
                    "active and prior are identical",
                ));
            }
        } else {
            let active_identity = active_identity.ok_or(UpdateError::InvalidStagedArtifact(
                "active identity missing",
            ))?;
            let prior_identity = prior_identity
                .ok_or(UpdateError::InvalidStagedArtifact("prior identity missing"))?;
            if active_identity.channel != prior_identity.channel
                || active_identity.anti_rollback_sequence == prior_identity.anti_rollback_sequence
            {
                return Err(UpdateError::InvalidStagedArtifact(
                    "active/prior sequence binding",
                ));
            }
        }
    }
    Ok(())
}

#[cfg(any(unix, windows))]
fn load_staged_index(root: &File) -> Result<Vec<StagedArtifactRecord>> {
    let mut file = match open_private_file(root, STAGED_INDEX, false, false) {
        Ok(file) => file,
        Err(UpdateError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Vec::new())
        }
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    std::io::Read::by_ref(&mut file)
        .take((MAX_RECORD_BYTES as u64 * MAX_STAGED_ARTIFACTS as u64) + 1)
        .read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > MAX_RECORD_BYTES * MAX_STAGED_ARTIFACTS {
        return Err(UpdateError::InvalidStagedArtifact(
            "index length outside bounds",
        ));
    }
    let index = StagedArtifactIndex::decode(bytes.as_slice())
        .map_err(|_| UpdateError::InvalidStagedArtifact("invalid staged index protobuf"))?;
    if index.encode_to_vec() != bytes || index.format_version != STAGED_FORMAT_VERSION {
        return Err(UpdateError::InvalidStagedArtifact(
            "noncanonical staged index",
        ));
    }
    if index.records.len() > MAX_STAGED_ARTIFACTS {
        return Err(UpdateError::StagedArtifactLimit);
    }
    for (position, record) in index.records.iter().enumerate() {
        validate_staged_record(record)?;
        if index.records[..position].iter().any(|prior| {
            stage_key_matches(
                prior,
                &record.owner_attachment_id,
                record
                    .identity
                    .as_ref()
                    .map_or("", |identity| &identity.object_id),
            )
        }) {
            return Err(UpdateError::InvalidStagedArtifact(
                "duplicate owner/object binding",
            ));
        }
        let file = open_verified_artifact(
            root,
            &record.artifact_filename,
            record.declared_size,
            &record.artifact_sha256,
        )?;
        verify_named_executable(root, &record.artifact_filename, &file)?;
    }
    Ok(index.records)
}

#[cfg(any(unix, windows))]
fn persist_staged_index(root: &File, records: &[StagedArtifactRecord]) -> Result<()> {
    let bytes = StagedArtifactIndex {
        format_version: STAGED_FORMAT_VERSION,
        records: records.to_vec(),
    }
    .encode_to_vec();
    let mut last_collision = None;
    for attempt in 0..128_u64 {
        let name = format!(".staged-index.{}.{}.tmp", std::process::id(), attempt);
        let mut file = match create_private_file(root, &name) {
            Ok(file) => file,
            Err(UpdateError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_collision = Some(error);
                continue;
            }
            Err(error) => return Err(error),
        };
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            verify_named_inode(root, &name, &file)?;
            rename_named(root, &name, STAGED_INDEX)?;
            root.sync_all()?;
            verify_named_inode(root, STAGED_INDEX, &file)
        })();
        if result.is_err() {
            let _ = remove_named(root, &name);
        }
        return result;
    }
    Err(last_collision.map_or(
        UpdateError::InvalidStagedArtifact("staged index temporary collision limit"),
        UpdateError::Io,
    ))
}

#[cfg(unix)]
fn open_source_artifact(path: &Path) -> Result<File> {
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| UpdateError::InvalidStagedArtifact("NUL source path"))?;
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    verify_source_file(&file)?;
    Ok(file)
}

#[cfg(unix)]
fn verify_source_file(file: &File) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.nlink() != 1
        || metadata.permissions().mode() & 0o077 != 0
        || metadata.permissions().mode() & 0o400 == 0
    {
        return Err(UpdateError::InvalidStagedArtifact(
            "source is not a private current-user single-link regular file",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn create_artifact_temp(root: &File) -> Result<(File, String)> {
    let mut last_collision = None;
    for attempt in 0..128_u64 {
        let name = format!(".artifact-import.{}.{}.tmp", std::process::id(), attempt);
        match create_private_file(root, &name) {
            Ok(file) => return Ok((file, name)),
            Err(UpdateError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_collision = Some(error)
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_collision.map_or(
        UpdateError::InvalidStagedArtifact("artifact temporary collision limit"),
        UpdateError::Io,
    ))
}

#[cfg(any(unix, windows))]
fn copy_bounded_hash(source: &mut File, target: &mut File) -> Result<(u64, [u8; 32])> {
    let mut hash = Sha256::new();
    let mut size = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = source.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        size = size
            .checked_add(read as u64)
            .ok_or(UpdateError::InvalidStagedArtifact("artifact size overflow"))?;
        if size > MAX_ARTIFACT_BYTES {
            return Err(UpdateError::InvalidStagedArtifact(
                "artifact exceeds copy bound",
            ));
        }
        target.write_all(&buffer[..read])?;
        hash.update(&buffer[..read]);
    }
    Ok((size, hash.finalize().into()))
}

#[cfg(unix)]
fn set_executable(file: &File) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(unix)]
fn verify_executable(file: &File) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.nlink() != 1
        || metadata.permissions().mode() & 0o777 != 0o700
    {
        return Err(UpdateError::InvalidStagedArtifact(
            "artifact metadata changed",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn verify_named_executable(root: &File, name: &str, retained: &File) -> Result<()> {
    let current = open_artifact_unverified(root, name)?;
    verify_executable(retained)?;
    verify_executable(&current)?;
    if file_identity(retained)? != file_identity(&current)? {
        return Err(UpdateError::InvalidRoot("artifact path identity changed"));
    }
    Ok(())
}

#[cfg(unix)]
fn open_verified_artifact(root: &File, name: &str, size: u64, digest: &[u8]) -> Result<File> {
    let mut file = open_artifact_unverified(root, name)?;
    verify_executable(&file)?;
    if file.metadata()?.len() != size || size > MAX_ARTIFACT_BYTES {
        return Err(UpdateError::InvalidStagedArtifact("artifact size changed"));
    }
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    if hash.finalize().as_slice() != digest {
        return Err(UpdateError::InvalidStagedArtifact(
            "artifact digest changed",
        ));
    }
    file.seek(SeekFrom::Start(0))?;
    Ok(file)
}

#[cfg(unix)]
fn open_artifact_unverified(root: &File, name: &str) -> Result<File> {
    let name = component(name)?;
    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        Err(std::io::Error::last_os_error().into())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

#[cfg(unix)]
fn link_named_noreplace(root: &File, from: &str, to: &str) -> Result<()> {
    let from = component(from)?;
    let to = component(to)?;
    if unsafe {
        libc::linkat(
            root.as_raw_fd(),
            from.as_ptr(),
            root.as_raw_fd(),
            to.as_ptr(),
            0,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(any(unix, windows))]
fn coordinator_stage_name(name: &str) -> bool {
    let artifact = name
        .strip_prefix("artifact-")
        .and_then(|value| {
            #[cfg(unix)]
            {
                value.strip_suffix(".bin")
            }
            #[cfg(windows)]
            {
                value.strip_suffix(".exe")
            }
        })
        .is_some_and(|hex| {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        });
    let temp = name
        .strip_prefix(".artifact-import.")
        .and_then(|value| value.strip_suffix(".tmp"))
        .is_some_and(|middle| {
            let mut parts = middle.split('.');
            parts.next().is_some_and(|part| {
                !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
            }) && parts.next().is_some_and(|part| {
                !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
            }) && parts.next().is_none()
        });
    artifact || temp
}

#[cfg(any(target_os = "linux", target_os = "android"))]
unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

#[cfg(unix)]
fn directory_names(root: &File) -> Result<Vec<String>> {
    // A dup shares the directory stream offset with the retained root and makes
    // later scans silently empty. Open `.` relative to the retained descriptor
    // so every bounded scan gets an independent open-file description.
    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            c".".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let directory = unsafe { libc::fdopendir(fd) };
    if directory.is_null() {
        unsafe { libc::close(fd) };
        return Err(std::io::Error::last_os_error().into());
    }
    let mut names = Vec::new();
    loop {
        unsafe { *errno_location() = 0 };
        let entry = unsafe { libc::readdir(directory) };
        if entry.is_null() {
            let error = std::io::Error::last_os_error();
            unsafe { libc::closedir(directory) };
            if error.raw_os_error() != Some(0) {
                return Err(error.into());
            }
            return Ok(names);
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        let name = name
            .to_str()
            .map_err(|_| UpdateError::InvalidRoot("non-UTF8 coordinator child"))?;
        if name != "." && name != ".." {
            names.push(name.to_owned());
        }
    }
}

#[cfg(unix)]
fn garbage_collect_staged(
    root: &File,
    records: &[StagedArtifactRecord],
    active: Option<&InstalledReleaseRecord>,
    prior: Option<&InstalledReleaseRecord>,
) -> Result<()> {
    verify_root_file(root)?;
    for name in directory_names(root)? {
        if coordinator_stage_name(&name)
            && !records
                .iter()
                .any(|record| record.artifact_filename == name)
            && active.is_none_or(|record| record.artifact_filename != name)
            && prior.is_none_or(|record| record.artifact_filename != name)
        {
            let file = open_private_file_unverified(root, &name)?;
            if name.starts_with("artifact-") {
                verify_executable(&file)?;
            } else {
                verify_private_file(&file)?;
            }
            verify_named_inode_any_mode(root, &name, &file)?;
            remove_named(root, &name)?;
        }
    }
    root.sync_all()?;
    Ok(())
}

#[cfg(unix)]
fn verify_named_inode_any_mode(root: &File, name: &str, retained: &File) -> Result<()> {
    let current = open_private_file_unverified(root, name)?;
    if file_identity(&current)? != file_identity(retained)? {
        return Err(UpdateError::InvalidRoot("child path identity changed"));
    }
    Ok(())
}

fn legal_transition(current: UpdatePhase, event: UpdateJournalEvent) -> Result<UpdatePhase> {
    match (current, event) {
        (UpdatePhase::Idle, UpdateJournalEvent::Prepare) => Ok(UpdatePhase::Prepare),
        (UpdatePhase::Prepare, UpdateJournalEvent::Verified) => Ok(UpdatePhase::Verify),
        (UpdatePhase::Verify, UpdateJournalEvent::Ready) => Ok(UpdatePhase::Ready),
        (UpdatePhase::Ready, UpdateJournalEvent::Commit) => Ok(UpdatePhase::Commit),
        (UpdatePhase::Commit, UpdateJournalEvent::Owned) => Ok(UpdatePhase::Owned),
        (UpdatePhase::Commit, UpdateJournalEvent::RollbackBegin) => Ok(UpdatePhase::Rollback),
        (UpdatePhase::Rollback, UpdateJournalEvent::RollbackOwned) => Ok(UpdatePhase::Rollback),
        (
            UpdatePhase::Prepare
            | UpdatePhase::Verify
            | UpdatePhase::Ready
            | UpdatePhase::Commit
            | UpdatePhase::Rollback,
            UpdateJournalEvent::Failed,
        ) => Ok(UpdatePhase::Failed),
        _ => Err(UpdateError::InvalidTransition),
    }
}

#[cfg(any(unix, windows))]
fn recover_journal(root: &File, file: &mut File) -> Result<(Vec<UpdateJournalRecord>, [u8; 32])> {
    verify_private_file(file)?;
    file.seek(SeekFrom::Start(0))?;
    let file_len = file.metadata()?.len();
    if file_len > MAX_JOURNAL_BYTES {
        return Err(UpdateError::CorruptJournal("journal exceeds scan bound"));
    }
    let mut records = Vec::new();
    let mut previous = ZERO_HASH;
    let mut expected_sequence = 1_u64;
    let mut offset = 0_u64;
    while offset < file_len {
        let remaining = file_len - offset;
        if remaining < 4 {
            truncate_torn_tail(file, offset)?;
            break;
        }
        let mut length = [0; 4];
        file.read_exact(&mut length)?;
        let length = u32::from_be_bytes(length) as usize;
        if length == 0 || length > MAX_RECORD_BYTES {
            return Err(UpdateError::CorruptJournal("invalid frame length"));
        }
        let frame_len = 4_u64 + length as u64 + 32;
        if remaining < frame_len {
            truncate_torn_tail(file, offset)?;
            break;
        }
        let mut bytes = vec![0; length];
        let mut stored_hash = [0; 32];
        file.read_exact(&mut bytes)?;
        file.read_exact(&mut stored_hash)?;
        let actual_hash: [u8; 32] = Sha256::digest(&bytes).into();
        if actual_hash != stored_hash {
            return Err(UpdateError::CorruptJournal("record hash mismatch"));
        }
        let record = UpdateJournalRecord::decode(bytes.as_slice())
            .map_err(|_| UpdateError::CorruptJournal("invalid record protobuf"))?;
        if record.encode_to_vec() != bytes {
            return Err(UpdateError::CorruptJournal("noncanonical record protobuf"));
        }
        validate_record(&record, expected_sequence, &previous)?;
        validate_replay_transition(records.last(), &record)?;
        previous = stored_hash;
        expected_sequence = expected_sequence
            .checked_add(1)
            .ok_or(UpdateError::CorruptJournal("sequence overflow"))?;
        records.push(record);
        offset += frame_len;
    }
    file.seek(SeekFrom::End(0))?;
    verify_named_inode(root, JOURNAL, file)?;
    Ok((records, previous))
}

fn validate_record(record: &UpdateJournalRecord, sequence: u64, previous: &[u8; 32]) -> Result<()> {
    let artifact = record
        .artifact
        .as_ref()
        .ok_or(UpdateError::CorruptJournal("artifact missing"))?;
    validate_artifact(artifact)
        .map_err(|_| UpdateError::CorruptJournal("artifact invariant failed"))?;
    if record.format_version != FORMAT_VERSION
        || record.journal_sequence != sequence
        || record.previous_record_sha256.as_slice() != previous
        || record.signed_manifest_sha256.len() != 32
        || record.transaction_id.is_empty()
        || record.transaction_id.len() > MAX_PARTICIPANT_ID_BYTES
        || record.ownership_epoch == 0
    {
        return Err(UpdateError::CorruptJournal("record invariant failed"));
    }
    let _ = phase(record.resulting_phase)?;
    let _ = UpdateJournalEvent::try_from(record.event)
        .map_err(|_| UpdateError::CorruptJournal("unknown journal event"))?;
    if let Some(prior) = record.prior_signed_artifact.as_ref() {
        validate_artifact(prior)
            .map_err(|_| UpdateError::CorruptJournal("prior artifact invariant failed"))?;
    }
    Ok(())
}

fn validate_replay_transition(
    previous: Option<&UpdateJournalRecord>,
    record: &UpdateJournalRecord,
) -> Result<()> {
    let event = UpdateJournalEvent::try_from(record.event)
        .map_err(|_| UpdateError::CorruptJournal("unknown journal event"))?;
    let current = match previous {
        Some(previous)
            if !matches!(
                phase(previous.resulting_phase)?,
                UpdatePhase::Owned | UpdatePhase::Failed
            ) =>
        {
            if previous.transaction_id != record.transaction_id
                || previous.signed_manifest_sha256 != record.signed_manifest_sha256
                || previous.artifact != record.artifact
                || previous.ownership_epoch != record.ownership_epoch
            {
                return Err(UpdateError::CorruptJournal("transaction identity changed"));
            }
            phase(previous.resulting_phase)?
        }
        _ => UpdatePhase::Idle,
    };
    if legal_transition(current, event)? as i32 != record.resulting_phase {
        return Err(UpdateError::CorruptJournal(
            "event and resulting phase disagree",
        ));
    }
    if matches!(
        event,
        UpdateJournalEvent::RollbackBegin | UpdateJournalEvent::RollbackOwned
    ) && previous.and_then(|value| value.prior_signed_artifact.as_ref())
        != record.prior_signed_artifact.as_ref()
    {
        return Err(UpdateError::CorruptJournal(
            "rollback prior artifact changed",
        ));
    }
    Ok(())
}

fn replay(
    records: Vec<UpdateJournalRecord>,
    durable: Option<UpdateTransaction>,
) -> Result<Option<ActiveTransaction>> {
    let Some(last) = records.last() else {
        // Snapshot-before-PREPARE crash: it was never admitted and is discarded by open().
        return Ok(None);
    };
    let last_phase = phase(last.resulting_phase)?;
    if matches!(last_phase, UpdatePhase::Owned | UpdatePhase::Failed) {
        return Ok(None);
    }
    let artifact = last
        .artifact
        .clone()
        .ok_or(UpdateError::CorruptJournal("artifact missing"))?;
    let mut transaction = durable.ok_or(UpdateError::CorruptJournal(
        "active transaction snapshot missing",
    ))?;
    validate_transaction_snapshot(&transaction, &artifact, &last.signed_manifest_sha256)?;
    if transaction.transaction_id != last.transaction_id
        || transaction.ownership_epoch != last.ownership_epoch
    {
        return Err(UpdateError::CorruptJournal(
            "active transaction snapshot mismatch",
        ));
    }
    transaction.phase = last.resulting_phase;
    transaction.journal_sequence = last.journal_sequence;
    transaction.prior_signed_artifact = last.prior_signed_artifact.clone();
    match last_phase {
        UpdatePhase::Prepare => transaction.verified_runnable_binary = false,
        UpdatePhase::Verify | UpdatePhase::Ready | UpdatePhase::Commit | UpdatePhase::Rollback
            if !transaction.verified_runnable_binary =>
        {
            return Err(UpdateError::CorruptJournal("runnable proof missing"));
        }
        _ => {}
    }
    Ok(Some(ActiveTransaction {
        transaction,
        signed_manifest_sha256: last.signed_manifest_sha256.clone(),
        artifact,
    }))
}

fn validate_transaction_snapshot(
    transaction: &UpdateTransaction,
    artifact: &UpdateArtifactIdentity,
    signed_hash: &[u8],
) -> Result<()> {
    let manifest = transaction
        .signed_manifest
        .as_ref()
        .ok_or(UpdateError::CorruptJournal("signed manifest missing"))?;
    let hash = Sha256::digest(manifest.encode_to_vec());
    if transaction.transaction_id.is_empty()
        || transaction.transaction_id.len() > MAX_PARTICIPANT_ID_BYTES
        || transaction.staged_object_id != artifact.object_id
        || transaction.ownership_epoch == 0
        || hash.as_slice() != signed_hash
        || transaction.participant_attachment_ids.len() > MAX_PARTICIPANTS
        || transaction
            .participant_attachment_ids
            .iter()
            .any(|id| id.is_empty() || id.len() > MAX_PARTICIPANT_ID_BYTES)
    {
        return Err(UpdateError::CorruptJournal(
            "active transaction snapshot mismatch",
        ));
    }
    validate_manifest_binding(manifest, artifact)
        .map_err(|_| UpdateError::CorruptJournal("manifest binding mismatch"))
}

fn validate_admission(
    transaction_id: &str,
    manifest: &SignedUpdateManifest,
    artifact: &UpdateArtifactIdentity,
    participants: &[Vec<u8>],
    epoch: u64,
) -> Result<()> {
    if transaction_id.is_empty()
        || transaction_id.len() > MAX_PARTICIPANT_ID_BYTES
        || epoch == 0
        || artifact.anti_rollback_sequence == 0
        || participants.len() > MAX_PARTICIPANTS
        || participants
            .iter()
            .any(|id| id.is_empty() || id.len() > MAX_PARTICIPANT_ID_BYTES)
    {
        return Err(UpdateError::InvalidTransition);
    }
    validate_artifact(artifact)?;
    validate_manifest_binding(manifest, artifact)
}

fn validate_artifact(artifact: &UpdateArtifactIdentity) -> Result<()> {
    if artifact.object_id.is_empty()
        || artifact.object_id.len() > MAX_PARTICIPANT_ID_BYTES
        || artifact.manifest_sha256.len() != 32
        || artifact.artifact_sha256.len() != 32
        || artifact.version.is_empty()
        || artifact.verified_key_ids.is_empty()
        || artifact.verified_key_ids.len() > MAX_PARTICIPANTS
        || artifact
            .verified_key_ids
            .iter()
            .any(|id| id.is_empty() || id.len() > MAX_PARTICIPANT_ID_BYTES)
    {
        return Err(UpdateError::InvalidTransition);
    }
    let _ = channel(artifact.channel)?;
    Ok(())
}

fn validate_manifest_binding(
    manifest: &SignedUpdateManifest,
    artifact: &UpdateArtifactIdentity,
) -> Result<()> {
    if manifest.manifest_protobuf.is_empty()
        || manifest.manifest_protobuf.len() > MAX_RECORD_BYTES
        || Sha256::digest(&manifest.manifest_protobuf).as_slice() != artifact.manifest_sha256
    {
        return Err(UpdateError::InvalidTransition);
    }
    Ok(())
}

#[cfg(any(unix, windows))]
fn reconcile_highest(
    root: &File,
    records: &[UpdateJournalRecord],
    highest: &mut [u64; 2],
) -> Result<()> {
    let mut committed = [0_u64; 2];
    for record in records {
        if record.event == UpdateJournalEvent::Commit as i32 {
            let artifact = record
                .artifact
                .as_ref()
                .ok_or(UpdateError::CorruptJournal("COMMIT artifact missing"))?;
            let index = channel_index(channel(artifact.channel)?)?;
            committed[index] = committed[index].max(artifact.anti_rollback_sequence);
        }
    }
    for channel in [UpdateChannel::Stable, UpdateChannel::Preview] {
        let index = channel_index(channel)?;
        if highest[index] > committed[index] {
            return Err(UpdateError::CorruptJournal(
                "highest fence exceeds durable COMMIT",
            ));
        }
        if highest[index] < committed[index] {
            atomic_write(root, highest_name(channel), &committed[index].to_be_bytes())?;
            highest[index] = committed[index];
        }
    }
    Ok(())
}

#[cfg(any(unix, windows))]
fn read_active_transaction(root: &File) -> Result<Option<UpdateTransaction>> {
    let file = match open_private_file(root, ACTIVE_TRANSACTION, false, false) {
        Ok(file) => file,
        Err(UpdateError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None)
        }
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take((MAX_RECORD_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > MAX_RECORD_BYTES {
        return Err(UpdateError::CorruptJournal(
            "active transaction snapshot length",
        ));
    }
    let transaction = UpdateTransaction::decode(bytes.as_slice())
        .map_err(|_| UpdateError::CorruptJournal("invalid active transaction snapshot"))?;
    if transaction.encode_to_vec() != bytes {
        return Err(UpdateError::CorruptJournal(
            "noncanonical active transaction snapshot",
        ));
    }
    Ok(Some(transaction))
}

fn truncate_torn_tail(file: &mut File, offset: u64) -> Result<()> {
    warn!(offset, "truncating torn final update journal frame");
    file.set_len(offset)?;
    file.seek(SeekFrom::Start(offset))?;
    file.sync_all()?;
    Ok(())
}

#[cfg(any(unix, windows))]
fn read_highest(root: &File, channel: UpdateChannel) -> Result<u64> {
    let mut file = match open_private_file(root, highest_name(channel), false, false) {
        Ok(file) => file,
        Err(UpdateError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(0)
        }
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if bytes.len() != 8 {
        return Err(UpdateError::CorruptJournal("invalid highest-sequence file"));
    }
    let mut value = [0; 8];
    value.copy_from_slice(&bytes);
    Ok(u64::from_be_bytes(value))
}

#[cfg(unix)]
fn atomic_write(root: &File, name: &str, bytes: &[u8]) -> Result<()> {
    verify_root_file(root)?;
    let mut last_error = None;
    for attempt in 0..128_u64 {
        let temporary = format!(".{name}.{}.{}.tmp", std::process::id(), attempt);
        match create_private_file(root, &temporary) {
            Ok(mut file) => {
                file.write_all(bytes)?;
                file.sync_all()?;
                verify_named_inode(root, &temporary, &file)?;
                rename_named(root, &temporary, name)?;
                root.sync_all()?;
                verify_named_inode(root, name, &file)?;
                return Ok(());
            }
            Err(UpdateError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = Some(error)
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error.map_or(
        UpdateError::CorruptJournal("temporary collision limit"),
        UpdateError::Io,
    ))
}

#[cfg(not(any(unix, windows)))]
fn atomic_write(_root: &File, _name: &str, _bytes: &[u8]) -> Result<()> {
    Err(UpdateError::UnsupportedPlatform)
}

fn channel(value: i32) -> Result<UpdateChannel> {
    UpdateChannel::try_from(value).map_err(|_| UpdateError::InvalidTransition)
}

fn channel_index(channel: UpdateChannel) -> Result<usize> {
    match channel {
        UpdateChannel::Stable => Ok(0),
        UpdateChannel::Preview => Ok(1),
        UpdateChannel::Unspecified => Err(UpdateError::InvalidTransition),
    }
}

fn highest_name(channel: UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => "stable.highest",
        UpdateChannel::Preview => "preview.highest",
        UpdateChannel::Unspecified => "invalid.highest",
    }
}

fn phase(value: i32) -> Result<UpdatePhase> {
    UpdatePhase::try_from(value).map_err(|_| UpdateError::CorruptJournal("unknown phase"))
}

#[cfg(unix)]
fn open_update_root(path: &Path) -> Result<File> {
    open_update_root_with_creation(path, true)
}

#[cfg(unix)]
fn open_existing_update_root(path: &Path) -> Result<File> {
    open_update_root_with_creation(path, false)
}

#[cfg(unix)]
fn open_update_root_with_creation(path: &Path, create: bool) -> Result<File> {
    use std::os::unix::ffi::OsStrExt;
    if !path.is_absolute() {
        return Err(UpdateError::InvalidRoot("path must be absolute"));
    }
    let fd = unsafe {
        libc::open(
            c"/".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut current = unsafe { File::from_raw_fd(fd) };
    for component in path.components() {
        use std::path::Component;
        let Component::Normal(part) = component else {
            if matches!(component, Component::RootDir | Component::CurDir) {
                continue;
            }
            return Err(UpdateError::InvalidRoot("invalid path component"));
        };
        let name = CString::new(part.as_bytes())
            .map_err(|_| UpdateError::InvalidRoot("NUL path component"))?;
        let mut next = openat_directory(&current, &name);
        if create
            && next
                .as_ref()
                .is_err_and(|e| e.raw_os_error() == Some(libc::ENOENT))
        {
            let rc = unsafe { libc::mkdirat(current.as_raw_fd(), name.as_ptr(), 0o700) };
            if rc != 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) {
                return Err(std::io::Error::last_os_error().into());
            }
            current.sync_all()?;
            next = openat_directory(&current, &name);
        }
        current = next.map_err(|error| {
            if error.raw_os_error() == Some(libc::ENOENT) {
                UpdateError::Io(error)
            } else {
                UpdateError::InvalidRoot("unsafe path component")
            }
        })?;
    }
    verify_root_file(&current)?;
    Ok(current)
}

#[cfg(unix)]
fn openat_directory(parent: &File, name: &CStr) -> std::io::Result<File> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

#[cfg(unix)]
fn component(name: &str) -> Result<CString> {
    if name.is_empty() || name.as_bytes().contains(&b'/') {
        return Err(UpdateError::InvalidRoot("invalid child name"));
    }
    CString::new(name).map_err(|_| UpdateError::InvalidRoot("invalid child name"))
}

#[cfg(unix)]
fn open_private_file(root: &File, name: &str, create: bool, lock_file: bool) -> Result<File> {
    let name = component(name)?;
    let mut flags = libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    if create {
        flags |= libc::O_CREAT;
    }
    let fd = unsafe { libc::openat(root.as_raw_fd(), name.as_ptr(), flags, 0o600) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    verify_private_file(&file)?;
    verify_named_inode(
        root,
        name.to_str()
            .map_err(|_| UpdateError::InvalidRoot("invalid child name"))?,
        &file,
    )?;
    if lock_file && file.metadata()?.len() != 0 { /* lock contents are deliberately irrelevant */ }
    Ok(file)
}

#[cfg(unix)]
fn create_private_file(root: &File, name: &str) -> Result<File> {
    let name = component(name)?;
    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    verify_private_file(&file)?;
    Ok(file)
}

#[cfg(unix)]
fn verify_root_file(file: &File) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let m = file.metadata()?;
    if !m.is_dir()
        || m.uid() != unsafe { libc::geteuid() }
        || m.permissions().mode() & 0o777 != 0o700
    {
        return Err(UpdateError::InvalidRoot(
            "directory must be current-user owned mode 0700",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn verify_private_file(file: &File) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let m = file.metadata()?;
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.permissions().mode() & 0o777 != 0o600
        || m.nlink() != 1
    {
        return Err(UpdateError::InvalidRoot(
            "child must be regular current-user mode-0600 link-count-1",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn file_identity(file: &File) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    Ok((m.dev(), m.ino()))
}

#[cfg(unix)]
fn verify_named_inode(root: &File, name: &str, retained: &File) -> Result<()> {
    let current = open_private_file_unverified(root, name)?;
    verify_private_file(retained)?;
    verify_private_file(&current)?;
    if file_identity(&current)? != file_identity(retained)? {
        return Err(UpdateError::InvalidRoot("child path identity changed"));
    }
    Ok(())
}

#[cfg(unix)]
fn open_private_file_unverified(root: &File, name: &str) -> Result<File> {
    let name = component(name)?;
    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        Err(std::io::Error::last_os_error().into())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

#[cfg(unix)]
fn rename_named(root: &File, from: &str, to: &str) -> Result<()> {
    let from = component(from)?;
    let to = component(to)?;
    if unsafe {
        libc::renameat(
            root.as_raw_fd(),
            from.as_ptr(),
            root.as_raw_fd(),
            to.as_ptr(),
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(unix)]
fn remove_named(root: &File, name: &str) -> Result<()> {
    let name = component(name)?;
    let rc = unsafe { libc::unlinkat(root.as_raw_fd(), name.as_ptr(), 0) };
    if rc != 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::NotFound {
            return Ok(());
        }
        return Err(error.into());
    }
    root.sync_all()?;
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn remove_named(_root: &File, _name: &str) -> Result<()> {
    Err(UpdateError::UnsupportedPlatform)
}

#[cfg(windows)]
fn child_path(root: &File, name: &str) -> Result<PathBuf> {
    if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
        return Err(UpdateError::InvalidRoot("invalid child name"));
    }
    Ok(crate::platform::secure_update_handle_path(root)?.join(name))
}

#[cfg(windows)]
fn open_update_root(path: &Path) -> Result<File> {
    open_update_root_with_creation(path, true)
}

#[cfg(windows)]
fn open_existing_update_root(path: &Path) -> Result<File> {
    open_update_root_with_creation(path, false)
}

#[cfg(windows)]
fn open_update_root_with_creation(path: &Path, create: bool) -> Result<File> {
    use std::os::windows::fs::MetadataExt as _;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    if !path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return Err(UpdateError::InvalidRoot(
            "path must be absolute and canonical",
        ));
    }
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        if current.parent().is_none() {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata)
                if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                    || !metadata.is_dir() =>
            {
                return Err(UpdateError::InvalidRoot("unsafe path component"));
            }
            Ok(_) => {}
            Err(error) if create && error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current)?;
                crate::platform::secure_update_protect_path(&current)?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    let root = crate::platform::secure_update_open(path, true, false, false)?;
    verify_root_file(&root)?;
    Ok(root)
}

#[cfg(windows)]
fn lock_coordinator_file(file: &File) -> Result<()> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };

    let mut overlapped: windows_sys::Win32::System::IO::OVERLAPPED = unsafe { std::mem::zeroed() };
    let result = unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            u32::MAX,
            u32::MAX,
            &mut overlapped,
        )
    };
    if result != 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if matches!(error.raw_os_error(), Some(32 | 33)) {
        Err(UpdateError::Busy)
    } else {
        Err(UpdateError::Io(error))
    }
}

#[cfg(windows)]
fn open_private_file(root: &File, name: &str, create: bool, lock_file: bool) -> Result<File> {
    let path = child_path(root, name)?;
    let file =
        crate::platform::secure_update_open(&path, false, create, lock_file).map_err(|error| {
            if lock_file && matches!(error.raw_os_error(), Some(32 | 33)) {
                UpdateError::Busy
            } else {
                UpdateError::Io(error)
            }
        })?;
    verify_private_file(&file)?;
    verify_named_inode(root, name, &file)?;
    Ok(file)
}

#[cfg(windows)]
fn create_private_file(root: &File, name: &str) -> Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH,
    };
    let path = child_path(root, name)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .attributes(FILE_ATTRIBUTE_NORMAL)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH)
        .open(&path)?;
    crate::platform::secure_update_protect_path(&path)?;
    verify_private_file(&file)?;
    Ok(file)
}

#[cfg(windows)]
fn verify_root_file(file: &File) -> Result<()> {
    crate::platform::secure_update_verify_handle(file, true)
        .map_err(|_| UpdateError::InvalidRoot("directory must be current-user owner-only"))
}

#[cfg(windows)]
fn verify_private_file(file: &File) -> Result<()> {
    crate::platform::secure_update_verify_handle(file, false)
        .map_err(|_| UpdateError::InvalidRoot("child must be current-user owner-only regular file"))
}

#[cfg(windows)]
fn file_identity(file: &File) -> Result<(u64, u64)> {
    crate::platform::secure_update_file_identity(file).map_err(UpdateError::Io)
}

#[cfg(windows)]
fn open_private_file_unverified(root: &File, name: &str) -> Result<File> {
    crate::platform::secure_update_open(&child_path(root, name)?, false, false, false)
        .map_err(UpdateError::Io)
}

#[cfg(windows)]
fn verify_named_inode(root: &File, name: &str, retained: &File) -> Result<()> {
    let current = open_private_file_unverified(root, name)?;
    verify_private_file(retained)?;
    verify_private_file(&current)?;
    if file_identity(&current)? != file_identity(retained)? {
        return Err(UpdateError::InvalidRoot("child path identity changed"));
    }
    Ok(())
}

#[cfg(windows)]
fn open_source_artifact(path: &Path) -> Result<File> {
    let file = crate::platform::secure_update_open(path, false, false, false)?;
    verify_source_file(&file)?;
    Ok(file)
}

#[cfg(windows)]
fn verify_source_file(file: &File) -> Result<()> {
    verify_private_file(file).map_err(|_| {
        UpdateError::InvalidStagedArtifact(
            "source is not a private current-user non-reparse regular file",
        )
    })
}

#[cfg(windows)]
fn create_artifact_temp(root: &File) -> Result<(File, String)> {
    for attempt in 0..128_u64 {
        let name = format!(".artifact-import.{}.{}.tmp", std::process::id(), attempt);
        match create_private_file(root, &name) {
            Ok(file) => return Ok((file, name)),
            Err(UpdateError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(UpdateError::InvalidStagedArtifact(
        "artifact temporary collision limit",
    ))
}

#[cfg(windows)]
fn set_executable(file: &File) -> Result<()> {
    verify_private_file(file)
}

#[cfg(windows)]
fn verify_executable(file: &File) -> Result<()> {
    verify_private_file(file)
        .map_err(|_| UpdateError::InvalidStagedArtifact("artifact metadata changed"))
}

#[cfg(windows)]
fn open_artifact_unverified(root: &File, name: &str) -> Result<File> {
    open_private_file_unverified(root, name)
}

#[cfg(windows)]
fn open_verified_artifact(root: &File, name: &str, size: u64, digest: &[u8]) -> Result<File> {
    let mut file = open_artifact_unverified(root, name)?;
    verify_executable(&file)?;
    if size > MAX_ARTIFACT_BYTES || file.metadata()?.len() != size {
        return Err(UpdateError::InvalidStagedArtifact("artifact size changed"));
    }
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    if hash.finalize().as_slice() != digest {
        return Err(UpdateError::InvalidStagedArtifact(
            "artifact digest changed",
        ));
    }
    file.seek(SeekFrom::Start(0))?;
    Ok(file)
}

#[cfg(windows)]
fn verify_named_executable(root: &File, name: &str, retained: &File) -> Result<()> {
    let current = open_artifact_unverified(root, name)?;
    verify_executable(retained)?;
    verify_executable(&current)?;
    if file_identity(retained)? != file_identity(&current)? {
        return Err(UpdateError::InvalidRoot("artifact path identity changed"));
    }
    Ok(())
}

#[cfg(windows)]
fn link_named_noreplace(root: &File, from: &str, to: &str) -> Result<()> {
    let from = child_path(root, from)?;
    let to = child_path(root, to)?;
    if to.exists() {
        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into());
    }
    fs::rename(from, to)?;
    Ok(())
}

#[cfg(windows)]
fn rename_named(root: &File, from: &str, to: &str) -> Result<()> {
    crate::platform::replace_file(&child_path(root, from)?, &child_path(root, to)?)?;
    Ok(())
}

#[cfg(windows)]
fn atomic_write(root: &File, name: &str, bytes: &[u8]) -> Result<()> {
    verify_root_file(root)?;
    for attempt in 0..128_u64 {
        let temporary = format!(".{name}.{}.{}.tmp", std::process::id(), attempt);
        match create_private_file(root, &temporary) {
            Ok(mut file) => {
                let result = (|| {
                    file.write_all(bytes)?;
                    file.sync_all()?;
                    verify_named_inode(root, &temporary, &file)?;
                    rename_named(root, &temporary, name)?;
                    let _ = root.sync_all();
                    verify_named_inode(root, name, &file)
                })();
                if result.is_err() {
                    let _ = remove_named(root, &temporary);
                }
                return result;
            }
            Err(UpdateError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(UpdateError::CorruptJournal("temporary collision limit"))
}

#[cfg(windows)]
fn remove_named(root: &File, name: &str) -> Result<()> {
    match fs::remove_file(child_path(root, name)?) {
        Ok(()) => {
            let _ = root.sync_all();
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(windows)]
fn directory_names(root: &File) -> Result<Vec<String>> {
    fs::read_dir(crate::platform::secure_update_handle_path(root)?)?
        .map(|entry| {
            entry?
                .file_name()
                .into_string()
                .map_err(|_| UpdateError::InvalidRoot("non-UTF16 coordinator child"))
        })
        .collect()
}

#[cfg(windows)]
fn garbage_collect_staged(
    root: &File,
    records: &[StagedArtifactRecord],
    active: Option<&InstalledReleaseRecord>,
    prior: Option<&InstalledReleaseRecord>,
) -> Result<()> {
    verify_root_file(root)?;
    for name in directory_names(root)? {
        if coordinator_stage_name(&name)
            && !records
                .iter()
                .any(|record| record.artifact_filename == name)
            && active.is_none_or(|record| record.artifact_filename != name)
            && prior.is_none_or(|record| record.artifact_filename != name)
        {
            let file = open_private_file_unverified(root, &name)?;
            verify_private_file(&file)?;
            verify_named_inode(root, &name, &file)?;
            remove_named(root, &name)?;
        }
    }
    let _ = root.sync_all();
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use std::fs::OpenOptions;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ROOT: AtomicU64 = AtomicU64::new(1);

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "axis-update-task10-{}-{}",
                std::process::id(),
                NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
            ));
            Self(path)
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn artifact(sequence: u64, object: &str) -> UpdateArtifactIdentity {
        UpdateArtifactIdentity {
            object_id: object.into(),
            manifest_sha256: Sha256::digest([8]).to_vec(),
            artifact_sha256: vec![2; 32],
            anti_rollback_sequence: sequence,
            channel: UpdateChannel::Stable as i32,
            version: format!("v{sequence}"),
            verified_key_ids: vec!["release".into()],
        }
    }

    fn begin(coordinator: &mut UpdateCoordinator, id: &str, sequence: u64) {
        coordinator
            .begin(
                id.into(),
                SignedUpdateManifest {
                    manifest_protobuf: vec![8],
                    signatures: vec![],
                },
                artifact(sequence, "new"),
                vec![vec![3; 16]],
                7,
            )
            .expect("begin");
    }

    fn key_policies() -> Vec<ConfiguredUpdateManifestKeyPolicy> {
        vec![
            ConfiguredUpdateManifestKeyPolicy {
                key_id: "old".into(),
                verifying_key: SigningKey::from_bytes(&[1; 32]).verifying_key().to_bytes(),
                channel: UpdateChannel::Stable,
                initial_state: ConfiguredUpdateManifestKeyState::Owned {
                    admitted_at_sequence: 1,
                },
                retire_at_sequence: Some(13),
            },
            ConfiguredUpdateManifestKeyPolicy {
                key_id: "new".into(),
                verifying_key: SigningKey::from_bytes(&[2; 32]).verifying_key().to_bytes(),
                channel: UpdateChannel::Stable,
                initial_state: ConfiguredUpdateManifestKeyState::Candidate {
                    admissible_at_sequence: 11,
                },
                retire_at_sequence: None,
            },
            ConfiguredUpdateManifestKeyPolicy {
                key_id: "preview".into(),
                verifying_key: SigningKey::from_bytes(&[3; 32]).verifying_key().to_bytes(),
                channel: UpdateChannel::Preview,
                initial_state: ConfiguredUpdateManifestKeyState::Candidate {
                    admissible_at_sequence: 11,
                },
                retire_at_sequence: None,
            },
        ]
    }

    fn append_owned_release(
        coordinator: &mut UpdateCoordinator,
        id: &str,
        sequence: u64,
        channel: UpdateChannel,
        keys: &[&str],
    ) {
        let mut release = artifact(sequence, "new");
        release.channel = channel as i32;
        release.verified_key_ids = keys.iter().map(|key| (*key).into()).collect();
        coordinator
            .begin(
                id.into(),
                SignedUpdateManifest {
                    manifest_protobuf: vec![8],
                    signatures: vec![],
                },
                release,
                vec![vec![3; 16]],
                7,
            )
            .unwrap();
        coordinator.verified(id).unwrap();
        let mut prior = artifact(sequence - 1, "prior");
        prior.channel = channel as i32;
        coordinator.ready(id, prior).unwrap();
        coordinator.commit(id).unwrap();
        coordinator.owned(id, true, true).unwrap();
        let record = recover_journal(&coordinator.root, &mut coordinator.journal)
            .unwrap()
            .0
            .pop()
            .unwrap();
        apply_owned_artifact(
            &coordinator.key_policies,
            &mut coordinator.effective_key_states,
            record.artifact.as_ref().unwrap(),
        )
        .unwrap();
        persist_release_key_state_from_position(
            &coordinator.root,
            record.journal_sequence,
            &Sha256::digest(record.encode_to_vec()),
            &coordinator.effective_key_states,
        )
        .unwrap();
    }

    #[test]
    fn owned_journal_durably_admits_then_retires_keys() {
        let root = TestRoot::new();
        {
            let mut coordinator =
                UpdateCoordinator::open_with_key_policies_for_test(&root.0, key_policies())
                    .unwrap();
            assert!(matches!(
                coordinator.effective_key_states["new"],
                UpdateManifestKeyState::Candidate { .. }
            ));
            append_owned_release(
                &mut coordinator,
                "admit",
                11,
                UpdateChannel::Stable,
                &["old", "new"],
            );
        }
        {
            let mut coordinator =
                UpdateCoordinator::open_with_key_policies_for_test(&root.0, key_policies())
                    .unwrap();
            assert!(matches!(
                coordinator.effective_key_states["new"],
                UpdateManifestKeyState::Owned {
                    admitted_at_sequence: 11,
                    ..
                }
            ));
            append_owned_release(
                &mut coordinator,
                "retire",
                13,
                UpdateChannel::Stable,
                &["old", "new"],
            );
        }
        let coordinator =
            UpdateCoordinator::open_with_key_policies_for_test(&root.0, key_policies()).unwrap();
        assert_eq!(
            coordinator.effective_key_states["old"],
            UpdateManifestKeyState::Retired {
                admitted_at_sequence: 1,
                retired_after_sequence: 13,
            }
        );
    }

    #[test]
    fn non_owned_records_and_other_channel_do_not_admit_candidate() {
        let root = TestRoot::new();
        {
            let mut coordinator =
                UpdateCoordinator::open_with_key_policies_for_test(&root.0, key_policies())
                    .unwrap();
            begin(&mut coordinator, "failed", 11);
            coordinator.fail("failed").unwrap();
        }
        let mut coordinator =
            UpdateCoordinator::open_with_key_policies_for_test(&root.0, key_policies()).unwrap();
        assert!(matches!(
            coordinator.effective_key_states["new"],
            UpdateManifestKeyState::Candidate { .. }
        ));
        let mut cross_channel = artifact(11, "preview");
        cross_channel.channel = UpdateChannel::Preview as i32;
        cross_channel.verified_key_ids = vec!["old".into(), "preview".into()];
        assert!(apply_owned_artifact(
            &coordinator.key_policies,
            &mut coordinator.effective_key_states,
            &cross_channel,
        )
        .is_err());
        assert!(matches!(
            coordinator.effective_key_states["preview"],
            UpdateManifestKeyState::Candidate { .. }
        ));
    }

    #[test]
    fn ready_commit_failed_and_rollback_records_never_change_key_state() {
        let candidate = {
            let mut value = artifact(11, "candidate");
            value.verified_key_ids = vec!["old".into(), "new".into()];
            value
        };
        for event in [
            UpdateJournalEvent::Ready,
            UpdateJournalEvent::Commit,
            UpdateJournalEvent::Failed,
            UpdateJournalEvent::RollbackBegin,
            UpdateJournalEvent::RollbackOwned,
        ] {
            let states = replay_release_key_state(
                &[UpdateJournalRecord {
                    format_version: FORMAT_VERSION,
                    transaction_id: "ignored".into(),
                    journal_sequence: 1,
                    event: event as i32,
                    resulting_phase: UpdatePhase::Failed as i32,
                    previous_record_sha256: ZERO_HASH.to_vec(),
                    signed_manifest_sha256: vec![1; 32],
                    artifact: Some(candidate.clone()),
                    prior_signed_artifact: None,
                    ownership_epoch: 1,
                }],
                &key_policies(),
            )
            .unwrap();
            assert!(matches!(
                states["new"],
                UpdateManifestKeyState::Candidate { .. }
            ));
        }
    }

    #[test]
    fn key_cache_deletion_repairs_but_ahead_tamper_fails_closed() {
        let root = TestRoot::new();
        drop(UpdateCoordinator::open_with_key_policies_for_test(&root.0, key_policies()).unwrap());
        fs::remove_file(root.0.join(RELEASE_KEY_STATE)).unwrap();
        drop(UpdateCoordinator::open_with_key_policies_for_test(&root.0, key_policies()).unwrap());
        let mut bytes = fs::read(root.0.join(RELEASE_KEY_STATE)).unwrap();
        let mut cache = ReleaseKeyStateCache::decode(bytes.as_slice()).unwrap();
        cache.journal_sequence = 1;
        bytes = cache.encode_to_vec();
        fs::write(root.0.join(RELEASE_KEY_STATE), bytes).unwrap();
        assert!(matches!(
            UpdateCoordinator::open_with_key_policies_for_test(&root.0, key_policies()),
            Err(UpdateError::CorruptJournal(_))
        ));
    }

    fn staging_values(
        bytes: &[u8],
        sender_object_id: &str,
    ) -> (SignedUpdateManifest, UpdateArtifactIdentity, Vec<u8>) {
        let manifest = SignedUpdateManifest {
            manifest_protobuf: vec![8],
            signatures: vec![],
        };
        let digest = Sha256::digest(bytes).to_vec();
        let identity = UpdateArtifactIdentity {
            object_id: sender_object_id.into(),
            manifest_sha256: Sha256::digest(&manifest.manifest_protobuf).to_vec(),
            artifact_sha256: digest.clone(),
            anti_rollback_sequence: 1,
            channel: UpdateChannel::Stable as i32,
            version: "v1".into(),
            verified_key_ids: vec!["release".into()],
        };
        (manifest, identity, digest)
    }

    fn source(root: &TestRoot, name: &str, bytes: &[u8]) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = root.0.with_extension(name);
        fs::write(&path, bytes).expect("write source");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("source mode");
        path
    }

    fn import(
        coordinator: &mut UpdateCoordinator,
        source: &Path,
        owner: &[u8],
        object_id: &str,
        sender_object_id: &str,
        bytes: &[u8],
    ) -> Result<DurableStagedArtifact> {
        let (manifest, identity, digest) = staging_values(bytes, sender_object_id);
        coordinator.import_verified_artifact(
            source,
            object_id.into(),
            owner,
            manifest,
            identity,
            bytes.len() as u64,
            &digest,
        )
    }

    #[test]
    fn transition_busy_and_exact_prior_matrix() {
        let root = TestRoot::new();
        let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
        begin(&mut coordinator, "tx", 4);
        assert!(matches!(
            coordinator.begin(
                "other".into(),
                SignedUpdateManifest::default(),
                artifact(5, "other"),
                vec![],
                8
            ),
            Err(UpdateError::Busy)
        ));
        assert!(matches!(
            coordinator.commit("tx"),
            Err(UpdateError::InvalidTransition)
        ));
        coordinator.verified("tx").expect("verified");
        let prior = artifact(3, "prior");
        coordinator.ready("tx", prior.clone()).expect("ready");
        assert_eq!(
            coordinator.prior_artifact("tx").expect("prior"),
            Some(prior.clone())
        );
        coordinator.commit("tx").expect("commit");
        assert!(matches!(
            coordinator.rollback_begin("tx", &artifact(2, "wrong")),
            Err(UpdateError::MismatchedPriorArtifact)
        ));
        coordinator
            .rollback_begin("tx", &prior)
            .expect("rollback begin");
        coordinator
            .rollback_owned("tx", &prior)
            .expect("rollback owned");
        coordinator.fail("tx").expect("failed");
        assert_eq!(
            coordinator.status().activated_sequences[0].highest_sequence,
            4
        );
    }

    #[test]
    fn anti_rollback_rejects_equal_and_lower_and_never_decreases() {
        let root = TestRoot::new();
        {
            let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
            begin(&mut coordinator, "tx", 9);
            coordinator.verified("tx").expect("verified");
            coordinator
                .ready("tx", artifact(8, "prior"))
                .expect("ready");
            coordinator.commit("tx").expect("commit");
            coordinator.fail("tx").expect("failed");
        }
        let coordinator = UpdateCoordinator::open(&root.0).expect("recover");
        assert!(matches!(
            coordinator.admit_sequence(UpdateChannel::Stable, 9),
            Err(UpdateError::RollbackRejected { .. })
        ));
        assert!(matches!(
            coordinator.admit_sequence(UpdateChannel::Stable, 8),
            Err(UpdateError::RollbackRejected { .. })
        ));
        assert_eq!(
            coordinator.status().activated_sequences[0].highest_sequence,
            9
        );
    }

    #[test]
    fn recovers_active_transaction_and_torn_tail() {
        let root = TestRoot::new();
        {
            let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
            begin(&mut coordinator, "tx", 2);
            coordinator.verified("tx").expect("verified");
        }
        let journal = root.0.join(JOURNAL);
        let clean_len = fs::metadata(&journal).expect("metadata").len();
        OpenOptions::new()
            .append(true)
            .open(&journal)
            .expect("journal")
            .write_all(&[0, 0])
            .expect("torn write");
        let coordinator = UpdateCoordinator::open(&root.0).expect("recover");
        assert_eq!(fs::metadata(journal).expect("metadata").len(), clean_len);
        let active = coordinator.status().active.expect("active");
        assert_eq!(active.transaction_id, "tx");
        assert_eq!(active.phase, UpdatePhase::Verify as i32);
        assert_eq!(active.participant_attachment_ids, vec![vec![3; 16]]);
        assert!(active.signed_manifest.is_some());
    }

    #[test]
    fn hash_chain_corruption_fails_closed() {
        let root = TestRoot::new();
        {
            let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
            begin(&mut coordinator, "tx", 2);
            coordinator.verified("tx").expect("verified");
        }
        let journal = root.0.join(JOURNAL);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(journal)
            .expect("journal");
        file.seek(SeekFrom::Start(5)).expect("seek");
        file.write_all(&[0xff]).expect("corrupt");
        file.sync_all().expect("sync");
        assert!(matches!(
            UpdateCoordinator::open(&root.0),
            Err(UpdateError::CorruptJournal(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn active_resolver_does_not_create_missing_state() {
        let root = TestRoot::new();
        assert!(resolve_active_executable(&root.0)
            .expect("resolve")
            .is_none());
        assert!(!root.0.exists());
    }

    #[cfg(unix)]
    #[test]
    fn update_root_is_absolute_private_and_not_a_symlink() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let root = TestRoot::new();
        fs::create_dir(&root.0).expect("create root");
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o755)).expect("set mode");
        assert!(matches!(
            UpdateCoordinator::open(&root.0),
            Err(UpdateError::InvalidRoot(_))
        ));
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).expect("set mode");
        let link = root.0.with_extension("link");
        symlink(&root.0, &link).expect("symlink");
        assert!(matches!(
            UpdateCoordinator::open(&link),
            Err(UpdateError::InvalidRoot(_))
        ));
        fs::remove_file(link).expect("remove symlink");
    }

    #[cfg(unix)]
    #[test]
    fn dual_open_is_excluded_for_coordinator_lifetime() {
        let root = TestRoot::new();
        let first = UpdateCoordinator::open(&root.0).expect("first");
        assert!(matches!(
            UpdateCoordinator::open(&root.0),
            Err(UpdateError::Busy)
        ));
        drop(first);
        UpdateCoordinator::open(&root.0).expect("reopen after drop");
    }

    #[test]
    fn owned_requires_all_durable_proofs() {
        let root = TestRoot::new();
        let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
        begin(&mut coordinator, "tx", 2);
        coordinator.verified("tx").expect("verified");
        coordinator
            .ready("tx", artifact(1, "prior"))
            .expect("ready");
        coordinator.commit("tx").expect("commit");
        assert!(matches!(
            coordinator.owned("tx", false, true),
            Err(UpdateError::InvalidTransition)
        ));
        assert!(matches!(
            coordinator.owned("tx", true, false),
            Err(UpdateError::InvalidTransition)
        ));
        coordinator.owned("tx", true, true).expect("owned");
    }

    #[test]
    fn commit_authority_repairs_missing_fence_and_rejects_ahead_fence() {
        let root = TestRoot::new();
        {
            let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
            begin(&mut coordinator, "tx", 4);
            coordinator.verified("tx").expect("verified");
            coordinator
                .ready("tx", artifact(3, "prior"))
                .expect("ready");
            coordinator.commit("tx").expect("commit");
            coordinator.fail("tx").expect("failed");
        }
        fs::remove_file(root.0.join("stable.highest")).expect("remove fence");
        drop(UpdateCoordinator::open(&root.0).expect("repair"));
        fs::write(root.0.join("stable.highest"), 5_u64.to_be_bytes()).expect("ahead fence");
        assert!(matches!(
            UpdateCoordinator::open(&root.0),
            Err(UpdateError::CorruptJournal(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn child_symlink_temp_collision_and_root_replacement_fail_closed() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = TestRoot::new();
        fs::create_dir(&root.0).expect("root");
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).expect("mode");
        let target = root.0.with_extension("target");
        fs::write(&target, b"unchanged").expect("target");
        symlink(&target, root.0.join(JOURNAL)).expect("journal symlink");
        assert!(UpdateCoordinator::open(&root.0).is_err());
        fs::remove_file(root.0.join(JOURNAL)).expect("remove link");

        let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
        let temp = root.0.join(format!(
            ".{ACTIVE_TRANSACTION}.{}.0.tmp",
            std::process::id()
        ));
        symlink(&target, temp).expect("temp symlink");
        begin(&mut coordinator, "tx", 2);
        assert_eq!(fs::read(&target).expect("target read"), b"unchanged");

        let moved = root.0.with_extension("moved");
        fs::rename(&root.0, &moved).expect("replace root");
        fs::create_dir(&root.0).expect("replacement");
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).expect("replacement mode");
        assert!(matches!(
            coordinator.verified("tx"),
            Err(UpdateError::InvalidRoot(_))
        ));
        drop(coordinator);
        fs::remove_dir_all(&root.0).expect("replacement cleanup");
        fs::rename(moved, &root.0).expect("restore cleanup root");
        fs::remove_file(target).expect("target cleanup");
    }

    #[test]
    fn orphan_snapshot_without_prepare_is_removed() {
        let root = TestRoot::new();
        {
            let coordinator = UpdateCoordinator::open(&root.0).expect("open");
            atomic_write(
                &coordinator.root,
                ACTIVE_TRANSACTION,
                &UpdateTransaction::default().encode_to_vec(),
            )
            .expect("orphan");
        }
        drop(UpdateCoordinator::open(&root.0).expect("recover orphan"));
        assert!(!root.0.join(ACTIVE_TRANSACTION).exists());
    }

    #[test]
    fn staged_artifact_survives_restart_and_source_deletion() {
        let root = TestRoot::new();
        let input = source(&root, "stream", b"executable bytes");
        let owner = [1; 16];
        let staged_path = {
            let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
            let staged = import(
                &mut coordinator,
                &input,
                &owner,
                "receiver-id",
                "../../sender-path",
                b"executable bytes",
            )
            .expect("import");
            assert_eq!(staged.identity.object_id, "receiver-id");
            assert!(!staged.path.to_string_lossy().contains("receiver-id"));
            staged.path
        };
        fs::remove_file(input).expect("delete stream source");
        let coordinator = UpdateCoordinator::open(&root.0).expect("restart");
        assert_eq!(coordinator.staged_count(), 1);
        let (mut file, path) = coordinator
            .reopen_staged_executable(&owner, "receiver-id")
            .expect("reopen");
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).expect("read staged");
        assert_eq!(bytes, b"executable bytes");
        assert_eq!(path, staged_path);
    }

    #[test]
    fn import_mismatch_and_source_link_attacks_leave_no_stage_files() {
        use std::os::unix::fs::symlink;
        let root = TestRoot::new();
        let input = source(&root, "bad-source", b"bytes");
        let owner = [2; 16];
        let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
        let (manifest, identity, digest) = staging_values(b"bytes", "sender");
        assert!(coordinator
            .import_verified_artifact(
                &input,
                "receiver".into(),
                &owner,
                manifest.clone(),
                identity.clone(),
                4,
                &digest,
            )
            .is_err());
        let wrong = vec![9; 32];
        assert!(coordinator
            .import_verified_artifact(
                &input,
                "receiver".into(),
                &owner,
                manifest.clone(),
                identity.clone(),
                5,
                &wrong,
            )
            .is_err());
        let link = input.with_extension("symlink");
        symlink(&input, &link).expect("symlink");
        assert!(coordinator
            .import_verified_artifact(
                &link,
                "receiver".into(),
                &owner,
                manifest.clone(),
                identity.clone(),
                5,
                &digest,
            )
            .is_err());
        let hard = input.with_extension("hardlink");
        fs::hard_link(&input, &hard).expect("hardlink");
        assert!(coordinator
            .import_verified_artifact(
                &input,
                "receiver".into(),
                &owner,
                manifest,
                identity,
                5,
                &digest,
            )
            .is_err());
        assert_eq!(coordinator.staged_count(), 0);
        assert!(!directory_names(&coordinator.root)
            .expect("names")
            .iter()
            .any(|name| coordinator_stage_name(name)));
        fs::remove_file(link).expect("remove symlink");
        fs::remove_file(hard).expect("remove hardlink");
    }

    #[test]
    fn exact_owner_bound_and_shared_digest_retention() {
        use std::os::unix::fs::PermissionsExt;
        let root = TestRoot::new();
        let input = source(&root, "shared", b"same");
        let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
        for index in 0..MAX_STAGED_ARTIFACTS {
            let mut owner = [1; 16];
            owner[0] = (index + 1) as u8;
            import(
                &mut coordinator,
                &input,
                &owner,
                &format!("object-{index}"),
                "sender",
                b"same",
            )
            .expect("bounded import");
        }
        assert_eq!(coordinator.staged_count(), MAX_STAGED_ARTIFACTS);
        assert!(import(
            &mut coordinator,
            &input,
            &[9; 16],
            "overflow",
            "sender",
            b"same"
        )
        .is_err());
        assert!(coordinator
            .staged_artifact(&[9; 16], "object-0")
            .expect("lookup")
            .is_none());
        let first = coordinator
            .staged_artifact(&[1; 16], "object-0")
            .expect("lookup")
            .expect("stage");
        assert_eq!(
            fs::metadata(&first.path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        coordinator
            .remove_staged_artifact(&[1; 16], "object-0")
            .expect("remove");
        assert!(first.path.exists(), "shared digest remains referenced");
    }

    #[test]
    fn staged_index_corruption_and_child_replacement_fail_closed() {
        use std::os::unix::fs::PermissionsExt;
        let root = TestRoot::new();
        let input = source(&root, "replace", b"trusted");
        let owner = [4; 16];
        let path = {
            let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
            import(
                &mut coordinator,
                &input,
                &owner,
                "object",
                "sender",
                b"trusted",
            )
            .expect("import")
            .path
        };
        let replacement = path.with_extension("replacement");
        fs::write(&replacement, b"changed").expect("replacement");
        fs::set_permissions(&replacement, fs::Permissions::from_mode(0o700))
            .expect("replacement mode");
        fs::rename(&replacement, &path).expect("replace child");
        assert!(UpdateCoordinator::open(&root.0).is_err());

        fs::remove_dir_all(&root.0).expect("clear root");
        let coordinator = UpdateCoordinator::open(&root.0).expect("fresh");
        drop(coordinator);
        let index = root.0.join(STAGED_INDEX);
        fs::write(&index, [0x08, 0x01, 0x80]).expect("torn index");
        fs::set_permissions(&index, fs::Permissions::from_mode(0o600)).expect("index mode");
        assert!(UpdateCoordinator::open(&root.0).is_err());
        fs::write(&index, [0x08, 0x01, 0x18, 0x00]).expect("noncanonical index");
        fs::set_permissions(&index, fs::Permissions::from_mode(0o600)).expect("index mode");
        assert!(UpdateCoordinator::open(&root.0).is_err());
    }

    #[test]
    fn staged_gc_is_exact_and_root_replacement_blocks_reopen() {
        use std::os::unix::fs::PermissionsExt;
        let root = TestRoot::new();
        {
            let coordinator = UpdateCoordinator::open(&root.0).expect("open");
            drop(coordinator);
        }
        let orphan = root.0.join(".artifact-import.123.4.tmp");
        fs::write(&orphan, b"orphan").expect("orphan");
        fs::set_permissions(&orphan, fs::Permissions::from_mode(0o600)).expect("orphan mode");
        let unrelated = root.0.join("artifact-not-coordinator.bin");
        fs::write(&unrelated, b"keep").expect("unrelated");
        fs::set_permissions(&unrelated, fs::Permissions::from_mode(0o600)).expect("mode");
        let input = source(&root, "root-replace", b"trusted");
        let mut coordinator = UpdateCoordinator::open(&root.0).expect("gc open");
        assert!(!orphan.exists());
        assert!(unrelated.exists());
        import(
            &mut coordinator,
            &input,
            &[7; 16],
            "object",
            "sender",
            b"trusted",
        )
        .expect("import");
        let moved = root.0.with_extension("staged-moved");
        fs::rename(&root.0, &moved).expect("move root");
        fs::create_dir(&root.0).expect("replacement");
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).expect("replacement mode");
        assert!(matches!(
            coordinator.reopen_staged_executable(&[7; 16], "object"),
            Err(UpdateError::InvalidRoot(_))
        ));
        drop(coordinator);
        fs::remove_dir_all(&root.0).expect("remove replacement");
        fs::rename(moved, &root.0).expect("restore root");
    }

    fn import_sequence(
        coordinator: &mut UpdateCoordinator,
        input: &Path,
        owner: &[u8],
        object: &str,
        bytes: &[u8],
        sequence: u64,
    ) {
        let (manifest, mut identity, digest) = staging_values(bytes, object);
        identity.anti_rollback_sequence = sequence;
        identity.version = format!("v{sequence}");
        coordinator
            .import_verified_artifact(
                input,
                object.into(),
                owner,
                manifest,
                identity,
                bytes.len() as u64,
                &digest,
            )
            .expect("import sequence");
    }

    #[test]
    fn signed_first_install_owns_and_survives_restart() {
        use crate::protocol::axis_link_v1::generated::{
            TargetArch, TargetOs, UpdateManifest, UpdateSignature,
        };
        use crate::protocol::axis_link_v1::update_manifest_verifier::UpdateManifestPolicy;

        let root = TestRoot::new();
        let owner = [6; 16];
        let bytes = b"signed first release";
        let input = source(&root, "signed-first", bytes);
        let signing_key = SigningKey::from_bytes(&[41; 32]);
        let policies = vec![ConfiguredUpdateManifestKeyPolicy {
            key_id: "release".into(),
            verifying_key: signing_key.verifying_key().to_bytes(),
            channel: UpdateChannel::Stable,
            initial_state: ConfiguredUpdateManifestKeyState::Owned {
                admitted_at_sequence: 1,
            },
            retire_at_sequence: None,
        }];
        let manifest = UpdateManifest {
            format_version: 1,
            key_id: "release".into(),
            channel: UpdateChannel::Stable as i32,
            version: "0.8.28".into(),
            build_id: "test-build".into(),
            protocol_major_min: 1,
            protocol_major_max: 1,
            protocol_minor_max: 0,
            target_triple: "x86_64-unknown-linux-gnu".into(),
            size: bytes.len() as u64,
            sha256: Sha256::digest(bytes).to_vec(),
            created_unix_seconds: 100,
            expires_unix_seconds: 200,
            anti_rollback_sequence: 1,
            target_os: TargetOs::Linux as i32,
            target_arch: TargetArch::X8664 as i32,
        };
        let manifest_protobuf = manifest.encode_to_vec();
        let mut signature_message = b"AXIS-UPDATE-MANIFEST-V1\0".to_vec();
        signature_message.extend_from_slice(&(manifest_protobuf.len() as u32).to_be_bytes());
        signature_message.extend_from_slice(&manifest_protobuf);
        let signed = SignedUpdateManifest {
            signatures: vec![UpdateSignature {
                key_id: "release".into(),
                signature: signing_key.sign(&signature_message).to_bytes().to_vec(),
            }],
            manifest_protobuf,
        };

        let mut coordinator =
            UpdateCoordinator::open_with_key_policies_for_test(&root.0, policies.clone()).unwrap();
        let identity = coordinator
            .manifest_verifier()
            .unwrap()
            .verify_metadata(
                &signed,
                "signed-first",
                bytes.len() as u64,
                Sha256::digest(bytes).as_slice(),
                &UpdateManifestPolicy {
                    now_unix_seconds: 150,
                    expected_channel: UpdateChannel::Stable,
                    target_triple: "x86_64-unknown-linux-gnu",
                    target_os: TargetOs::Linux,
                    target_arch: TargetArch::X8664,
                    protocol_major: 1,
                    protocol_minor: 0,
                    highest_activated_sequence: 0,
                },
            )
            .unwrap();
        coordinator
            .import_verified_artifact(
                &input,
                "signed-first".into(),
                &owner,
                signed,
                identity,
                bytes.len() as u64,
                &Sha256::digest(bytes),
            )
            .unwrap();
        let transaction = "0123456789abcdef0123456789abcdef";
        coordinator
            .prepare_initial_activation(transaction.into(), &owner, "signed-first", 7)
            .unwrap();
        coordinator
            .commit_initial_activation_pointer(transaction)
            .unwrap();
        coordinator
            .finish_activation_owned(transaction, true, true)
            .unwrap();
        drop(coordinator);

        let coordinator =
            UpdateCoordinator::open_with_key_policies_for_test(&root.0, policies).unwrap();
        assert_eq!(
            coordinator
                .active_artifact()
                .unwrap()
                .unwrap()
                .identity
                .object_id,
            "signed-first"
        );
        assert_eq!(
            coordinator.status().activated_sequences[0].highest_sequence,
            1
        );
    }

    #[test]
    fn initial_commit_crash_recovers_pointer_and_payload() {
        let root = TestRoot::new();
        let owner = [7; 16];
        let input = source(&root, "initial-rollback", b"initial release");
        let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
        import_sequence(
            &mut coordinator,
            &input,
            &owner,
            "initial",
            b"initial release",
            1,
        );
        let transaction = "0123456789abcdef0123456789abcdef";
        coordinator
            .prepare_initial_activation(transaction.into(), &owner, "initial", 7)
            .expect("prepare");
        coordinator
            .commit_initial_activation_pointer(transaction)
            .expect("commit pointer");
        let payload = coordinator.active_artifact().unwrap().unwrap().path;
        drop(coordinator);

        let mut recovered = UpdateCoordinator::open(&root.0).expect("reopen");
        assert_eq!(
            recovered.recovery_action().unwrap(),
            UpdateRecoveryAction::CommitPointerNew
        );
        assert!(recovered.recover_failed_startup().unwrap());
        assert!(recovered.active_artifact().unwrap().is_none());
        assert!(!payload.exists());
        assert!(recovered.status().active.is_none());
    }

    #[test]
    fn signed_active_is_required_and_exact_two_releases_survive_restart() {
        let root = TestRoot::new();
        let owner = [8; 16];
        let first = source(&root, "installed-first", b"first release");
        let second = source(&root, "installed-second", b"second release");
        let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
        import_sequence(
            &mut coordinator,
            &second,
            &owner,
            "second",
            b"second release",
            2,
        );
        assert!(matches!(
            coordinator.prepare_activation("tx".into(), &owner, "second", vec![vec![3; 16]], 7),
            Err(UpdateError::InvalidTransition)
        ));
        import_sequence(
            &mut coordinator,
            &first,
            &owner,
            "first",
            b"first release",
            1,
        );
        coordinator
            .install_initial_active(&owner, "first")
            .expect("install initial");
        assert_eq!(
            resolve_active_executable(&root.0)
                .expect("resolve while coordinator lock is held")
                .expect("active")
                .artifact
                .object_id,
            "first"
        );
        coordinator
            .prepare_activation("tx".into(), &owner, "second", vec![vec![3; 16]], 7)
            .expect("prepare");
        assert_eq!(
            coordinator.recovery_action().expect("action"),
            UpdateRecoveryAction::ResumeVerify
        );
        coordinator.mark_activation_ready("tx").expect("ready");
        assert_eq!(
            coordinator.recovery_action().expect("action"),
            UpdateRecoveryAction::ResumeReady
        );
        coordinator.commit("tx").expect("commit journal");
        assert_eq!(
            coordinator.recovery_action().expect("action"),
            UpdateRecoveryAction::CommitPointerOld
        );
        let current = coordinator.installed_active.clone().expect("current");
        persist_installed_release(&coordinator.root, PRIOR_RELEASE, &current)
            .expect("crash after prior write");
        drop(coordinator);
        let mut coordinator = UpdateCoordinator::open(&root.0).expect("split restart");
        assert_eq!(
            coordinator.recovery_action().expect("split action"),
            UpdateRecoveryAction::CommitPointerOld
        );
        coordinator
            .commit_activation_pointer("tx")
            .expect("pointer");
        assert_eq!(
            coordinator.recovery_action().expect("action"),
            UpdateRecoveryAction::CommitPointerNew
        );
        coordinator
            .finish_activation_owned("tx", true, true)
            .expect("finish");
        drop(coordinator);

        let coordinator = UpdateCoordinator::open(&root.0).expect("restart");
        assert_eq!(
            coordinator
                .active_artifact()
                .expect("active")
                .expect("some")
                .identity
                .object_id,
            "second"
        );
        assert_eq!(
            coordinator
                .prior_installed_artifact()
                .expect("prior")
                .expect("some")
                .identity
                .object_id,
            "first"
        );
        assert_eq!(coordinator.staged_count(), 0);
        assert_eq!(
            directory_names(&coordinator.root)
                .expect("names")
                .iter()
                .filter(|name| coordinator_stage_name(name))
                .count(),
            2
        );
    }

    #[test]
    fn pointer_rollback_restores_exact_prior_without_lowering_fence() {
        let root = TestRoot::new();
        let owner = [9; 16];
        let first = source(&root, "rollback-first", b"one");
        let second = source(&root, "rollback-second", b"two");
        let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
        import_sequence(&mut coordinator, &first, &owner, "one", b"one", 1);
        coordinator
            .install_initial_active(&owner, "one")
            .expect("initial");
        import_sequence(&mut coordinator, &second, &owner, "two", b"two", 2);
        coordinator
            .prepare_activation("tx".into(), &owner, "two", vec![vec![3; 16]], 7)
            .expect("prepare");
        coordinator.mark_activation_ready("tx").expect("ready");
        coordinator.commit("tx").expect("commit");
        coordinator
            .commit_activation_pointer("tx")
            .expect("pointer");
        coordinator.begin_pointer_rollback("tx").expect("rollback");
        assert_eq!(
            coordinator
                .active_artifact()
                .expect("active")
                .expect("some")
                .identity
                .object_id,
            "one"
        );
        assert_eq!(
            coordinator
                .prior_installed_artifact()
                .expect("prior")
                .expect("some")
                .identity
                .object_id,
            "two"
        );
        coordinator
            .finish_pointer_rollback("tx")
            .expect("finish rollback");
        assert_eq!(
            coordinator.status().activated_sequences[0].highest_sequence,
            2
        );
        drop(coordinator);
        let coordinator = UpdateCoordinator::open(&root.0).expect("restart");
        assert_eq!(
            coordinator
                .active_artifact()
                .expect("active")
                .expect("some")
                .identity
                .object_id,
            "one"
        );
        assert_eq!(
            coordinator.status().activated_sequences[0].highest_sequence,
            2
        );
    }

    #[test]
    fn successful_path_projects_owned_then_releases_admission() {
        let root = TestRoot::new();
        let mut coordinator = UpdateCoordinator::open(&root.0).expect("open");
        begin(&mut coordinator, "tx", 1);
        coordinator.verified("tx").expect("verified");
        coordinator
            .ready("tx", artifact(0, "prior"))
            .expect("ready");
        coordinator.commit("tx").expect("commit");
        coordinator.owned("tx", true, true).expect("owned");
        assert!(coordinator.status().active.is_none());
        begin(&mut coordinator, "next", 2);
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn dual_open_is_excluded_for_coordinator_lifetime() {
        let root = std::env::temp_dir().join(format!(
            "axis-update-lock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let first = UpdateCoordinator::open(&root).expect("first");
        assert!(matches!(
            UpdateCoordinator::open(&root),
            Err(UpdateError::Busy)
        ));
        drop(first);
        UpdateCoordinator::open(&root).expect("reopen after drop");
        let _ = std::fs::remove_dir_all(root);
    }
}
