//! Attachment-owned Axis Link stream state machine.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use prost::Message;
use sha2::{Digest, Sha256};

use super::contract::StreamPurpose;
use super::generated::{
    self, envelope, stream_open, Capability, ErrorCode, HalfCloseDirection, StreamDirection,
    StreamState,
};

pub const DEFAULT_STREAM_CREDIT: u64 = 256 * 1024;
pub const MAX_STREAMS_PER_ATTACHMENT: usize = 64;
pub const MAX_STREAM_TOMBSTONES: usize = 128;
pub const MAX_STREAM_AUDIT: usize = 256;
pub const MAX_STREAM_DATA: usize = 64 * 1024;
pub const STREAM_IDLE_TIMEOUT_MS: u64 = 30_000;
pub const ARTIFACT_ABSOLUTE_TIMEOUT_MS: u64 = 600_000;
pub const MAX_CLIPBOARD_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_GRAPHICS_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 4_096;
const MAX_MANIFEST_BYTES: usize = 16_384;
const MAX_UPDATE_SIGNATURES: usize = 2;
const UPDATE_SIGNATURE_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StreamPeer {
    Local,
    Remote,
}
impl StreamPeer {
    const fn opposite(self) -> Self {
        match self {
            Self::Local => Self::Remote,
            Self::Remote => Self::Local,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DigestPolicy {
    None,
    Required,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StagingPolicy {
    None,
    Ephemeral,
    Durable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PurposePolicy {
    pub purpose: StreamPurpose,
    pub capability: Capability,
    pub direction: StreamDirection,
    pub resumable: bool,
    pub max_length: Option<u64>,
    pub digest: DigestPolicy,
    pub staging: StagingPolicy,
}

pub const PURPOSE_POLICIES: &[PurposePolicy] = &[
    PurposePolicy {
        purpose: StreamPurpose::PortConnect,
        capability: Capability::PortMapLoopback,
        direction: StreamDirection::Bidirectional,
        resumable: false,
        max_length: None,
        digest: DigestPolicy::None,
        staging: StagingPolicy::None,
    },
    PurposePolicy {
        purpose: StreamPurpose::ClipboardBlob,
        capability: Capability::ClipboardWriteMedia,
        direction: StreamDirection::ClientToServer,
        resumable: false,
        max_length: Some(MAX_CLIPBOARD_BYTES),
        digest: DigestPolicy::Required,
        staging: StagingPolicy::Ephemeral,
    },
    PurposePolicy {
        purpose: StreamPurpose::ClipboardBlob,
        capability: Capability::ClipboardReadMedia,
        direction: StreamDirection::ServerToClient,
        resumable: false,
        max_length: Some(MAX_CLIPBOARD_BYTES),
        digest: DigestPolicy::Required,
        staging: StagingPolicy::None,
    },
    PurposePolicy {
        purpose: StreamPurpose::FileObject,
        capability: Capability::ArtifactReceive,
        direction: StreamDirection::ServerToClient,
        resumable: false,
        max_length: Some(MAX_FILE_BYTES),
        digest: DigestPolicy::Required,
        staging: StagingPolicy::None,
    },
    PurposePolicy {
        purpose: StreamPurpose::Artifact,
        capability: Capability::UpdateStage,
        direction: StreamDirection::ClientToServer,
        resumable: false,
        max_length: Some(MAX_ARTIFACT_BYTES),
        digest: DigestPolicy::Required,
        staging: StagingPolicy::Durable,
    },
    PurposePolicy {
        purpose: StreamPurpose::GraphicsBlob,
        capability: Capability::ArtifactReceive,
        direction: StreamDirection::ServerToClient,
        resumable: false,
        max_length: Some(MAX_GRAPHICS_BYTES),
        digest: DigestPolicy::Required,
        staging: StagingPolicy::None,
    },
    PurposePolicy {
        purpose: StreamPurpose::TerminalInput,
        capability: Capability::TerminalInput,
        direction: StreamDirection::ClientToServer,
        resumable: false,
        max_length: None,
        digest: DigestPolicy::None,
        staging: StagingPolicy::None,
    },
    PurposePolicy {
        purpose: StreamPurpose::TerminalOutput,
        capability: Capability::TerminalRead,
        direction: StreamDirection::ServerToClient,
        resumable: false,
        max_length: None,
        digest: DigestPolicy::None,
        staging: StagingPolicy::None,
    },
    PurposePolicy {
        purpose: StreamPurpose::EventFeed,
        capability: Capability::StateSubscribe,
        direction: StreamDirection::ServerToClient,
        resumable: false,
        max_length: None,
        digest: DigestPolicy::None,
        staging: StagingPolicy::None,
    },
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PurposeSpec {
    pub policy: &'static PurposePolicy,
    pub declared_length: Option<u64>,
    pub expected_sha256: Option<[u8; 32]>,
    /// Application correlation only. It is never used as a filesystem path.
    pub sender_object_id: Option<String>,
}

impl PurposeSpec {
    pub fn from_open(open: &generated::StreamOpen) -> Result<Self, ErrorCode> {
        let direction =
            StreamDirection::try_from(open.direction).map_err(|_| ErrorCode::InvalidArgument)?;
        if direction == StreamDirection::Unspecified {
            return Err(ErrorCode::InvalidArgument);
        }
        let (purpose, declared_length, digest, sender_object_id) = match open.purpose.as_ref() {
            Some(stream_open::Purpose::PortConnect(value)) => {
                if value.listener_id.len() != 32 || value.catalog_revision == 0 {
                    return Err(ErrorCode::InvalidArgument);
                }
                (StreamPurpose::PortConnect, None, None, None)
            }
            Some(stream_open::Purpose::ClipboardBlob(value)) => {
                if value.declared_size == 0 || !clipboard_media_type(&value.media_type) {
                    return Err(ErrorCode::InvalidArgument);
                }
                (
                    StreamPurpose::ClipboardBlob,
                    Some(value.declared_size),
                    digest32(&value.sha256)?,
                    opaque_object_id(&value.object_id)?,
                )
            }
            Some(stream_open::Purpose::FileObject(value)) => {
                if value.declared_size == 0 || !safe_media_type(&value.media_type) {
                    return Err(ErrorCode::InvalidArgument);
                }
                (
                    StreamPurpose::FileObject,
                    Some(value.declared_size),
                    digest32(&value.sha256)?,
                    opaque_object_id(&value.object_id)?,
                )
            }
            Some(stream_open::Purpose::Artifact(value)) => {
                let signed = value
                    .signed_manifest
                    .as_ref()
                    .ok_or(ErrorCode::InvalidArgument)?;
                validate_signed_manifest(signed)?;
                let manifest =
                    generated::UpdateManifest::decode(signed.manifest_protobuf.as_slice())
                        .map_err(|_| ErrorCode::InvalidArgument)?;
                if manifest.encode_to_vec() != signed.manifest_protobuf {
                    return Err(ErrorCode::InvalidArgument);
                }
                validate_update_manifest(&manifest)?;
                if !signed
                    .signatures
                    .iter()
                    .any(|signature| signature.key_id == manifest.key_id)
                {
                    return Err(ErrorCode::InvalidArgument);
                }
                (
                    StreamPurpose::Artifact,
                    Some(manifest.size),
                    digest32(&manifest.sha256)?,
                    object_id(&value.object_id)?,
                )
            }
            Some(stream_open::Purpose::GraphicsBlob(value)) => (
                StreamPurpose::GraphicsBlob,
                Some(value.declared_size),
                digest32(&value.sha256)?,
                object_id(&value.object_id)?,
            ),
            Some(stream_open::Purpose::TerminalInput(value)) => {
                required_metadata(&value.pane_id)?;
                if value.ownership_generation == 0 {
                    return Err(ErrorCode::InvalidArgument);
                }
                (StreamPurpose::TerminalInput, None, None, None)
            }
            Some(stream_open::Purpose::TerminalOutput(value)) => {
                required_metadata(&value.pane_id)?;
                if value.model_revision == 0 {
                    return Err(ErrorCode::InvalidArgument);
                }
                (StreamPurpose::TerminalOutput, None, None, None)
            }
            Some(stream_open::Purpose::EventFeed(value)) => {
                let mut unique = BTreeSet::new();
                if value.domains.is_empty()
                    || value.domains.len() > 64
                    || value.domains.iter().any(|domain| {
                        !unique.insert(*domain)
                            || !matches!(
                                generated::Domain::try_from(*domain),
                                Ok(domain) if domain != generated::Domain::Unspecified
                            )
                    })
                {
                    return Err(ErrorCode::InvalidArgument);
                }
                (StreamPurpose::EventFeed, None, None, None)
            }
            None => return Err(ErrorCode::InvalidArgument),
        };
        let policy = PURPOSE_POLICIES
            .iter()
            .find(|policy| policy.purpose == purpose && policy.direction == direction)
            .ok_or(ErrorCode::PermissionDenied)?;
        if declared_length
            .is_some_and(|length| policy.max_length.is_some_and(|maximum| length > maximum))
            || matches!(policy.digest, DigestPolicy::Required) && digest.is_none()
        {
            return Err(ErrorCode::ResourceExhausted);
        }
        Ok(Self {
            policy,
            declared_length,
            expected_sha256: digest,
            sender_object_id,
        })
    }

    pub const fn is_blob(&self) -> bool {
        self.declared_length.is_some()
    }
}

fn digest32(bytes: &[u8]) -> Result<Option<[u8; 32]>, ErrorCode> {
    bytes
        .try_into()
        .map(Some)
        .map_err(|_| ErrorCode::InvalidArgument)
}

fn bounded_metadata(value: &str) -> Result<(), ErrorCode> {
    (value.len() <= MAX_METADATA_BYTES)
        .then_some(())
        .ok_or(ErrorCode::InvalidArgument)
}

fn required_metadata(value: &str) -> Result<(), ErrorCode> {
    (!value.is_empty())
        .then_some(())
        .ok_or(ErrorCode::InvalidArgument)
        .and_then(|_| bounded_metadata(value))
}

fn object_id(value: &str) -> Result<Option<String>, ErrorCode> {
    required_metadata(value)?;
    Ok(Some(value.to_owned()))
}

fn opaque_object_id(value: &str) -> Result<Option<String>, ErrorCode> {
    (value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
    .then(|| Some(value.to_owned()))
    .ok_or(ErrorCode::InvalidArgument)
}

fn clipboard_media_type(value: &str) -> bool {
    matches!(
        value,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp"
    )
}

fn safe_media_type(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_METADATA_BYTES
        && value.is_ascii()
        && !value
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
        && value.split_once('/').is_some_and(|(kind, subtype)| {
            !kind.is_empty()
                && !subtype.is_empty()
                && kind.bytes().chain(subtype.bytes()).all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'!' | b'#'..=b'.' | b'^'..=b'~')
                })
        })
}

fn validate_signed_manifest(value: &generated::SignedUpdateManifest) -> Result<(), ErrorCode> {
    let mut key_ids = BTreeSet::new();
    if value.manifest_protobuf.is_empty()
        || value.manifest_protobuf.len() > MAX_MANIFEST_BYTES
        || !(1..=MAX_UPDATE_SIGNATURES).contains(&value.signatures.len())
        || value.signatures.iter().any(|signature| {
            signature.key_id.is_empty()
                || signature.key_id.len() > MAX_METADATA_BYTES
                || !key_ids.insert(signature.key_id.as_str())
                || signature.signature.len() != UPDATE_SIGNATURE_BYTES
        })
    {
        return Err(ErrorCode::InvalidArgument);
    }
    Ok(())
}

fn validate_update_manifest(value: &generated::UpdateManifest) -> Result<(), ErrorCode> {
    for field in [
        value.key_id.as_str(),
        value.version.as_str(),
        value.build_id.as_str(),
        value.target_triple.as_str(),
    ] {
        required_metadata(field)?;
    }
    let channel = generated::UpdateChannel::try_from(value.channel)
        .map_err(|_| ErrorCode::InvalidArgument)?;
    let target_os =
        generated::TargetOs::try_from(value.target_os).map_err(|_| ErrorCode::InvalidArgument)?;
    let target_arch = generated::TargetArch::try_from(value.target_arch)
        .map_err(|_| ErrorCode::InvalidArgument)?;
    if value.format_version != 1
        || channel == generated::UpdateChannel::Unspecified
        || target_os == generated::TargetOs::Unspecified
        || target_arch == generated::TargetArch::Unspecified
        || value.protocol_major_min == 0
        || value.protocol_major_max < value.protocol_major_min
        || value.size == 0
        || value.size > MAX_ARTIFACT_BYTES
        || value.sha256.iter().all(|byte| *byte == 0)
        || value.created_unix_seconds == 0
        || value.expires_unix_seconds <= value.created_unix_seconds
        || value.anti_rollback_sequence == 0
    {
        return Err(ErrorCode::InvalidArgument);
    }
    digest32(&value.sha256).map(|_| ())
}

#[derive(Clone, Debug)]
pub enum StreamMessage {
    Open(generated::StreamOpen),
    Accept(generated::StreamAccept),
    Data(generated::StreamData),
    Credit(generated::StreamCredit),
    HalfClose(generated::StreamHalfClose),
    Finish(generated::StreamFinish),
    Complete(generated::StreamComplete),
    Abort(generated::StreamAbort),
}
impl StreamMessage {
    pub fn stream_id(&self) -> u64 {
        match self {
            Self::Open(value) => value.stream_id,
            Self::Accept(value) => value.stream_id,
            Self::Data(value) => value.stream_id,
            Self::Credit(value) => value.stream_id,
            Self::HalfClose(value) => value.stream_id,
            Self::Finish(value) => value.stream_id,
            Self::Complete(value) => value.stream_id,
            Self::Abort(value) => value.stream_id,
        }
    }
    pub fn into_body(self) -> envelope::Body {
        match self {
            Self::Open(value) => envelope::Body::StreamOpen(value),
            Self::Accept(value) => envelope::Body::StreamAccept(value),
            Self::Data(value) => envelope::Body::StreamData(value),
            Self::Credit(value) => envelope::Body::StreamCredit(value),
            Self::HalfClose(value) => envelope::Body::StreamHalfClose(value),
            Self::Finish(value) => envelope::Body::StreamFinish(value),
            Self::Complete(value) => envelope::Body::StreamComplete(value),
            Self::Abort(value) => envelope::Body::StreamAbort(value),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StreamAudit {
    Opened(u64),
    Accepted(u64),
    Terminal(u64, StreamState),
    LateIgnored(u64),
    TombstoneEvicted(u64),
    Unknown(u64),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreamRelease {
    pub stream_id: u64,
    pub stage_id: Option<String>,
    pub reserved_staged_bytes: u64,
    pub finalized: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StreamEffect {
    None,
    Opened {
        stream_id: u64,
        purpose: StreamPurpose,
        staging: StagingPolicy,
        declared_length: Option<u64>,
    },
    Data {
        stream_id: u64,
        peer: StreamPeer,
        data: Vec<u8>,
        stage_id: Option<String>,
    },
    Finalize {
        stream_id: u64,
        stage_id: Option<String>,
        durable: bool,
    },
    Released(StreamRelease),
    LateIgnored,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StreamFailure {
    Abort {
        message: generated::StreamAbort,
        release: Option<StreamRelease>,
    },
    Fatal,
}

#[derive(Clone, Debug)]
struct Flow {
    granted: u64,
    sent: u64,
    received: u64,
    hash: Sha256,
}
impl Default for Flow {
    fn default() -> Self {
        Self {
            granted: 0,
            sent: 0,
            received: 0,
            hash: Sha256::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct StreamRecord {
    pub id: u64,
    pub state: StreamState,
    pub purpose: PurposeSpec,
    pub opener: StreamPeer,
    pub created_ms: u64,
    pub last_progress_ms: u64,
    pub stage_id: Option<String>,
    pub reserved_staged_bytes: u64,
    local_half_closed: bool,
    remote_half_closed: bool,
    local_to_remote: Flow,
    remote_to_local: Flow,
}
impl StreamRecord {
    pub fn counters(&self, sender: StreamPeer) -> (u64, u64, u64) {
        let flow = self.flow(sender);
        (flow.granted, flow.sent, flow.received)
    }
    fn flow(&self, sender: StreamPeer) -> &Flow {
        match sender {
            StreamPeer::Local => &self.local_to_remote,
            StreamPeer::Remote => &self.remote_to_local,
        }
    }
    fn flow_mut(&mut self, sender: StreamPeer) -> &mut Flow {
        match sender {
            StreamPeer::Local => &mut self.local_to_remote,
            StreamPeer::Remote => &mut self.remote_to_local,
        }
    }
    fn peer_closed(&self, peer: StreamPeer) -> bool {
        match peer {
            StreamPeer::Local => self.local_half_closed,
            StreamPeer::Remote => self.remote_half_closed,
        }
    }
    fn close_peer(&mut self, peer: StreamPeer) {
        match peer {
            StreamPeer::Local => self.local_half_closed = true,
            StreamPeer::Remote => self.remote_half_closed = true,
        }
    }
    fn data_allowed(&self, sender: StreamPeer) -> bool {
        match self.purpose.policy.direction {
            StreamDirection::Bidirectional => true,
            StreamDirection::ClientToServer => sender == StreamPeer::Remote,
            StreamDirection::ServerToClient => sender == StreamPeer::Local,
            StreamDirection::Unspecified => false,
        }
    }
    fn blob_sender(&self) -> Option<StreamPeer> {
        match self.purpose.policy.direction {
            StreamDirection::ClientToServer => Some(StreamPeer::Remote),
            StreamDirection::ServerToClient => Some(StreamPeer::Local),
            _ => None,
        }
    }
    fn half_close_owner(&self, direction: HalfCloseDirection) -> Option<StreamPeer> {
        let sender = self.blob_sender().unwrap_or(self.opener);
        match direction {
            HalfCloseDirection::SenderToReceiver => Some(sender),
            HalfCloseDirection::ReceiverToSender => Some(sender.opposite()),
            HalfCloseDirection::Unspecified => None,
        }
    }
}

#[derive(Clone, Debug)]
struct Tombstone {
    id: u64,
    state: StreamState,
    late_messages: u32,
}

#[derive(Clone, Debug, Default)]
pub struct StreamRegistry {
    active: BTreeMap<u64, StreamRecord>,
    tombstones: VecDeque<Tombstone>,
    audit: VecDeque<StreamAudit>,
}

impl StreamRegistry {
    pub fn active_count(&self) -> usize {
        self.active.len()
    }
    pub fn active_ids(&self) -> Vec<u64> {
        self.active.keys().copied().collect()
    }
    pub fn contains_id(&self, stream_id: u64) -> bool {
        self.active.contains_key(&stream_id)
            || self.tombstones.iter().any(|item| item.id == stream_id)
    }
    pub fn record(&self, stream_id: u64) -> Option<&StreamRecord> {
        self.active.get(&stream_id)
    }
    pub fn audits(&self) -> Vec<StreamAudit> {
        self.audit.iter().cloned().collect()
    }
    pub fn tombstone_count(&self) -> usize {
        self.tombstones.len()
    }
    pub fn tombstone_state(&self, stream_id: u64) -> Option<StreamState> {
        self.tombstones
            .iter()
            .find(|item| item.id == stream_id)
            .map(|item| item.state)
    }
    pub fn set_stage(&mut self, stream_id: u64, stage_id: String) -> bool {
        self.active.get_mut(&stream_id).is_some_and(|record| {
            if record.stage_id.is_some() {
                return false;
            }
            record.stage_id = Some(stage_id);
            true
        })
    }

    pub fn add_staged_bytes(&mut self, stream_id: u64, bytes: u64) -> bool {
        self.active.get_mut(&stream_id).is_some_and(|record| {
            let Some(total) = record.reserved_staged_bytes.checked_add(bytes) else {
                return false;
            };
            record.reserved_staged_bytes = total;
            true
        })
    }

    pub fn process(
        &mut self,
        peer: StreamPeer,
        message: StreamMessage,
        now_ms: u64,
    ) -> Result<StreamEffect, StreamFailure> {
        let id = message.stream_id();
        if id == 0 {
            return Err(StreamFailure::Fatal);
        }
        if let StreamMessage::Open(open) = message {
            return self.open(peer, open, now_ms);
        }
        if let Some(tombstone) = self.tombstones.iter_mut().find(|item| item.id == id) {
            tombstone.late_messages = tombstone.late_messages.saturating_add(1);
            self.push_audit(StreamAudit::LateIgnored(id));
            return Ok(StreamEffect::LateIgnored);
        }
        if !self.active.contains_key(&id) {
            self.push_audit(StreamAudit::Unknown(id));
            self.push_tombstone(id, StreamState::Aborted);
            return Err(StreamFailure::Abort {
                message: abort(id, ErrorCode::NotFound),
                release: None,
            });
        }
        match message {
            StreamMessage::Open(_) => unreachable!(),
            StreamMessage::Accept(value) => self.accept(peer, value, now_ms),
            StreamMessage::Data(value) => self.data(peer, value, now_ms),
            StreamMessage::Credit(value) => self.credit(peer, value, now_ms),
            StreamMessage::HalfClose(value) => self.half_close(peer, value, now_ms),
            StreamMessage::Finish(value) => self.finish(peer, value, now_ms),
            StreamMessage::Complete(value) => self.complete(peer, value.stream_id),
            StreamMessage::Abort(value) => self.abort_known(value.stream_id),
        }
    }

    fn open(
        &mut self,
        peer: StreamPeer,
        open: generated::StreamOpen,
        now_ms: u64,
    ) -> Result<StreamEffect, StreamFailure> {
        if self.active.contains_key(&open.stream_id) {
            let release = self.terminalize(open.stream_id, StreamState::Aborted, false);
            return Err(StreamFailure::Abort {
                message: abort(open.stream_id, ErrorCode::AlreadyExists),
                release: Some(release),
            });
        }
        if self.tombstones.iter().any(|item| item.id == open.stream_id) {
            return Err(StreamFailure::Abort {
                message: abort(open.stream_id, ErrorCode::AlreadyExists),
                release: None,
            });
        }
        if self.active.len() >= MAX_STREAMS_PER_ATTACHMENT {
            return Err(StreamFailure::Abort {
                message: abort(open.stream_id, ErrorCode::ResourceExhausted),
                release: None,
            });
        }
        let purpose = PurposeSpec::from_open(&open).map_err(|code| StreamFailure::Abort {
            message: abort(open.stream_id, code),
            release: None,
        })?;
        validate_initial_credit(
            purpose.policy.direction,
            peer.opposite(),
            open.initial_credit_bytes,
        )
        .map_err(|code| StreamFailure::Abort {
            message: abort(open.stream_id, code),
            release: None,
        })?;
        let mut record = StreamRecord {
            id: open.stream_id,
            state: StreamState::Opening,
            purpose,
            opener: peer,
            created_ms: now_ms,
            last_progress_ms: now_ms,
            stage_id: None,
            reserved_staged_bytes: 0,
            local_half_closed: false,
            remote_half_closed: false,
            local_to_remote: Flow::default(),
            remote_to_local: Flow::default(),
        };
        if open.initial_credit_bytes != 0 {
            record.flow_mut(peer.opposite()).granted = open.initial_credit_bytes;
        }
        let effect = StreamEffect::Opened {
            stream_id: open.stream_id,
            purpose: record.purpose.policy.purpose,
            staging: record.purpose.policy.staging,
            declared_length: record.purpose.declared_length,
        };
        self.active.insert(open.stream_id, record);
        self.push_audit(StreamAudit::Opened(open.stream_id));
        Ok(effect)
    }

    fn accept(
        &mut self,
        peer: StreamPeer,
        value: generated::StreamAccept,
        now_ms: u64,
    ) -> Result<StreamEffect, StreamFailure> {
        let invalid = self
            .active
            .get(&value.stream_id)
            .is_none_or(|record| record.state != StreamState::Opening || peer == record.opener);
        if invalid {
            return self.abort_error(value.stream_id, ErrorCode::Conflict);
        }
        let record = self.active.get_mut(&value.stream_id).expect("checked");
        if let Err(code) = validate_initial_credit(
            record.purpose.policy.direction,
            peer.opposite(),
            value.initial_credit_bytes,
        ) {
            return self.abort_error(value.stream_id, code);
        }
        if value.initial_credit_bytes != 0 {
            record.flow_mut(peer.opposite()).granted = value.initial_credit_bytes;
        }
        record.state = StreamState::Open;
        record.last_progress_ms = now_ms;
        self.push_audit(StreamAudit::Accepted(value.stream_id));
        Ok(StreamEffect::None)
    }

    fn data(
        &mut self,
        peer: StreamPeer,
        value: generated::StreamData,
        now_ms: u64,
    ) -> Result<StreamEffect, StreamFailure> {
        let record = self.active.get_mut(&value.stream_id).expect("known");
        let legal_state = matches!(
            record.state,
            StreamState::Open | StreamState::LocalHalfClosed | StreamState::RemoteHalfClosed
        );
        if !legal_state || !record.data_allowed(peer) || record.peer_closed(peer) {
            return self.abort_error(value.stream_id, ErrorCode::FailedPrecondition);
        }
        if value.data.len() > MAX_STREAM_DATA {
            return self.abort_error(value.stream_id, ErrorCode::IntegrityFailed);
        }
        let declared_length = record.purpose.declared_length;
        let flow = record.flow_mut(peer);
        if value.offset != flow.sent || value.offset != flow.received {
            return self.abort_error(value.stream_id, ErrorCode::IntegrityFailed);
        }
        let Some(next_sent) = flow.sent.checked_add(value.data.len() as u64) else {
            return Err(StreamFailure::Fatal);
        };
        let Some(next_received) = flow.received.checked_add(value.data.len() as u64) else {
            return Err(StreamFailure::Fatal);
        };
        if next_sent > flow.granted
            || declared_length.is_some_and(|declared| next_received > declared)
        {
            return self.abort_error(value.stream_id, ErrorCode::IntegrityFailed);
        }
        flow.hash.update(&value.data);
        flow.sent = next_sent;
        flow.received = next_received;
        record.last_progress_ms = now_ms;
        Ok(StreamEffect::Data {
            stream_id: value.stream_id,
            peer,
            data: value.data,
            stage_id: record.stage_id.clone(),
        })
    }

    fn credit(
        &mut self,
        peer: StreamPeer,
        value: generated::StreamCredit,
        now_ms: u64,
    ) -> Result<StreamEffect, StreamFailure> {
        let record = self.active.get_mut(&value.stream_id).expect("known");
        if !matches!(
            record.state,
            StreamState::Open
                | StreamState::LocalHalfClosed
                | StreamState::RemoteHalfClosed
                | StreamState::Finishing
        ) || value.additional_bytes == 0
        {
            return self.abort_error(value.stream_id, ErrorCode::FailedPrecondition);
        }
        let sender = peer.opposite();
        if !record.data_allowed(sender) {
            return self.abort_error(value.stream_id, ErrorCode::FailedPrecondition);
        }
        let flow = record.flow_mut(sender);
        let Some(granted) = flow.granted.checked_add(value.additional_bytes) else {
            return Err(StreamFailure::Fatal);
        };
        flow.granted = granted;
        record.last_progress_ms = now_ms;
        Ok(StreamEffect::None)
    }

    fn half_close(
        &mut self,
        peer: StreamPeer,
        value: generated::StreamHalfClose,
        now_ms: u64,
    ) -> Result<StreamEffect, StreamFailure> {
        let direction = match HalfCloseDirection::try_from(value.direction) {
            Ok(direction) if direction != HalfCloseDirection::Unspecified => direction,
            _ => return self.abort_error(value.stream_id, ErrorCode::FailedPrecondition),
        };
        let record = self.active.get_mut(&value.stream_id).expect("known");
        if record.half_close_owner(direction) != Some(peer) {
            return self.abort_error(value.stream_id, ErrorCode::FailedPrecondition);
        }
        if record.peer_closed(peer) {
            return Ok(StreamEffect::None);
        }
        if !matches!(
            record.state,
            StreamState::Open | StreamState::LocalHalfClosed | StreamState::RemoteHalfClosed
        ) {
            return self.abort_error(value.stream_id, ErrorCode::FailedPrecondition);
        }
        record.close_peer(peer);
        record.last_progress_ms = now_ms;
        if record.local_half_closed && record.remote_half_closed {
            record.state = StreamState::Finishing;
            if record.purpose.policy.purpose == StreamPurpose::PortConnect {
                let release = self.terminalize(value.stream_id, StreamState::Complete, true);
                return Ok(StreamEffect::Released(release));
            }
        } else {
            record.state = match peer {
                StreamPeer::Local => StreamState::LocalHalfClosed,
                StreamPeer::Remote => StreamState::RemoteHalfClosed,
            };
        }
        Ok(StreamEffect::None)
    }

    fn finish(
        &mut self,
        peer: StreamPeer,
        value: generated::StreamFinish,
        now_ms: u64,
    ) -> Result<StreamEffect, StreamFailure> {
        let record = self.active.get_mut(&value.stream_id).expect("known");
        if !record.purpose.is_blob()
            || record.blob_sender() != Some(peer)
            || !matches!(
                record.state,
                StreamState::Open
                    | StreamState::LocalHalfClosed
                    | StreamState::RemoteHalfClosed
                    | StreamState::Finishing
            )
        {
            return self.abort_error(value.stream_id, ErrorCode::FailedPrecondition);
        }
        let flow = record.flow(peer);
        let Some(final_length) = value.final_length else {
            return self.abort_error(value.stream_id, ErrorCode::IntegrityFailed);
        };
        let Some(supplied_digest) = value.sha256.as_deref() else {
            return self.abort_error(value.stream_id, ErrorCode::IntegrityFailed);
        };
        let Some(expected_length) = record.purpose.declared_length else {
            return self.abort_error(value.stream_id, ErrorCode::IntegrityFailed);
        };
        let Some(expected_digest) = record.purpose.expected_sha256 else {
            return self.abort_error(value.stream_id, ErrorCode::IntegrityFailed);
        };
        let computed: [u8; 32] = flow.hash.clone().finalize().into();
        if final_length != flow.received
            || final_length != expected_length
            || supplied_digest != expected_digest
            || computed != expected_digest
        {
            return self.abort_error(value.stream_id, ErrorCode::IntegrityFailed);
        }
        record.close_peer(peer);
        record.state = StreamState::Finishing;
        record.last_progress_ms = now_ms;
        Ok(StreamEffect::Finalize {
            stream_id: value.stream_id,
            stage_id: record.stage_id.clone(),
            durable: record.purpose.policy.staging == StagingPolicy::Durable,
        })
    }

    fn complete(
        &mut self,
        peer: StreamPeer,
        stream_id: u64,
    ) -> Result<StreamEffect, StreamFailure> {
        let valid = self.active.get(&stream_id).is_some_and(|record| {
            record.state == StreamState::Finishing
                && record.purpose.is_blob()
                && record.blob_sender() == Some(peer.opposite())
        });
        if !valid {
            return self.abort_error(stream_id, ErrorCode::FailedPrecondition);
        }
        let release = self.terminalize(stream_id, StreamState::Complete, true);
        Ok(StreamEffect::Released(release))
    }

    pub fn complete_local_finalization(
        &mut self,
        stream_id: u64,
    ) -> Result<StreamRelease, StreamFailure> {
        let valid = self.active.get(&stream_id).is_some_and(|record| {
            record.state == StreamState::Finishing
                && record.purpose.is_blob()
                && record.blob_sender() == Some(StreamPeer::Remote)
        });
        if !valid {
            let Err(error) =
                self.abort_error::<StreamRelease>(stream_id, ErrorCode::FailedPrecondition)
            else {
                unreachable!("abort_error always returns Err")
            };
            return Err(error);
        }
        Ok(self.terminalize(stream_id, StreamState::Complete, true))
    }

    pub fn complete_streaming(&mut self, stream_id: u64) -> Result<StreamRelease, StreamFailure> {
        let valid = self.active.get(&stream_id).is_some_and(|record| {
            record.state == StreamState::Finishing && !record.purpose.is_blob()
        });
        if !valid {
            let Err(error) =
                self.abort_error::<StreamRelease>(stream_id, ErrorCode::FailedPrecondition)
            else {
                unreachable!("abort_error always returns Err")
            };
            return Err(error);
        }
        Ok(self.terminalize(stream_id, StreamState::Complete, true))
    }

    fn abort_known(&mut self, stream_id: u64) -> Result<StreamEffect, StreamFailure> {
        let release = self.terminalize(stream_id, StreamState::Aborted, false);
        Ok(StreamEffect::Released(release))
    }

    pub fn abort_local(
        &mut self,
        stream_id: u64,
        code: ErrorCode,
    ) -> Option<(generated::StreamAbort, StreamRelease)> {
        self.active.contains_key(&stream_id).then(|| {
            let release = self.terminalize(stream_id, StreamState::Aborted, false);
            (abort(stream_id, code), release)
        })
    }

    pub fn abort_matching_capability(
        &mut self,
        capability: Capability,
    ) -> Vec<(generated::StreamAbort, StreamRelease)> {
        let ids = self
            .active
            .iter()
            .filter_map(|(id, record)| {
                (record.purpose.policy.capability == capability).then_some(*id)
            })
            .collect::<Vec<_>>();
        ids.into_iter()
            .filter_map(|id| self.abort_local(id, ErrorCode::PermissionDenied))
            .collect()
    }

    pub fn abort_all(&mut self, code: ErrorCode) -> Vec<(generated::StreamAbort, StreamRelease)> {
        let ids = self.active_ids();
        ids.into_iter()
            .filter_map(|id| self.abort_local(id, code))
            .collect()
    }

    pub fn poll_timeouts(&mut self, now_ms: u64) -> Vec<(generated::StreamAbort, StreamRelease)> {
        let ids = self
            .active
            .iter()
            .filter_map(|(id, record)| {
                let idle = now_ms.saturating_sub(record.last_progress_ms) >= STREAM_IDLE_TIMEOUT_MS;
                let absolute = record.purpose.policy.purpose == StreamPurpose::Artifact
                    && now_ms.saturating_sub(record.created_ms) >= ARTIFACT_ABSOLUTE_TIMEOUT_MS;
                (idle || absolute).then_some(*id)
            })
            .collect::<Vec<_>>();
        ids.into_iter()
            .filter_map(|id| self.abort_local(id, ErrorCode::DeadlineExceeded))
            .collect()
    }

    fn abort_error<T>(&mut self, stream_id: u64, code: ErrorCode) -> Result<T, StreamFailure> {
        let release = self
            .active
            .contains_key(&stream_id)
            .then(|| self.terminalize(stream_id, StreamState::Aborted, false));
        Err(StreamFailure::Abort {
            message: abort(stream_id, code),
            release,
        })
    }

    fn terminalize(
        &mut self,
        stream_id: u64,
        state: StreamState,
        finalized: bool,
    ) -> StreamRelease {
        let record = self.active.remove(&stream_id).expect("known active stream");
        self.push_tombstone(stream_id, state);
        self.push_audit(StreamAudit::Terminal(stream_id, state));
        StreamRelease {
            stream_id,
            stage_id: record.stage_id,
            reserved_staged_bytes: record.reserved_staged_bytes,
            finalized,
        }
    }

    fn push_tombstone(&mut self, id: u64, state: StreamState) {
        if self.tombstones.len() == MAX_STREAM_TOMBSTONES {
            if let Some(evicted) = self.tombstones.pop_front() {
                self.push_audit(StreamAudit::TombstoneEvicted(evicted.id));
            }
        }
        self.tombstones.push_back(Tombstone {
            id,
            state,
            late_messages: 0,
        });
    }

    fn push_audit(&mut self, event: StreamAudit) {
        if self.audit.len() == MAX_STREAM_AUDIT {
            self.audit.pop_front();
        }
        self.audit.push_back(event);
    }
}

fn validate_initial_credit(
    direction: StreamDirection,
    sender: StreamPeer,
    credit: u64,
) -> Result<(), ErrorCode> {
    let legal = match direction {
        StreamDirection::Bidirectional => true,
        StreamDirection::ClientToServer => sender == StreamPeer::Remote,
        StreamDirection::ServerToClient => sender == StreamPeer::Local,
        StreamDirection::Unspecified => false,
    };
    if (legal && credit == DEFAULT_STREAM_CREDIT) || (!legal && credit == 0) {
        Ok(())
    } else {
        Err(ErrorCode::InvalidArgument)
    }
}

pub fn abort(stream_id: u64, code: ErrorCode) -> generated::StreamAbort {
    generated::StreamAbort {
        stream_id,
        error: Some(generated::Error {
            code: code as i32,
            detail: String::new(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob_open(id: u64, bytes: &[u8]) -> generated::StreamOpen {
        generated::StreamOpen {
            stream_id: id,
            direction: StreamDirection::ClientToServer as i32,
            initial_credit_bytes: 0,
            purpose: Some(stream_open::Purpose::ClipboardBlob(
                generated::ClipboardBlobPurpose {
                    object_id: "a".repeat(64),
                    media_type: "image/png".into(),
                    declared_size: bytes.len() as u64,
                    sha256: Sha256::digest(bytes).to_vec(),
                },
            )),
        }
    }

    fn file_open(id: u64, bytes: &[u8]) -> generated::StreamOpen {
        generated::StreamOpen {
            stream_id: id,
            direction: StreamDirection::ServerToClient as i32,
            initial_credit_bytes: 0,
            purpose: Some(stream_open::Purpose::FileObject(
                generated::FileObjectPurpose {
                    object_id: "b".repeat(64),
                    media_type: "application/octet-stream".into(),
                    declared_size: bytes.len() as u64,
                    sha256: Sha256::digest(bytes).to_vec(),
                },
            )),
        }
    }

    fn port_open(id: u64) -> generated::StreamOpen {
        generated::StreamOpen {
            stream_id: id,
            direction: StreamDirection::Bidirectional as i32,
            initial_credit_bytes: DEFAULT_STREAM_CREDIT,
            purpose: Some(stream_open::Purpose::PortConnect(
                generated::PortConnectPurpose {
                    listener_id: vec![7; 32],
                    catalog_revision: 1,
                },
            )),
        }
    }

    fn terminal_output_open(id: u64) -> generated::StreamOpen {
        generated::StreamOpen {
            stream_id: id,
            direction: StreamDirection::ServerToClient as i32,
            initial_credit_bytes: 0,
            purpose: Some(stream_open::Purpose::TerminalOutput(
                generated::TerminalOutputPurpose {
                    pane_id: "pane".into(),
                    model_revision: 1,
                },
            )),
        }
    }

    fn update_manifest(bytes: &[u8]) -> generated::UpdateManifest {
        generated::UpdateManifest {
            format_version: 1,
            key_id: "key".into(),
            channel: generated::UpdateChannel::Stable as i32,
            version: "1.0.0".into(),
            build_id: "build".into(),
            protocol_major_min: 1,
            protocol_major_max: 1,
            protocol_minor_max: 0,
            target_triple: "x86_64-unknown-linux-gnu".into(),
            size: bytes.len() as u64,
            sha256: Sha256::digest(bytes).to_vec(),
            created_unix_seconds: 1,
            expires_unix_seconds: 2,
            anti_rollback_sequence: 1,
            target_os: generated::TargetOs::Linux as i32,
            target_arch: generated::TargetArch::X8664 as i32,
        }
    }

    fn signed_manifest(manifest: &generated::UpdateManifest) -> generated::SignedUpdateManifest {
        generated::SignedUpdateManifest {
            manifest_protobuf: manifest.encode_to_vec(),
            signatures: vec![generated::UpdateSignature {
                key_id: manifest.key_id.clone(),
                signature: vec![1; UPDATE_SIGNATURE_BYTES],
            }],
        }
    }

    fn artifact_open(
        id: u64,
        signed_manifest: generated::SignedUpdateManifest,
    ) -> generated::StreamOpen {
        generated::StreamOpen {
            stream_id: id,
            direction: StreamDirection::ClientToServer as i32,
            initial_credit_bytes: 0,
            purpose: Some(stream_open::Purpose::Artifact(generated::ArtifactPurpose {
                object_id: "artifact".into(),
                signed_manifest: Some(signed_manifest),
            })),
        }
    }

    fn accept(id: u64) -> StreamMessage {
        StreamMessage::Accept(generated::StreamAccept {
            stream_id: id,
            initial_credit_bytes: DEFAULT_STREAM_CREDIT,
        })
    }

    fn data(id: u64, offset: u64, bytes: &[u8]) -> StreamMessage {
        StreamMessage::Data(generated::StreamData {
            stream_id: id,
            offset,
            data: bytes.to_vec(),
        })
    }

    fn finish(id: u64, bytes: &[u8]) -> StreamMessage {
        StreamMessage::Finish(generated::StreamFinish {
            stream_id: id,
            final_length: Some(bytes.len() as u64),
            sha256: Some(Sha256::digest(bytes).to_vec()),
        })
    }

    fn error_code(error: &StreamFailure) -> Option<ErrorCode> {
        match error {
            StreamFailure::Abort { message, .. } => message
                .error
                .as_ref()
                .and_then(|error| ErrorCode::try_from(error.code).ok()),
            StreamFailure::Fatal => None,
        }
    }

    #[test]
    fn blob_transition_credit_hash_length_and_tombstone_are_exact() {
        let bytes = b"fragmented payload";
        let mut streams = StreamRegistry::default();
        let opened = streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(blob_open(1, bytes)),
                0,
            )
            .unwrap();
        assert!(matches!(opened, StreamEffect::Opened { .. }));
        streams.process(StreamPeer::Local, accept(1), 1).unwrap();
        assert_eq!(streams.record(1).unwrap().state, StreamState::Open);
        for (offset, chunk) in [(0, &bytes[..4]), (4, &bytes[4..11]), (11, &bytes[11..])] {
            streams
                .process(StreamPeer::Remote, data(1, offset, chunk), offset + 2)
                .unwrap();
        }
        assert_eq!(
            streams.record(1).unwrap().counters(StreamPeer::Remote),
            (
                DEFAULT_STREAM_CREDIT,
                bytes.len() as u64,
                bytes.len() as u64
            )
        );
        assert!(matches!(
            streams
                .process(StreamPeer::Remote, finish(1, bytes), 20)
                .unwrap(),
            StreamEffect::Finalize { .. }
        ));
        let release = streams.complete_local_finalization(1).unwrap();
        assert!(release.finalized);
        assert_eq!(streams.active_count(), 0);
        assert_eq!(streams.tombstone_count(), 1);
        assert_eq!(
            streams.process(StreamPeer::Remote, data(1, 0, b"late"), 21),
            Ok(StreamEffect::LateIgnored)
        );
    }

    #[test]
    fn every_invalid_message_class_has_the_ratified_outcome() {
        let bytes = b"abc";
        let mut streams = StreamRegistry::default();
        let unknown = streams
            .process(StreamPeer::Remote, data(9, 0, bytes), 0)
            .unwrap_err();
        assert_eq!(error_code(&unknown), Some(ErrorCode::NotFound));

        streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(blob_open(1, bytes)),
                0,
            )
            .unwrap();
        let duplicate = streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(blob_open(1, bytes)),
                0,
            )
            .unwrap_err();
        assert_eq!(error_code(&duplicate), Some(ErrorCode::AlreadyExists));
        assert!(matches!(
            duplicate,
            StreamFailure::Abort {
                release: Some(_),
                ..
            }
        ));
        assert_eq!(streams.active_count(), 0);
        assert_eq!(streams.tombstone_state(1), Some(StreamState::Aborted));

        let mut streams = StreamRegistry::default();
        streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(blob_open(1, bytes)),
                0,
            )
            .unwrap();
        let wrong_acceptor = streams
            .process(StreamPeer::Remote, accept(1), 0)
            .unwrap_err();
        assert_eq!(error_code(&wrong_acceptor), Some(ErrorCode::Conflict));

        for case in 0..4 {
            let id = 20 + case;
            let mut streams = StreamRegistry::default();
            streams
                .process(
                    StreamPeer::Remote,
                    StreamMessage::Open(blob_open(id, bytes)),
                    0,
                )
                .unwrap();
            streams.process(StreamPeer::Local, accept(id), 0).unwrap();
            let result = match case {
                0 => streams.process(StreamPeer::Remote, data(id, 1, bytes), 1),
                1 => streams.process(
                    StreamPeer::Remote,
                    data(id, 0, &vec![0; MAX_STREAM_DATA + 1]),
                    1,
                ),
                2 => {
                    streams.active.get_mut(&id).unwrap().remote_to_local.granted = 2;
                    streams.process(StreamPeer::Remote, data(id, 0, bytes), 1)
                }
                _ => streams.process(StreamPeer::Local, data(id, 0, bytes), 1),
            };
            assert_eq!(
                error_code(&result.unwrap_err()),
                Some(if case == 3 {
                    ErrorCode::FailedPrecondition
                } else {
                    ErrorCode::IntegrityFailed
                })
            );
        }
    }

    #[test]
    fn accept_credit_half_close_finish_complete_and_abort_matrix() {
        let mut streams = StreamRegistry::default();
        streams
            .process(StreamPeer::Remote, StreamMessage::Open(port_open(1)), 0)
            .unwrap();
        streams.process(StreamPeer::Local, accept(1), 0).unwrap();
        let local_close = StreamMessage::HalfClose(generated::StreamHalfClose {
            stream_id: 1,
            direction: HalfCloseDirection::ReceiverToSender as i32,
        });
        streams
            .process(StreamPeer::Local, local_close.clone(), 1)
            .unwrap();
        streams.process(StreamPeer::Local, local_close, 2).unwrap();
        assert_eq!(
            streams.record(1).unwrap().state,
            StreamState::LocalHalfClosed
        );
        let remote_close = StreamMessage::HalfClose(generated::StreamHalfClose {
            stream_id: 1,
            direction: HalfCloseDirection::SenderToReceiver as i32,
        });
        assert!(matches!(
            streams
                .process(StreamPeer::Remote, remote_close, 3)
                .unwrap(),
            StreamEffect::Released(_)
        ));

        let bytes = b"blob";
        streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(blob_open(2, bytes)),
                0,
            )
            .unwrap();
        streams.process(StreamPeer::Local, accept(2), 0).unwrap();
        streams
            .process(StreamPeer::Remote, data(2, 0, bytes), 1)
            .unwrap();
        let bad_finish = StreamMessage::Finish(generated::StreamFinish {
            stream_id: 2,
            final_length: Some(3),
            sha256: Some(Sha256::digest(bytes).to_vec()),
        });
        assert_eq!(
            error_code(
                &streams
                    .process(StreamPeer::Remote, bad_finish, 2)
                    .unwrap_err()
            ),
            Some(ErrorCode::IntegrityFailed)
        );
    }

    #[test]
    fn max_streams_tombstones_audit_and_counter_overflow_stay_bounded() {
        let mut streams = StreamRegistry::default();
        for id in 1..=MAX_STREAMS_PER_ATTACHMENT as u64 {
            streams
                .process(
                    StreamPeer::Remote,
                    StreamMessage::Open(blob_open(id, b"x")),
                    0,
                )
                .unwrap();
        }
        let overflow = streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(blob_open(65, b"x")),
                0,
            )
            .unwrap_err();
        assert_eq!(error_code(&overflow), Some(ErrorCode::ResourceExhausted));
        streams.process(StreamPeer::Local, accept(1), 0).unwrap();
        streams.active.get_mut(&1).unwrap().remote_to_local.granted = u64::MAX;
        streams.active.get_mut(&1).unwrap().remote_to_local.sent = u64::MAX;
        streams.active.get_mut(&1).unwrap().remote_to_local.received = u64::MAX;
        assert_eq!(
            streams.process(StreamPeer::Remote, data(1, u64::MAX, b"x"), 1),
            Err(StreamFailure::Fatal)
        );
        for id in 1..=300 {
            let _ = streams.process(StreamPeer::Remote, data(10_000 + id, 0, b"x"), id);
        }
        assert_eq!(streams.tombstone_count(), MAX_STREAM_TOMBSTONES);
        assert_eq!(streams.audits().len(), MAX_STREAM_AUDIT);
    }

    #[test]
    fn fake_time_idle_and_artifact_absolute_deadlines_are_independent() {
        let bytes = b"x";
        let mut streams = StreamRegistry::default();
        streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(blob_open(1, bytes)),
                0,
            )
            .unwrap();
        streams.process(StreamPeer::Local, accept(1), 0).unwrap();
        assert!(streams.poll_timeouts(STREAM_IDLE_TIMEOUT_MS - 1).is_empty());
        assert_eq!(streams.poll_timeouts(STREAM_IDLE_TIMEOUT_MS).len(), 1);

        let manifest = update_manifest(bytes);
        let artifact = artifact_open(2, signed_manifest(&manifest));
        streams
            .process(StreamPeer::Remote, StreamMessage::Open(artifact), 0)
            .unwrap();
        streams.process(StreamPeer::Local, accept(2), 0).unwrap();
        for now in (1..=20).map(|step| step * 29_000) {
            streams
                .process(
                    StreamPeer::Local,
                    StreamMessage::Credit(generated::StreamCredit {
                        stream_id: 2,
                        additional_bytes: 1,
                    }),
                    now,
                )
                .unwrap();
        }
        assert!(streams
            .poll_timeouts(ARTIFACT_ABSOLUTE_TIMEOUT_MS - 1)
            .is_empty());
        assert_eq!(streams.poll_timeouts(ARTIFACT_ABSOLUTE_TIMEOUT_MS).len(), 1);
    }

    #[test]
    fn deterministic_random_chunk_partitions_preserve_exact_offsets_and_hashes() {
        let payload = (0..4096)
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        for seed in 1..=128u64 {
            let mut streams = StreamRegistry::default();
            streams
                .process(
                    StreamPeer::Remote,
                    StreamMessage::Open(blob_open(seed, &payload)),
                    0,
                )
                .unwrap();
            streams.process(StreamPeer::Local, accept(seed), 0).unwrap();
            let mut random = seed;
            let mut offset = 0usize;
            while offset < payload.len() {
                random = random
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                let length = ((random >> 32) as usize % 97 + 1).min(payload.len() - offset);
                streams
                    .process(
                        StreamPeer::Remote,
                        data(seed, offset as u64, &payload[offset..offset + length]),
                        offset as u64,
                    )
                    .unwrap();
                offset += length;
            }
            streams
                .process(StreamPeer::Remote, finish(seed, &payload), 1)
                .unwrap();
            streams.complete_local_finalization(seed).unwrap();
        }
    }

    #[test]
    fn malformed_state_sequence_table_aborts_only_the_target_stream() {
        let bytes = b"x";
        let invalid_opening_messages = [
            data(1, 0, bytes),
            StreamMessage::Credit(generated::StreamCredit {
                stream_id: 1,
                additional_bytes: 1,
            }),
            StreamMessage::HalfClose(generated::StreamHalfClose {
                stream_id: 1,
                direction: HalfCloseDirection::SenderToReceiver as i32,
            }),
            finish(1, bytes),
            StreamMessage::Complete(generated::StreamComplete { stream_id: 1 }),
        ];
        for message in invalid_opening_messages {
            let mut streams = StreamRegistry::default();
            streams
                .process(
                    StreamPeer::Remote,
                    StreamMessage::Open(blob_open(1, bytes)),
                    0,
                )
                .unwrap();
            let error = streams.process(StreamPeer::Remote, message, 1).unwrap_err();
            assert!(matches!(
                error_code(&error),
                Some(ErrorCode::FailedPrecondition | ErrorCode::IntegrityFailed)
            ));
            assert_eq!(streams.active_count(), 0);
            assert_eq!(streams.tombstone_state(1), Some(StreamState::Aborted));
        }
    }

    #[test]
    fn listener_metadata_and_manifest_boundaries_are_enforced_recursively() {
        assert!(PurposeSpec::from_open(&port_open(1)).is_ok());
        let mut short_listener = port_open(1);
        let Some(stream_open::Purpose::PortConnect(port)) = short_listener.purpose.as_mut() else {
            unreachable!()
        };
        port.listener_id.pop();
        assert_eq!(
            PurposeSpec::from_open(&short_listener),
            Err(ErrorCode::InvalidArgument)
        );

        let mut media = file_open(2, b"x");
        let Some(stream_open::Purpose::FileObject(blob)) = media.purpose.as_mut() else {
            unreachable!()
        };
        blob.media_type = format!("a/{}", "b".repeat(MAX_METADATA_BYTES - 2));
        assert!(PurposeSpec::from_open(&media).is_ok());
        let Some(stream_open::Purpose::FileObject(blob)) = media.purpose.as_mut() else {
            unreachable!()
        };
        blob.media_type.push('x');
        assert_eq!(
            PurposeSpec::from_open(&media),
            Err(ErrorCode::InvalidArgument)
        );

        let manifest = update_manifest(b"x");
        let artifact = |signed| artifact_open(3, signed);
        let valid = signed_manifest(&manifest);
        assert!(PurposeSpec::from_open(&artifact(valid.clone())).is_ok());
        let mut zero_signatures = valid.clone();
        zero_signatures.signatures.clear();
        assert_eq!(
            PurposeSpec::from_open(&artifact(zero_signatures)),
            Err(ErrorCode::InvalidArgument)
        );
        let mut two_signatures = valid.clone();
        two_signatures.signatures.push(generated::UpdateSignature {
            key_id: "k".repeat(MAX_METADATA_BYTES),
            signature: vec![2; UPDATE_SIGNATURE_BYTES],
        });
        assert!(PurposeSpec::from_open(&artifact(two_signatures.clone())).is_ok());
        let mut duplicate_key = two_signatures;
        duplicate_key.signatures[1].key_id = duplicate_key.signatures[0].key_id.clone();
        assert_eq!(
            PurposeSpec::from_open(&artifact(duplicate_key)),
            Err(ErrorCode::InvalidArgument)
        );
        let mut empty_key = valid.clone();
        empty_key.signatures[0].key_id.clear();
        assert_eq!(
            PurposeSpec::from_open(&artifact(empty_key)),
            Err(ErrorCode::InvalidArgument)
        );
        let mut unmatched_key = valid.clone();
        unmatched_key.signatures[0].key_id = "different".into();
        assert_eq!(
            PurposeSpec::from_open(&artifact(unmatched_key)),
            Err(ErrorCode::InvalidArgument)
        );
        let mut too_many = valid.clone();
        too_many.signatures = vec![too_many.signatures[0].clone(); MAX_UPDATE_SIGNATURES + 1];
        assert_eq!(
            PurposeSpec::from_open(&artifact(too_many)),
            Err(ErrorCode::InvalidArgument)
        );
        let mut bad_signature = valid.clone();
        bad_signature.signatures[0].signature.pop();
        assert_eq!(
            PurposeSpec::from_open(&artifact(bad_signature)),
            Err(ErrorCode::InvalidArgument)
        );
        let mut long_signature = valid.clone();
        long_signature.signatures[0].signature.push(0);
        assert_eq!(
            PurposeSpec::from_open(&artifact(long_signature)),
            Err(ErrorCode::InvalidArgument)
        );
        let mut oversized_key = valid.clone();
        oversized_key.signatures[0].key_id = "k".repeat(MAX_METADATA_BYTES + 1);
        assert_eq!(
            PurposeSpec::from_open(&artifact(oversized_key)),
            Err(ErrorCode::InvalidArgument)
        );
        let mut oversized_manifest_field = manifest.clone();
        oversized_manifest_field.key_id = "k".repeat(MAX_METADATA_BYTES + 1);
        let invalid_manifest_field = generated::SignedUpdateManifest {
            manifest_protobuf: oversized_manifest_field.encode_to_vec(),
            signatures: valid.signatures.clone(),
        };
        assert_eq!(
            PurposeSpec::from_open(&artifact(invalid_manifest_field)),
            Err(ErrorCode::InvalidArgument)
        );
        let mut oversized_manifest = valid.clone();
        oversized_manifest.manifest_protobuf = vec![0; MAX_MANIFEST_BYTES + 1];
        assert_eq!(
            PurposeSpec::from_open(&artifact(oversized_manifest)),
            Err(ErrorCode::InvalidArgument)
        );

        for max_boundary in [
            {
                let mut value = manifest.clone();
                value.key_id = "k".repeat(MAX_METADATA_BYTES);
                value
            },
            {
                let mut value = manifest.clone();
                value.version = "v".repeat(MAX_METADATA_BYTES);
                value
            },
            {
                let mut value = manifest.clone();
                value.build_id = "b".repeat(MAX_METADATA_BYTES);
                value
            },
            {
                let mut value = manifest.clone();
                value.target_triple = "t".repeat(MAX_METADATA_BYTES);
                value.size = MAX_ARTIFACT_BYTES;
                value
            },
        ] {
            assert!(PurposeSpec::from_open(&artifact(signed_manifest(&max_boundary))).is_ok());
        }

        macro_rules! reject_manifest_default {
            ($field:ident, $value:expr) => {{
                let mut invalid = manifest.clone();
                invalid.$field = $value;
                assert_eq!(
                    PurposeSpec::from_open(&artifact(signed_manifest(&invalid))),
                    Err(ErrorCode::InvalidArgument),
                    stringify!($field)
                );
            }};
        }
        reject_manifest_default!(format_version, 0);
        reject_manifest_default!(format_version, 2);
        reject_manifest_default!(key_id, String::new());
        reject_manifest_default!(channel, generated::UpdateChannel::Unspecified as i32);
        reject_manifest_default!(version, String::new());
        reject_manifest_default!(build_id, String::new());
        reject_manifest_default!(protocol_major_min, 0);
        reject_manifest_default!(target_triple, String::new());
        reject_manifest_default!(size, 0);
        reject_manifest_default!(sha256, vec![0; 32]);
        reject_manifest_default!(created_unix_seconds, 0);
        reject_manifest_default!(expires_unix_seconds, 1);
        reject_manifest_default!(anti_rollback_sequence, 0);
        reject_manifest_default!(target_os, generated::TargetOs::Unspecified as i32);
        reject_manifest_default!(target_arch, generated::TargetArch::Unspecified as i32);

        let mut pane = terminal_output_open(4);
        let Some(stream_open::Purpose::TerminalOutput(terminal)) = pane.purpose.as_mut() else {
            unreachable!()
        };
        terminal.pane_id = "p".repeat(MAX_METADATA_BYTES);
        assert!(PurposeSpec::from_open(&pane).is_ok());
        let Some(stream_open::Purpose::TerminalOutput(terminal)) = pane.purpose.as_mut() else {
            unreachable!()
        };
        terminal.pane_id.push('x');
        assert_eq!(
            PurposeSpec::from_open(&pane),
            Err(ErrorCode::InvalidArgument)
        );
    }

    #[test]
    fn declared_overrun_duplicate_open_half_close_and_finish_races_are_terminal_safe() {
        let mut streams = StreamRegistry::default();
        streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(blob_open(1, b"x")),
                0,
            )
            .unwrap();
        streams.process(StreamPeer::Local, accept(1), 0).unwrap();
        let overrun = streams
            .process(StreamPeer::Remote, data(1, 0, b"xy"), 1)
            .unwrap_err();
        assert_eq!(error_code(&overrun), Some(ErrorCode::IntegrityFailed));
        assert!(matches!(
            overrun,
            StreamFailure::Abort {
                release: Some(_),
                ..
            }
        ));

        let mut streams = StreamRegistry::default();
        streams
            .process(StreamPeer::Remote, StreamMessage::Open(port_open(2)), 0)
            .unwrap();
        streams.process(StreamPeer::Local, accept(2), 0).unwrap();
        let unknown = streams
            .process(
                StreamPeer::Remote,
                StreamMessage::HalfClose(generated::StreamHalfClose {
                    stream_id: 2,
                    direction: 99,
                }),
                1,
            )
            .unwrap_err();
        assert!(matches!(
            unknown,
            StreamFailure::Abort {
                release: Some(_),
                ..
            }
        ));
        assert_eq!(streams.active_count(), 0);

        let mut streams = StreamRegistry::default();
        streams
            .process(
                StreamPeer::Local,
                StreamMessage::Open(terminal_output_open(3)),
                0,
            )
            .unwrap();
        streams.process(StreamPeer::Remote, accept(3), 0).unwrap();
        let sender_close = StreamMessage::HalfClose(generated::StreamHalfClose {
            stream_id: 3,
            direction: HalfCloseDirection::SenderToReceiver as i32,
        });
        let receiver_close = StreamMessage::HalfClose(generated::StreamHalfClose {
            stream_id: 3,
            direction: HalfCloseDirection::ReceiverToSender as i32,
        });
        streams.process(StreamPeer::Local, sender_close, 1).unwrap();
        streams
            .process(StreamPeer::Remote, receiver_close.clone(), 2)
            .unwrap();
        assert_eq!(streams.record(3).unwrap().state, StreamState::Finishing);
        assert_eq!(
            streams.process(StreamPeer::Remote, receiver_close.clone(), 3),
            Ok(StreamEffect::None)
        );
        streams.complete_streaming(3).unwrap();
        assert_eq!(
            streams.process(StreamPeer::Remote, receiver_close, 4),
            Ok(StreamEffect::LateIgnored)
        );

        let mut streams = StreamRegistry::default();
        let bytes = b"race";
        streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(blob_open(4, bytes)),
                0,
            )
            .unwrap();
        streams.process(StreamPeer::Local, accept(4), 0).unwrap();
        streams
            .process(StreamPeer::Remote, data(4, 0, bytes), 1)
            .unwrap();
        streams
            .process(
                StreamPeer::Remote,
                StreamMessage::HalfClose(generated::StreamHalfClose {
                    stream_id: 4,
                    direction: HalfCloseDirection::SenderToReceiver as i32,
                }),
                2,
            )
            .unwrap();
        streams
            .process(
                StreamPeer::Local,
                StreamMessage::HalfClose(generated::StreamHalfClose {
                    stream_id: 4,
                    direction: HalfCloseDirection::ReceiverToSender as i32,
                }),
                3,
            )
            .unwrap();
        assert!(matches!(
            streams
                .process(StreamPeer::Remote, finish(4, bytes), 4)
                .unwrap(),
            StreamEffect::Finalize { .. }
        ));
    }

    #[test]
    fn purpose_policy_table_is_closed_and_matches_all_ratified_oneofs() {
        assert_eq!(PURPOSE_POLICIES.len(), 9);
        assert!(PURPOSE_POLICIES.iter().all(|policy| !policy.resumable));
        assert_eq!(
            PURPOSE_POLICIES
                .iter()
                .filter(|policy| policy.staging != StagingPolicy::None)
                .map(|policy| policy.purpose)
                .collect::<Vec<_>>(),
            [StreamPurpose::ClipboardBlob, StreamPurpose::Artifact]
        );
        assert!(PURPOSE_POLICIES
            .iter()
            .filter(|policy| policy.max_length.is_some())
            .all(|policy| policy.digest == DigestPolicy::Required));
    }
}
