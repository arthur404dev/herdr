//! Transport-independent server replacement ownership model.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

#[cfg(test)]
use prost::Message;

use super::attachment::LifecycleError;
use super::contract::{ROLE_CAPABILITIES, ROLE_DOMAINS};
use super::core::{
    decode_envelope, MAX_CLIENTS, MAX_FRAME_BYTES, MAX_RELIABLE_BYTES, MAX_RELIABLE_MESSAGES,
    MAX_REQUESTS, MAX_STREAMS,
};
use super::generated::{
    self, Capability, Domain, HandoffFdKind, HandoffManifest, HandoffOwnershipRecord, HandoffPhase,
    OperationCode, Priority, Role,
};
use super::operation::{metadata, validate_arguments};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlatformReplacement {
    UnixTransfer,
    WindowsReconnect,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DrainReconnectState {
    pub old_process_epoch: [u8; 16],
    pub new_process_epoch: [u8; 16],
    pub full_resync_required: bool,
    pub fd_transfer_allowed: bool,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReplacementMode {
    Transfer,
    DrainReconnect(DrainReconnectState),
}
impl ReplacementMode {
    pub fn windows(old_process_epoch: [u8; 16], new_process_epoch: [u8; 16]) -> Self {
        Self::DrainReconnect(DrainReconnectState {
            old_process_epoch,
            new_process_epoch,
            full_resync_required: true,
            fd_transfer_allowed: false,
        })
    }
}

#[derive(Clone, Debug)]
pub struct FrozenManifest(Arc<HandoffManifest>);

#[cfg(test)]
const FROZEN_MANIFEST_VALIDATION_LABELS: &[&str] = &[
    "format",
    "server id",
    "old id",
    "new id",
    "same epochs",
    "epoch",
    "digest",
    "attachment aggregate",
    "attachment id",
    "client id",
    "principal",
    "closed role",
    "closed capability",
    "duplicate capability",
    "protocol major",
    "protocol minor",
    "duplicate attachment",
    "duplicate link fd grant",
    "inbound sequence",
    "outbound sequence",
    "decoder bytes",
    "queue count",
    "queue priority closed",
    "queue priority stream",
    "queue decode",
    "queue body",
    "queue envelope priority",
    "queue major",
    "queue minor",
    "queue server",
    "queue attachment",
    "queue message zero",
    "queue message beyond next",
    "subscription count",
    "subscription without grant",
    "subscription zero revision",
    "subscription closed domain",
    "subscription duplicate domain",
    "request count",
    "request absent",
    "request id zero",
    "request duplicate",
    "request committed",
    "request remaining zero",
    "request deadline zero",
    "request remaining beyond deadline",
    "request operation",
    "request arguments",
    "request digest",
    "request id beyond next",
    "presentation revision",
    "presentation zero baseline",
    "presentation missing dimensions",
    "presentation zero rows",
    "presentation zero columns",
    "fd count",
    "fd token duplicate",
    "fd kind",
    "fd owner",
    "fd owner length",
    "fd zero index",
    "fd duplicate owner",
    "fd link wrong kind",
    "fd missing link",
    "nonce count",
    "nonce issue absent",
    "nonce issuer",
    "nonce bytes",
    "nonce duplicate",
    "nonce ttl",
    "nonce client",
    "nonce role",
    "nonce session",
    "nonce destination",
    "nonce context",
    "nonce principal",
    "ownership absent",
    "ownership digest",
    "ownership epoch",
    "ownership owner",
    "ownership format",
    "ownership server",
    "ownership new owner",
    "ownership phase",
    "ownership sequence",
];

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum ManifestValidationCode {
    Format,
    ServerId,
    OldId,
    NewId,
    SameEpochs,
    Epoch,
    Digest,
    AttachmentAggregate,
    AttachmentId,
    ClientId,
    Principal,
    ClosedRole,
    ClosedCapability,
    DuplicateCapability,
    ProtocolMajor,
    ProtocolMinor,
    DuplicateAttachment,
    DuplicateLinkFdGrant,
    InboundSequence,
    OutboundSequence,
    DecoderBytes,
    QueueCount,
    QueuePriorityClosed,
    QueuePriorityStream,
    QueueDecode,
    QueueBody,
    QueueEnvelopePriority,
    QueueMajor,
    QueueMinor,
    QueueServer,
    QueueAttachment,
    QueueMessageZero,
    QueueMessageBeyondNext,
    SubscriptionCount,
    SubscriptionWithoutGrant,
    SubscriptionZeroRevision,
    SubscriptionClosedDomain,
    SubscriptionDuplicateDomain,
    RequestCount,
    RequestAbsent,
    RequestIdZero,
    RequestDuplicate,
    RequestCommitted,
    RequestRemainingZero,
    RequestDeadlineZero,
    RequestRemainingBeyondDeadline,
    RequestOperation,
    RequestArguments,
    RequestDigest,
    RequestIdBeyondNext,
    PresentationRevision,
    PresentationZeroBaseline,
    PresentationMissingDimensions,
    PresentationZeroRows,
    PresentationZeroColumns,
    FdCount,
    FdTokenDuplicate,
    FdKind,
    FdOwner,
    FdOwnerLength,
    FdZeroIndex,
    FdDuplicateOwner,
    FdLinkWrongKind,
    FdMissingLink,
    NonceCount,
    NonceIssueAbsent,
    NonceIssuer,
    NonceBytes,
    NonceDuplicate,
    NonceTtl,
    NonceClient,
    NonceRole,
    NonceSession,
    NonceDestination,
    NonceContext,
    NoncePrincipal,
    OwnershipAbsent,
    OwnershipDigest,
    OwnershipEpoch,
    OwnershipOwner,
    OwnershipFormat,
    OwnershipServer,
    OwnershipNewOwner,
    OwnershipPhase,
    OwnershipSequence,
}

impl ManifestValidationCode {
    #[cfg(test)]
    const ALL: [Self; 85] = [
        Self::Format,
        Self::ServerId,
        Self::OldId,
        Self::NewId,
        Self::SameEpochs,
        Self::Epoch,
        Self::Digest,
        Self::AttachmentAggregate,
        Self::AttachmentId,
        Self::ClientId,
        Self::Principal,
        Self::ClosedRole,
        Self::ClosedCapability,
        Self::DuplicateCapability,
        Self::ProtocolMajor,
        Self::ProtocolMinor,
        Self::DuplicateAttachment,
        Self::DuplicateLinkFdGrant,
        Self::InboundSequence,
        Self::OutboundSequence,
        Self::DecoderBytes,
        Self::QueueCount,
        Self::QueuePriorityClosed,
        Self::QueuePriorityStream,
        Self::QueueDecode,
        Self::QueueBody,
        Self::QueueEnvelopePriority,
        Self::QueueMajor,
        Self::QueueMinor,
        Self::QueueServer,
        Self::QueueAttachment,
        Self::QueueMessageZero,
        Self::QueueMessageBeyondNext,
        Self::SubscriptionCount,
        Self::SubscriptionWithoutGrant,
        Self::SubscriptionZeroRevision,
        Self::SubscriptionClosedDomain,
        Self::SubscriptionDuplicateDomain,
        Self::RequestCount,
        Self::RequestAbsent,
        Self::RequestIdZero,
        Self::RequestDuplicate,
        Self::RequestCommitted,
        Self::RequestRemainingZero,
        Self::RequestDeadlineZero,
        Self::RequestRemainingBeyondDeadline,
        Self::RequestOperation,
        Self::RequestArguments,
        Self::RequestDigest,
        Self::RequestIdBeyondNext,
        Self::PresentationRevision,
        Self::PresentationZeroBaseline,
        Self::PresentationMissingDimensions,
        Self::PresentationZeroRows,
        Self::PresentationZeroColumns,
        Self::FdCount,
        Self::FdTokenDuplicate,
        Self::FdKind,
        Self::FdOwner,
        Self::FdOwnerLength,
        Self::FdZeroIndex,
        Self::FdDuplicateOwner,
        Self::FdLinkWrongKind,
        Self::FdMissingLink,
        Self::NonceCount,
        Self::NonceIssueAbsent,
        Self::NonceIssuer,
        Self::NonceBytes,
        Self::NonceDuplicate,
        Self::NonceTtl,
        Self::NonceClient,
        Self::NonceRole,
        Self::NonceSession,
        Self::NonceDestination,
        Self::NonceContext,
        Self::NoncePrincipal,
        Self::OwnershipAbsent,
        Self::OwnershipDigest,
        Self::OwnershipEpoch,
        Self::OwnershipOwner,
        Self::OwnershipFormat,
        Self::OwnershipServer,
        Self::OwnershipNewOwner,
        Self::OwnershipPhase,
        Self::OwnershipSequence,
    ];
}

impl FrozenManifest {
    #[cfg(test)]
    fn validation_labels() -> &'static [&'static str] {
        FROZEN_MANIFEST_VALIDATION_LABELS
    }
    pub fn validate(manifest: HandoffManifest) -> Result<Self, LifecycleError> {
        Self::validation_code(&manifest).map_err(|_| LifecycleError::ProtocolViolation)?;
        let record = manifest
            .ownership_record
            .as_ref()
            .ok_or(LifecycleError::ProtocolViolation)?;
        if manifest.format_version != 1
            || manifest.server_instance_id.len() != 16
            || manifest.server_instance_id.iter().all(|byte| *byte == 0)
            || manifest.old_process_epoch.len() != 16
            || manifest.old_process_epoch.iter().all(|byte| *byte == 0)
            || manifest.new_process_epoch.len() != 16
            || manifest.new_process_epoch.iter().all(|byte| *byte == 0)
            || manifest.old_process_epoch == manifest.new_process_epoch
            || manifest.ownership_epoch == 0
            || manifest.state_digest.len() != 32
            || manifest.attachments.len() > MAX_CLIENTS
            || manifest.fds.len() > 64
            || manifest.transferable_nonces.len() > 64
            || !ownership_matches(&manifest, record, HandoffPhase::Prepare)
        {
            return Err(LifecycleError::ProtocolViolation);
        }
        let mut attachment_ids = std::collections::HashSet::new();
        let mut link_fds = std::collections::HashSet::new();
        let mut aggregate_queue_bytes = 0usize;
        for attachment in &manifest.attachments {
            let role =
                Role::try_from(attachment.role).map_err(|_| LifecycleError::ProtocolViolation)?;
            let allowed_capabilities = ROLE_CAPABILITIES
                .iter()
                .find(|row| row.0 == role as i32)
                .map(|row| row.1)
                .ok_or(LifecycleError::ProtocolViolation)?;
            let allowed_domains = ROLE_DOMAINS
                .iter()
                .find(|row| row.0 == role as i32)
                .map(|row| row.1)
                .ok_or(LifecycleError::ProtocolViolation)?;
            let capabilities: std::collections::HashSet<_> =
                attachment.capabilities.iter().copied().collect();
            let mut domains = std::collections::HashSet::new();
            if attachment.attachment_id.len() != 16
                || attachment.attachment_id.iter().all(|byte| *byte == 0)
                || attachment.client_instance_id.len() != 16
                || attachment.client_instance_id.iter().all(|byte| *byte == 0)
                || !valid_principal(attachment.principal.as_ref())
                || role == Role::Unspecified
                || attachment.protocol_major != 1
                || attachment.protocol_minor != 0
                || attachment.next_inbound_message_id == 0
                || attachment.next_outbound_message_id == 0
                || attachment.decoder_partial_buffer.len() > MAX_FRAME_BYTES
                || attachment.queued_envelopes.len() > MAX_RELIABLE_MESSAGES
                || attachment.subscriptions.len() > MAX_STREAMS
                || attachment.transferable_requests.len() > MAX_REQUESTS
                || capabilities.len() != attachment.capabilities.len()
                || capabilities.iter().any(|value| {
                    Capability::try_from(*value).is_err() || !allowed_capabilities.contains(value)
                })
                || (!attachment.subscriptions.is_empty()
                    && !capabilities.contains(&(Capability::StateSubscribe as i32)))
                || attachment.subscriptions.iter().any(|cursor| {
                    cursor.revision == 0
                        || Domain::try_from(cursor.domain).is_err()
                        || !allowed_domains.contains(&cursor.domain)
                        || !domains.insert(cursor.domain)
                })
                || !attachment_ids.insert(attachment.attachment_id.clone())
                || attachment.link_fd_index == 0
                || !link_fds.insert(attachment.link_fd_index)
            {
                return Err(LifecycleError::ProtocolViolation);
            }
            if let Some(cursor) = &attachment.presentation {
                if cursor.baseline_sequence == 0
                    || cursor.frame_sequence < cursor.baseline_sequence
                    || cursor
                        .dimensions
                        .as_ref()
                        .is_none_or(|d| d.rows == 0 || d.columns == 0)
                {
                    return Err(LifecycleError::ProtocolViolation);
                }
            }
            let mut last_message_id = 0;
            let mut attachment_queue_bytes = 0usize;
            for queued in &attachment.queued_envelopes {
                let priority = Priority::try_from(queued.priority)
                    .map_err(|_| LifecycleError::ProtocolViolation)?;
                let envelope = decode_envelope(queued.encoded_envelope.as_slice())
                    .map_err(|_| LifecycleError::ProtocolViolation)?;
                if matches!(priority, Priority::Unspecified | Priority::Stream)
                    || envelope.priority != queued.priority
                    || envelope.body.is_none()
                    || envelope.protocol_major != 1
                    || envelope.protocol_minor != 0
                    || envelope.server_instance_id != manifest.server_instance_id
                    || envelope.attachment_id != attachment.attachment_id
                    || envelope.message_id <= last_message_id
                    || envelope.message_id >= attachment.next_outbound_message_id
                {
                    return Err(LifecycleError::ProtocolViolation);
                }
                last_message_id = envelope.message_id;
                attachment_queue_bytes = attachment_queue_bytes
                    .checked_add(queued.encoded_envelope.len())
                    .ok_or(LifecycleError::ProtocolViolation)?;
                aggregate_queue_bytes = aggregate_queue_bytes
                    .checked_add(queued.encoded_envelope.len())
                    .ok_or(LifecycleError::ProtocolViolation)?;
            }
            if attachment_queue_bytes > MAX_RELIABLE_BYTES
                || aggregate_queue_bytes
                    > MAX_RELIABLE_BYTES
                        .checked_mul(MAX_CLIENTS)
                        .ok_or(LifecycleError::ProtocolViolation)?
            {
                return Err(LifecycleError::ProtocolViolation);
            }
            let mut request_ids = std::collections::HashSet::new();
            for state in &attachment.transferable_requests {
                let request = state
                    .request
                    .as_ref()
                    .ok_or(LifecycleError::ProtocolViolation)?;
                if request.request_id == 0
                    || !request_ids.insert(request.request_id)
                    || state.committed
                    || state.deadline_remaining_ms == 0
                    || request.deadline_ms == 0
                    || state.deadline_remaining_ms > request.deadline_ms
                    || state.deadline_remaining_ms > 30_000
                    || request.operation != OperationCode::OperationServerLiveHandoff as i32
                        && request.operation != OperationCode::OperationUpdateActivateRequest as i32
                    || request.arguments.as_ref().is_none_or(|arguments| {
                        OperationCode::try_from(request.operation)
                            .ok()
                            .and_then(metadata)
                            .is_none_or(|metadata| !validate_arguments(metadata, arguments))
                    })
                    || state.request_payload_sha256.len() != 32
                    || request.request_id >= attachment.next_inbound_message_id
                {
                    return Err(LifecycleError::ProtocolViolation);
                }
            }
        }
        let mut fd_indices = std::collections::HashSet::new();
        let mut fd_owners = std::collections::HashSet::new();
        for fd in &manifest.fds {
            let kind =
                HandoffFdKind::try_from(fd.kind).map_err(|_| LifecycleError::ProtocolViolation)?;
            if fd.fd_index == 0
                || kind == HandoffFdKind::Unspecified
                || fd.owner_id.is_empty()
                || fd.owner_id.len() > 4096
                || !fd_indices.insert(fd.fd_index)
                || !fd_owners.insert((fd.kind, fd.owner_id.clone()))
            {
                return Err(LifecycleError::ProtocolViolation);
            }
            if link_fds.contains(&fd.fd_index) && kind != HandoffFdKind::LinkSocket {
                return Err(LifecycleError::ProtocolViolation);
            }
        }
        if !link_fds.is_subset(&fd_indices) {
            return Err(LifecycleError::ProtocolViolation);
        }
        let mut nonces = std::collections::HashSet::new();
        for transferable in &manifest.transferable_nonces {
            let issue = transferable
                .issue
                .as_ref()
                .ok_or(LifecycleError::ProtocolViolation)?;
            let issuer = manifest
                .attachments
                .iter()
                .find(|attachment| attachment.attachment_id == transferable.issuer_attachment_id)
                .ok_or(LifecycleError::ProtocolViolation)?;
            if issue.nonce.len() != 32
                || !nonces.insert(issue.nonce.clone())
                || issue.ttl_ms != 30_000
                || issue.client_instance_id != issuer.client_instance_id
                || issue.role != issuer.role
                || issue.session_id.is_empty()
                || issue.destination_server_lineage.is_empty()
                || issue.target_context_id.is_empty()
                || transferable.principal.as_ref() != issuer.principal.as_ref()
            {
                return Err(LifecycleError::ProtocolViolation);
            }
        }
        Ok(Self(Arc::new(manifest)))
    }
    fn validation_code(manifest: &HandoffManifest) -> Result<(), ManifestValidationCode> {
        use ManifestValidationCode as C;
        macro_rules! reject {
            ($condition:expr, $code:expr) => {
                if $condition {
                    return Err($code);
                }
            };
        }

        reject!(manifest.format_version != 1, C::Format);
        reject!(
            manifest.server_instance_id.len() != 16
                || manifest.server_instance_id.iter().all(|byte| *byte == 0),
            C::ServerId
        );
        reject!(
            manifest.old_process_epoch.len() != 16
                || manifest.old_process_epoch.iter().all(|byte| *byte == 0),
            C::OldId
        );
        reject!(
            manifest.new_process_epoch.len() != 16
                || manifest.new_process_epoch.iter().all(|byte| *byte == 0),
            C::NewId
        );
        reject!(
            manifest.old_process_epoch == manifest.new_process_epoch,
            C::SameEpochs
        );
        reject!(manifest.ownership_epoch == 0, C::Epoch);
        reject!(manifest.state_digest.len() != 32, C::Digest);
        reject!(
            manifest.attachments.len() > MAX_CLIENTS,
            C::AttachmentAggregate
        );
        reject!(manifest.fds.len() > 64, C::FdCount);
        reject!(manifest.transferable_nonces.len() > 64, C::NonceCount);

        let mut attachment_ids = std::collections::HashSet::new();
        let mut link_fds = std::collections::HashSet::new();
        for attachment in &manifest.attachments {
            reject!(
                attachment.attachment_id.len() != 16
                    || attachment.attachment_id.iter().all(|byte| *byte == 0),
                C::AttachmentId
            );
            reject!(
                attachment.client_instance_id.len() != 16
                    || attachment.client_instance_id.iter().all(|byte| *byte == 0),
                C::ClientId
            );
            reject!(
                !valid_principal(attachment.principal.as_ref()),
                C::Principal
            );
            let role = Role::try_from(attachment.role).map_err(|_| C::ClosedRole)?;
            reject!(role == Role::Unspecified, C::ClosedRole);
            let allowed_capabilities = ROLE_CAPABILITIES
                .iter()
                .find(|row| row.0 == role as i32)
                .map(|row| row.1)
                .ok_or(C::ClosedRole)?;
            let allowed_domains = ROLE_DOMAINS
                .iter()
                .find(|row| row.0 == role as i32)
                .map(|row| row.1)
                .ok_or(C::ClosedRole)?;
            let capabilities: std::collections::HashSet<_> =
                attachment.capabilities.iter().copied().collect();
            reject!(
                capabilities.len() != attachment.capabilities.len(),
                C::DuplicateCapability
            );
            reject!(capabilities.iter().any(|v| Capability::try_from(*v).is_err() || !allowed_capabilities.contains(v)), C::ClosedCapability);
            reject!(attachment.protocol_major != 1, C::ProtocolMajor);
            reject!(attachment.protocol_minor != 0, C::ProtocolMinor);
            reject!(
                !attachment_ids.insert(attachment.attachment_id.clone()),
                C::DuplicateAttachment
            );
            reject!(attachment.link_fd_index == 0, C::FdZeroIndex);
            reject!(
                !link_fds.insert(attachment.link_fd_index),
                C::DuplicateLinkFdGrant
            );
            reject!(attachment.next_inbound_message_id == 0, C::InboundSequence);
            reject!(
                attachment.next_outbound_message_id == 0,
                C::OutboundSequence
            );
            reject!(
                attachment.decoder_partial_buffer.len() > MAX_FRAME_BYTES,
                C::DecoderBytes
            );
            reject!(
                attachment.queued_envelopes.len() > MAX_RELIABLE_MESSAGES,
                C::QueueCount
            );
            reject!(
                attachment.subscriptions.len() > MAX_STREAMS,
                C::SubscriptionCount
            );
            reject!(
                !attachment.subscriptions.is_empty()
                    && !capabilities.contains(&(Capability::StateSubscribe as i32)),
                C::SubscriptionWithoutGrant
            );
            let mut domains = std::collections::HashSet::new();
            for cursor in &attachment.subscriptions {
                reject!(cursor.revision == 0, C::SubscriptionZeroRevision);
                reject!(
                    Domain::try_from(cursor.domain).is_err()
                        || !allowed_domains.contains(&cursor.domain),
                    C::SubscriptionClosedDomain
                );
                reject!(
                    !domains.insert(cursor.domain),
                    C::SubscriptionDuplicateDomain
                );
            }
            reject!(
                attachment.transferable_requests.len() > MAX_REQUESTS,
                C::RequestCount
            );
            if let Some(cursor) = &attachment.presentation {
                reject!(
                    cursor.frame_sequence < cursor.baseline_sequence,
                    C::PresentationRevision
                );
                reject!(cursor.baseline_sequence == 0, C::PresentationZeroBaseline);
                let dimensions = cursor
                    .dimensions
                    .as_ref()
                    .ok_or(C::PresentationMissingDimensions)?;
                reject!(dimensions.rows == 0, C::PresentationZeroRows);
                reject!(dimensions.columns == 0, C::PresentationZeroColumns);
            }
            let mut last_message_id = 0;
            for queued in &attachment.queued_envelopes {
                let priority =
                    Priority::try_from(queued.priority).map_err(|_| C::QueuePriorityClosed)?;
                reject!(
                    priority == Priority::Stream || priority == Priority::Unspecified,
                    C::QueuePriorityStream
                );
                let envelope = decode_envelope(queued.encoded_envelope.as_slice())
                    .map_err(|_| C::QueueDecode)?;
                reject!(envelope.body.is_none(), C::QueueBody);
                reject!(
                    envelope.priority != queued.priority,
                    C::QueueEnvelopePriority
                );
                reject!(envelope.protocol_major != 1, C::QueueMajor);
                reject!(envelope.protocol_minor != 0, C::QueueMinor);
                reject!(
                    envelope.server_instance_id != manifest.server_instance_id,
                    C::QueueServer
                );
                reject!(
                    envelope.attachment_id != attachment.attachment_id,
                    C::QueueAttachment
                );
                reject!(
                    envelope.message_id == 0 || envelope.message_id <= last_message_id,
                    C::QueueMessageZero
                );
                reject!(
                    envelope.message_id >= attachment.next_outbound_message_id,
                    C::QueueMessageBeyondNext
                );
                last_message_id = envelope.message_id;
            }
            let mut request_ids = std::collections::HashSet::new();
            for state in &attachment.transferable_requests {
                let request = state.request.as_ref().ok_or(C::RequestAbsent)?;
                reject!(request.request_id == 0, C::RequestIdZero);
                reject!(!request_ids.insert(request.request_id), C::RequestDuplicate);
                reject!(state.committed, C::RequestCommitted);
                reject!(state.deadline_remaining_ms == 0, C::RequestRemainingZero);
                reject!(request.deadline_ms == 0, C::RequestDeadlineZero);
                reject!(
                    state.deadline_remaining_ms > request.deadline_ms
                        || state.deadline_remaining_ms > 30_000,
                    C::RequestRemainingBeyondDeadline
                );
                reject!(
                    request.operation != OperationCode::OperationServerLiveHandoff as i32
                        && request.operation
                            != OperationCode::OperationUpdateActivateRequest as i32,
                    C::RequestOperation
                );
                reject!(
                    request.arguments.as_ref().is_none_or(|arguments| {
                        OperationCode::try_from(request.operation)
                            .ok()
                            .and_then(metadata)
                            .is_none_or(|metadata| !validate_arguments(metadata, arguments))
                    }),
                    C::RequestArguments
                );
                reject!(state.request_payload_sha256.len() != 32, C::RequestDigest);
                reject!(
                    request.request_id >= attachment.next_inbound_message_id,
                    C::RequestIdBeyondNext
                );
            }
        }
        let mut fd_indices = std::collections::HashSet::new();
        let mut fd_owners = std::collections::HashSet::new();
        for fd in &manifest.fds {
            reject!(fd.fd_index == 0, C::FdZeroIndex);
            let kind = HandoffFdKind::try_from(fd.kind).map_err(|_| C::FdKind)?;
            reject!(kind == HandoffFdKind::Unspecified, C::FdKind);
            reject!(fd.owner_id.is_empty(), C::FdOwner);
            reject!(fd.owner_id.len() > 4096, C::FdOwnerLength);
            reject!(!fd_indices.insert(fd.fd_index), C::FdTokenDuplicate);
            reject!(
                !fd_owners.insert((fd.kind, fd.owner_id.clone())),
                C::FdDuplicateOwner
            );
            reject!(
                link_fds.contains(&fd.fd_index) && kind != HandoffFdKind::LinkSocket,
                C::FdLinkWrongKind
            );
        }
        reject!(!link_fds.is_subset(&fd_indices), C::FdMissingLink);
        let mut nonces = std::collections::HashSet::new();
        for transferable in &manifest.transferable_nonces {
            let issue = transferable.issue.as_ref().ok_or(C::NonceIssueAbsent)?;
            let issuer = manifest
                .attachments
                .iter()
                .find(|a| a.attachment_id == transferable.issuer_attachment_id)
                .ok_or(C::NonceIssuer)?;
            reject!(issue.nonce.len() != 32, C::NonceBytes);
            reject!(!nonces.insert(issue.nonce.clone()), C::NonceDuplicate);
            reject!(issue.ttl_ms != 30_000, C::NonceTtl);
            reject!(
                issue.client_instance_id != issuer.client_instance_id,
                C::NonceClient
            );
            reject!(issue.role != issuer.role, C::NonceRole);
            reject!(issue.session_id.is_empty(), C::NonceSession);
            reject!(
                issue.destination_server_lineage.is_empty(),
                C::NonceDestination
            );
            reject!(issue.target_context_id.is_empty(), C::NonceContext);
            reject!(
                transferable.principal.as_ref() != issuer.principal.as_ref(),
                C::NoncePrincipal
            );
        }
        let record = manifest
            .ownership_record
            .as_ref()
            .ok_or(C::OwnershipAbsent)?;
        reject!(
            record.state_digest != manifest.state_digest,
            C::OwnershipDigest
        );
        reject!(
            record.ownership_epoch != manifest.ownership_epoch,
            C::OwnershipEpoch
        );
        reject!(
            record.old_process_epoch != manifest.old_process_epoch,
            C::OwnershipOwner
        );
        reject!(record.format_version != 1, C::OwnershipFormat);
        reject!(
            record.server_instance_id != manifest.server_instance_id,
            C::OwnershipServer
        );
        reject!(
            record.new_process_epoch != manifest.new_process_epoch,
            C::OwnershipNewOwner
        );
        reject!(
            record.phase != HandoffPhase::Prepare as i32,
            C::OwnershipPhase
        );
        reject!(record.journal_sequence == 0, C::OwnershipSequence);
        Ok(())
    }
    pub fn get(&self) -> &HandoffManifest {
        &self.0
    }
}

fn valid_principal(principal: Option<&generated::TransportPrincipal>) -> bool {
    use generated::transport_principal::ServerEvidence;
    principal.is_some_and(|principal| {
        match (
            &principal.server_evidence,
            generated::PrincipalKind::try_from(principal.kind),
        ) {
            (Some(ServerEvidence::UnixUid(_)), Ok(generated::PrincipalKind::UnixUid)) => true,
            (Some(ServerEvidence::WindowsSid(sid)), Ok(generated::PrincipalKind::WindowsSid)) => {
                !sid.is_empty() && sid.len() <= 184
            }
            _ => false,
        }
    })
}
fn ownership_matches(
    manifest: &HandoffManifest,
    record: &HandoffOwnershipRecord,
    phase: HandoffPhase,
) -> bool {
    record.format_version == 1
        && record.server_instance_id == manifest.server_instance_id
        && record.ownership_epoch == manifest.ownership_epoch
        && record.old_process_epoch == manifest.old_process_epoch
        && record.new_process_epoch == manifest.new_process_epoch
        && record.phase == phase as i32
        && record.state_digest == manifest.state_digest
        && record.journal_sequence > 0
}

#[derive(Clone)]
pub struct DurableHandoffState {
    pub lock_owner: Option<[u8; 16]>,
    pub record: Option<HandoffOwnershipRecord>,
    pub manifest: Option<HandoffManifest>,
}

pub trait HandoffDurability: Send {
    fn acquire_exclusive(&mut self, process_epoch: [u8; 16]) -> Result<(), LifecycleError>;
    fn release_exclusive(&mut self, process_epoch: [u8; 16]) -> Result<(), LifecycleError>;
    fn fsync_manifest(&mut self, manifest: HandoffManifest) -> Result<(), LifecycleError>;
    fn fsync_record(&mut self, record: HandoffOwnershipRecord) -> Result<(), LifecycleError>;
    fn load(&self) -> Result<DurableHandoffState, LifecycleError>;
    fn read_record(&self) -> Option<HandoffOwnershipRecord> {
        self.load().ok()?.record
    }
}

#[derive(Clone, Default)]
pub struct MemoryHandoffDurability {
    state: Arc<Mutex<MemoryDurableState>>,
}
#[derive(Default)]
struct MemoryDurableState {
    owner: Option<[u8; 16]>,
    record: Option<HandoffOwnershipRecord>,
    manifest: Option<HandoffManifest>,
}
impl HandoffDurability for MemoryHandoffDurability {
    fn acquire_exclusive(&mut self, process_epoch: [u8; 16]) -> Result<(), LifecycleError> {
        let mut state = self.state.lock().map_err(|_| LifecycleError::Unavailable)?;
        if state.owner.is_some() && state.owner != Some(process_epoch) {
            return Err(LifecycleError::FailedPrecondition);
        }
        state.owner = Some(process_epoch);
        Ok(())
    }
    fn release_exclusive(&mut self, process_epoch: [u8; 16]) -> Result<(), LifecycleError> {
        let mut state = self.state.lock().map_err(|_| LifecycleError::Unavailable)?;
        if state.owner != Some(process_epoch) {
            return Err(LifecycleError::FailedPrecondition);
        }
        state.owner = None;
        Ok(())
    }
    fn fsync_manifest(&mut self, manifest: HandoffManifest) -> Result<(), LifecycleError> {
        self.state
            .lock()
            .map_err(|_| LifecycleError::Unavailable)?
            .manifest = Some(manifest);
        Ok(())
    }
    fn fsync_record(&mut self, record: HandoffOwnershipRecord) -> Result<(), LifecycleError> {
        let mut state = self.state.lock().map_err(|_| LifecycleError::Unavailable)?;
        if state.record.as_ref().is_some_and(|old| {
            record.journal_sequence <= old.journal_sequence
                || record.ownership_epoch < old.ownership_epoch
        }) {
            return Err(LifecycleError::ProtocolViolation);
        }
        state.record = Some(record);
        Ok(())
    }
    fn load(&self) -> Result<DurableHandoffState, LifecycleError> {
        let state = self.state.lock().map_err(|_| LifecycleError::Unavailable)?;
        Ok(DurableHandoffState {
            lock_owner: state.owner,
            record: state.record.clone(),
            manifest: state.manifest.clone(),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnershipState {
    Owning,
    Prepare,
    Restored,
    Ready,
    Commit,
    Owned,
    Aborted,
    Failed,
}

pub struct ReplacementLifecycle {
    pub logical_server_instance: [u8; 16],
    pub old_process_epoch: [u8; 16],
    pub new_process_epoch: [u8; 16],
    pub ownership_epoch: u64,
    pub state: OwnershipState,
    old_io: bool,
    new_io: bool,
    old_lock: bool,
    new_lock: bool,
    manifest: Option<FrozenManifest>,
    committed: bool,
    journal_sequence: u64,
    durability: Box<dyn HandoffDurability>,
}
impl ReplacementLifecycle {
    pub fn new(
        server: [u8; 16],
        old: [u8; 16],
        new: [u8; 16],
        epoch: u64,
    ) -> Result<Self, LifecycleError> {
        Self::with_durability(server, old, new, epoch, MemoryHandoffDurability::default())
    }
    pub fn with_durability(
        server: [u8; 16],
        old: [u8; 16],
        new: [u8; 16],
        epoch: u64,
        mut durability: impl HandoffDurability + 'static,
    ) -> Result<Self, LifecycleError> {
        if epoch == 0 || old == new {
            return Err(LifecycleError::ProtocolViolation);
        }
        durability.acquire_exclusive(old)?;
        Ok(Self {
            logical_server_instance: server,
            old_process_epoch: old,
            new_process_epoch: new,
            ownership_epoch: epoch,
            state: OwnershipState::Owning,
            old_io: true,
            new_io: false,
            old_lock: true,
            new_lock: false,
            manifest: None,
            committed: false,
            journal_sequence: 0,
            durability: Box::new(durability),
        })
    }
    pub fn recover(
        mut durability: impl HandoffDurability + 'static,
    ) -> Result<Self, LifecycleError> {
        let durable = durability.load()?;
        let record = durable.record.ok_or(LifecycleError::ProtocolViolation)?;
        let manifest =
            FrozenManifest::validate(durable.manifest.ok_or(LifecycleError::ProtocolViolation)?)?;
        let m = manifest.get();
        if record.server_instance_id != m.server_instance_id
            || record.old_process_epoch != m.old_process_epoch
            || record.new_process_epoch != m.new_process_epoch
            || record.ownership_epoch != m.ownership_epoch
            || record.state_digest != m.state_digest
            || record.journal_sequence == 0
        {
            return Err(LifecycleError::ProtocolViolation);
        }
        let old: [u8; 16] = m
            .old_process_epoch
            .as_slice()
            .try_into()
            .map_err(|_| LifecycleError::ProtocolViolation)?;
        let new: [u8; 16] = m
            .new_process_epoch
            .as_slice()
            .try_into()
            .map_err(|_| LifecycleError::ProtocolViolation)?;
        let server: [u8; 16] = m
            .server_instance_id
            .as_slice()
            .try_into()
            .map_err(|_| LifecycleError::ProtocolViolation)?;
        let committed = match HandoffPhase::try_from(record.phase) {
            Ok(
                HandoffPhase::Prepare
                | HandoffPhase::Restored
                | HandoffPhase::Ready
                | HandoffPhase::Aborted,
            ) => false,
            Ok(HandoffPhase::Commit | HandoffPhase::Owned) => true,
            _ => return Err(LifecycleError::ProtocolViolation),
        };
        let expected_owner = if committed { new } else { old };
        if durable.lock_owner != Some(expected_owner) {
            durability.acquire_exclusive(expected_owner)?;
        }
        let journal_sequence = if committed {
            record.journal_sequence
        } else {
            let mut aborted = record.clone();
            aborted.phase = HandoffPhase::Aborted as i32;
            aborted.journal_sequence = aborted
                .journal_sequence
                .checked_add(1)
                .ok_or(LifecycleError::ProtocolViolation)?;
            durability.fsync_record(aborted.clone())?;
            aborted.journal_sequence
        };
        Ok(Self {
            logical_server_instance: server,
            old_process_epoch: old,
            new_process_epoch: new,
            ownership_epoch: m.ownership_epoch,
            state: if committed {
                OwnershipState::Owned
            } else {
                OwnershipState::Aborted
            },
            old_io: !committed,
            new_io: committed,
            old_lock: !committed,
            new_lock: committed,
            manifest: Some(manifest),
            committed,
            journal_sequence,
            durability: Box::new(durability),
        })
    }

    pub fn prepare(&mut self, manifest: FrozenManifest) -> Result<(), LifecycleError> {
        self.require(OwnershipState::Owning)?;
        let m = manifest.get();
        if m.server_instance_id != self.logical_server_instance
            || m.old_process_epoch != self.old_process_epoch
            || m.new_process_epoch != self.new_process_epoch
            || m.ownership_epoch != self.ownership_epoch
        {
            return Err(LifecycleError::ProtocolViolation);
        }
        let record = m
            .ownership_record
            .as_ref()
            .ok_or(LifecycleError::ProtocolViolation)?
            .clone();
        self.journal_sequence = record.journal_sequence;
        self.durability.fsync_manifest(m.clone())?;
        self.durability.fsync_record(record)?;
        self.manifest = Some(manifest);
        self.state = OwnershipState::Prepare;
        Ok(())
    }
    pub fn restored(&mut self) -> Result<(), LifecycleError> {
        self.require(OwnershipState::Prepare)?;
        let record = self.next_record(HandoffPhase::Restored)?;
        self.durability.fsync_record(record)?;
        self.state = OwnershipState::Restored;
        Ok(())
    }
    pub fn ready(&mut self) -> Result<(), LifecycleError> {
        self.require(OwnershipState::Restored)?;
        let record = self.next_record(HandoffPhase::Ready)?;
        self.durability.fsync_record(record)?;
        self.state = OwnershipState::Ready;
        Ok(())
    }
    pub fn commit(&mut self) -> Result<(), LifecycleError> {
        self.require(OwnershipState::Ready)?;
        let record = self.next_record(HandoffPhase::Commit)?;
        self.durability.fsync_record(record)?;
        self.old_io = false;
        self.committed = true;
        self.durability.release_exclusive(self.old_process_epoch)?;
        self.old_lock = false;
        self.state = OwnershipState::Commit;
        Ok(())
    }
    pub fn acquire_committed(
        &mut self,
        process_epoch: [u8; 16],
        ownership_epoch: u64,
    ) -> Result<(), LifecycleError> {
        self.require(OwnershipState::Commit)?;
        let durable = self.durability.read_record();
        let expected_digest = self
            .manifest
            .as_ref()
            .map(|m| m.get().state_digest.as_slice());
        if process_epoch != self.new_process_epoch
            || ownership_epoch != self.ownership_epoch
            || self.old_lock
            || self.old_io
            || durable.as_ref().is_none_or(|record| {
                record.phase != HandoffPhase::Commit as i32
                    || record.new_process_epoch != process_epoch
                    || record.ownership_epoch != ownership_epoch
                    || Some(record.state_digest.as_slice()) != expected_digest
            })
            || self.durability.acquire_exclusive(process_epoch).is_err()
        {
            self.fail_closed();
            return Err(LifecycleError::ProtocolViolation);
        }
        self.new_lock = true;
        self.new_io = true;
        Ok(())
    }
    pub fn owned(&mut self) -> Result<(), LifecycleError> {
        self.require(OwnershipState::Commit)?;
        if !self.new_lock || !self.new_io || self.old_io {
            self.fail_closed();
            return Err(LifecycleError::ProtocolViolation);
        }
        let record = self.next_record(HandoffPhase::Owned)?;
        self.durability.fsync_record(record)?;
        self.state = OwnershipState::Owned;
        Ok(())
    }
    pub fn rollback(&mut self) -> Result<(), LifecycleError> {
        if self.committed {
            self.fail_closed();
            return Err(LifecycleError::ProtocolViolation);
        }
        if !matches!(
            self.state,
            OwnershipState::Prepare | OwnershipState::Restored | OwnershipState::Ready
        ) {
            return Err(LifecycleError::WrongState);
        }
        let record = self.next_record(HandoffPhase::Aborted)?;
        self.durability.fsync_record(record)?;
        self.manifest = None;
        self.old_io = true;
        self.old_lock = true;
        self.new_io = false;
        self.new_lock = false;
        self.state = OwnershipState::Aborted;
        Ok(())
    }
    pub fn crash_recovery(&mut self) {
        if self.committed {
            self.fail_closed();
        } else {
            self.old_io = false;
            self.old_lock = false;
            self.new_io = false;
            self.new_lock = false;
            self.state = OwnershipState::Failed;
        }
    }
    pub fn io_owners(&self) -> usize {
        usize::from(self.old_io) + usize::from(self.new_io)
    }
    pub fn phase(&self) -> HandoffPhase {
        match self.state {
            OwnershipState::Prepare => HandoffPhase::Prepare,
            OwnershipState::Restored => HandoffPhase::Restored,
            OwnershipState::Ready => HandoffPhase::Ready,
            OwnershipState::Commit => HandoffPhase::Commit,
            OwnershipState::Owned => HandoffPhase::Owned,
            OwnershipState::Aborted | OwnershipState::Failed => HandoffPhase::Aborted,
            OwnershipState::Owning => HandoffPhase::Unspecified,
        }
    }
    fn next_record(
        &mut self,
        phase: HandoffPhase,
    ) -> Result<HandoffOwnershipRecord, LifecycleError> {
        let manifest = self.manifest.as_ref().ok_or(LifecycleError::WrongState)?;
        self.journal_sequence = self
            .journal_sequence
            .checked_add(1)
            .ok_or(LifecycleError::ProtocolViolation)?;
        Ok(HandoffOwnershipRecord {
            format_version: 1,
            server_instance_id: self.logical_server_instance.to_vec(),
            ownership_epoch: self.ownership_epoch,
            old_process_epoch: self.old_process_epoch.to_vec(),
            new_process_epoch: self.new_process_epoch.to_vec(),
            phase: phase as i32,
            state_digest: manifest.get().state_digest.clone(),
            journal_sequence: self.journal_sequence,
        })
    }
    fn require(&self, state: OwnershipState) -> Result<(), LifecycleError> {
        if self.state == state {
            Ok(())
        } else {
            Err(LifecycleError::WrongState)
        }
    }
    fn advance(&mut self, from: OwnershipState, to: OwnershipState) -> Result<(), LifecycleError> {
        self.require(from)?;
        self.state = to;
        Ok(())
    }
    fn fail_closed(&mut self) {
        self.old_io = false;
        self.new_io = false;
        if self.old_lock {
            let _ = self.durability.release_exclusive(self.old_process_epoch);
        }
        if self.new_lock {
            let _ = self.durability.release_exclusive(self.new_process_epoch);
        }
        self.old_lock = false;
        self.new_lock = false;
        self.state = OwnershipState::Failed;
    }
}

#[cfg(test)]
mod tests {
    use super::super::attachment::TransportPrincipal;
    use super::super::generated::{Envelope, HandoffAttachmentState, HandoffFd, HandoffFdKind};
    use super::*;

    fn manifest() -> FrozenManifest {
        FrozenManifest::validate(HandoffManifest {
            format_version: 1,
            server_instance_id: vec![1; 16],
            old_process_epoch: vec![2; 16],
            new_process_epoch: vec![3; 16],
            ownership_epoch: 7,
            attachments: vec![HandoffAttachmentState {
                attachment_id: vec![4; 16],
                client_instance_id: vec![5; 16],
                principal: Some(TransportPrincipal::unix(1000).proto()),
                role: Role::FullApp as i32,
                protocol_major: 1,
                protocol_minor: 0,
                next_inbound_message_id: 3,
                next_outbound_message_id: 3,
                capabilities: vec![Capability::StateSubscribe as i32],
                subscriptions: vec![generated::SubscriptionCursor {
                    domain: Domain::Session as i32,
                    revision: 1,
                }],
                presentation: Some(generated::PresentationCursor {
                    baseline_sequence: 1,
                    frame_sequence: 1,
                    dimensions: Some(generated::Dimensions {
                        columns: 80,
                        rows: 24,
                        pixel_width: 0,
                        pixel_height: 0,
                    }),
                }),
                queued_envelopes: vec![generated::QueuedEnvelope {
                    priority: Priority::Control as i32,
                    encoded_envelope: Envelope {
                        protocol_major: 1,
                        protocol_minor: 0,
                        server_instance_id: vec![1; 16],
                        attachment_id: vec![4; 16],
                        message_id: 1,
                        priority: Priority::Control as i32,
                        body: Some(generated::envelope::Body::Ping(generated::Ping {
                            token: 1,
                        })),
                    }
                    .encode_to_vec(),
                }],
                transferable_requests: vec![generated::HandoffRequestState {
                    request: Some(generated::Request {
                        request_id: 2,
                        operation: OperationCode::OperationServerLiveHandoff as i32,
                        deadline_ms: 30_000,
                        idempotency_key: None,
                        arguments: Some(generated::OperationArguments {
                            value: Some(generated::operation_arguments::Value::Api(
                                generated::ApiOperationArguments {
                                    value: Some(
                                        generated::api_operation_arguments::Value::ServerLiveHandoff(
                                            generated::ApiRequestServerLiveHandoffParams::default(),
                                        ),
                                    ),
                                    authority: None,
                                },
                            )),
                        }),
                    }),
                    deadline_remaining_ms: 30_000,
                    committed: false,
                    request_payload_sha256: vec![8; 32],
                }],
                link_fd_index: 1,
                ..Default::default()
            }],
            state_digest: vec![9; 32],
            fds: vec![HandoffFd {
                fd_index: 1,
                kind: HandoffFdKind::LinkSocket as i32,
                owner_id: "attachment".into(),
            }],
            transferable_nonces: vec![generated::TransferableReconnectNonce {
                issue: Some(generated::ReconnectNonceIssue {
                    nonce: vec![7; 32],
                    ttl_ms: 30_000,
                    client_instance_id: vec![5; 16],
                    role: Role::FullApp as i32,
                    session_id: "session".into(),
                    destination_server_lineage: vec![1; 16],
                    target_context_id: "context".into(),
                }),
                issuer_attachment_id: vec![4; 16],
                principal: Some(TransportPrincipal::unix(1000).proto()),
            }],
            ownership_record: Some(HandoffOwnershipRecord {
                format_version: 1,
                server_instance_id: vec![1; 16],
                ownership_epoch: 7,
                old_process_epoch: vec![2; 16],
                new_process_epoch: vec![3; 16],
                phase: HandoffPhase::Prepare as i32,
                state_digest: vec![9; 32],
                journal_sequence: 1,
            }),
        })
        .unwrap()
    }
    #[test]
    fn transferred_request_reuses_full_argument_validation() {
        let mut invalid = manifest().0.as_ref().clone();
        let request = invalid.attachments[0].transferable_requests[0]
            .request
            .as_mut()
            .unwrap();
        request.arguments.as_mut().unwrap().value = Some(
            generated::operation_arguments::Value::Api(generated::ApiOperationArguments {
                value: Some(generated::api_operation_arguments::Value::Ping(
                    generated::ApiRequestPingParams::default(),
                )),
                authority: None,
            }),
        );
        assert!(matches!(
            FrozenManifest::validate(invalid),
            Err(LifecycleError::ProtocolViolation)
        ));
    }

    fn lifecycle() -> ReplacementLifecycle {
        ReplacementLifecycle::new([1; 16], [2; 16], [3; 16], 7).unwrap()
    }

    #[test]
    fn handoff_transition_table_never_has_dual_io_owners() {
        let mut h = lifecycle();
        assert_eq!(h.io_owners(), 1);
        h.prepare(manifest()).unwrap();
        assert_eq!(h.io_owners(), 1);
        h.restored().unwrap();
        h.ready().unwrap();
        assert_eq!(h.io_owners(), 1);
        h.commit().unwrap();
        assert_eq!(h.io_owners(), 0);
        h.acquire_committed([3; 16], 7).unwrap();
        assert_eq!(h.io_owners(), 1);
        h.owned().unwrap();
        assert_eq!(h.state, OwnershipState::Owned);
        assert_eq!(h.phase(), HandoffPhase::Owned);
    }
    #[test]
    fn every_precommit_fault_rolls_back_to_one_old_owner() {
        for fault in 0..3 {
            let mut h = lifecycle();
            h.prepare(manifest()).unwrap();
            if fault > 0 {
                h.restored().unwrap();
            }
            if fault > 1 {
                h.ready().unwrap();
            }
            h.rollback().unwrap();
            assert_eq!(h.state, OwnershipState::Aborted);
            assert_eq!(h.io_owners(), 1);
        }
    }
    #[test]
    fn postcommit_faults_and_wrong_owner_fail_closed() {
        let mut h = lifecycle();
        h.prepare(manifest()).unwrap();
        h.restored().unwrap();
        h.ready().unwrap();
        h.commit().unwrap();
        assert!(h.rollback().is_err());
        assert_eq!(h.io_owners(), 0);
        let mut h = lifecycle();
        h.prepare(manifest()).unwrap();
        h.restored().unwrap();
        h.ready().unwrap();
        h.commit().unwrap();
        assert!(h.acquire_committed([9; 16], 7).is_err());
        assert_eq!(h.io_owners(), 0);
        assert_eq!(h.state, OwnershipState::Failed);
    }
    #[test]
    fn manifest_rejects_unbounded_duplicate_and_mismatched_fd_state() {
        let valid = manifest();
        assert_eq!(valid.get().attachments.len(), 1);
        let mut bad = valid.get().clone();
        bad.attachments[0].attachment_id.pop();
        assert!(FrozenManifest::validate(bad).is_err());
        let mut bad = valid.get().clone();
        bad.fds.clear();
        assert!(FrozenManifest::validate(bad).is_err());
    }
    #[test]
    fn frozen_manifest_rejects_exhaustive_invalid_mutation_table() {
        type Mutation = (&'static str, fn(&mut HandoffManifest));
        let mutations: &[Mutation] = &[
            ("format", |m| m.format_version = 2),
            ("server id", |m| {
                m.server_instance_id.pop();
            }),
            ("old id", |m| {
                m.old_process_epoch.pop();
            }),
            ("new id", |m| {
                m.new_process_epoch.pop();
            }),
            ("same epochs", |m| {
                m.new_process_epoch = m.old_process_epoch.clone()
            }),
            ("epoch", |m| m.ownership_epoch = 0),
            ("digest", |m| {
                m.state_digest.pop();
            }),
            ("attachment aggregate", |m| {
                m.attachments = vec![m.attachments[0].clone(); MAX_CLIENTS + 1]
            }),
            ("attachment id", |m| m.attachments[0].attachment_id.clear()),
            ("client id", |m| m.attachments[0].client_instance_id.clear()),
            ("principal", |m| m.attachments[0].principal = None),
            ("closed role", |m| m.attachments[0].role = 999),
            ("closed capability", |m| {
                m.attachments[0].capabilities.push(999)
            }),
            ("duplicate capability", |m| {
                m.attachments[0].capabilities = vec![Capability::StateSubscribe as i32; 2]
            }),
            ("protocol major", |m| m.attachments[0].protocol_major = 2),
            ("protocol minor", |m| m.attachments[0].protocol_minor = 1),
            ("duplicate attachment", |m| {
                m.attachments.push(m.attachments[0].clone())
            }),
            ("duplicate link fd grant", |m| {
                let mut attachment = m.attachments[0].clone();
                attachment.attachment_id = vec![6; 16];
                attachment.client_instance_id = vec![7; 16];
                m.attachments.push(attachment);
            }),
            ("inbound sequence", |m| {
                m.attachments[0].next_inbound_message_id = 0
            }),
            ("outbound sequence", |m| {
                m.attachments[0].next_outbound_message_id = 0
            }),
            ("decoder bytes", |m| {
                m.attachments[0].decoder_partial_buffer = vec![0; MAX_FRAME_BYTES + 1]
            }),
            ("queue count", |m| {
                m.attachments[0].queued_envelopes =
                    vec![Default::default(); MAX_RELIABLE_MESSAGES + 1]
            }),
            ("queue priority closed", |m| {
                m.attachments[0].queued_envelopes[0].priority = 999
            }),
            ("queue priority stream", |m| {
                m.attachments[0].queued_envelopes[0].priority = Priority::Stream as i32
            }),
            ("queue decode", |m| {
                m.attachments[0].queued_envelopes[0].encoded_envelope = vec![255]
            }),
            ("queue body", |m| {
                let queued = &mut m.attachments[0].queued_envelopes[0];
                let mut envelope = Envelope::decode(queued.encoded_envelope.as_slice()).unwrap();
                envelope.body = None;
                queued.encoded_envelope = envelope.encode_to_vec();
            }),
            ("queue envelope priority", |m| {
                let queued = &mut m.attachments[0].queued_envelopes[0];
                let mut envelope = Envelope::decode(queued.encoded_envelope.as_slice()).unwrap();
                envelope.priority = Priority::ResponseState as i32;
                queued.encoded_envelope = envelope.encode_to_vec();
            }),
            ("queue major", |m| {
                let queued = &mut m.attachments[0].queued_envelopes[0];
                let mut envelope = Envelope::decode(queued.encoded_envelope.as_slice()).unwrap();
                envelope.protocol_major = 2;
                queued.encoded_envelope = envelope.encode_to_vec();
            }),
            ("queue minor", |m| {
                let queued = &mut m.attachments[0].queued_envelopes[0];
                let mut envelope = Envelope::decode(queued.encoded_envelope.as_slice()).unwrap();
                envelope.protocol_minor = 1;
                queued.encoded_envelope = envelope.encode_to_vec();
            }),
            ("queue server", |m| {
                let queued = &mut m.attachments[0].queued_envelopes[0];
                let mut envelope = Envelope::decode(queued.encoded_envelope.as_slice()).unwrap();
                envelope.server_instance_id[0] ^= 1;
                queued.encoded_envelope = envelope.encode_to_vec();
            }),
            ("queue attachment", |m| {
                let queued = &mut m.attachments[0].queued_envelopes[0];
                let mut envelope = Envelope::decode(queued.encoded_envelope.as_slice()).unwrap();
                envelope.attachment_id[0] ^= 1;
                queued.encoded_envelope = envelope.encode_to_vec();
            }),
            ("queue message zero", |m| {
                let queued = &mut m.attachments[0].queued_envelopes[0];
                let mut envelope = Envelope::decode(queued.encoded_envelope.as_slice()).unwrap();
                envelope.message_id = 0;
                queued.encoded_envelope = envelope.encode_to_vec();
            }),
            ("queue message beyond next", |m| {
                let next = m.attachments[0].next_outbound_message_id;
                let queued = &mut m.attachments[0].queued_envelopes[0];
                let mut envelope = Envelope::decode(queued.encoded_envelope.as_slice()).unwrap();
                envelope.message_id = next;
                queued.encoded_envelope = envelope.encode_to_vec();
            }),
            ("subscription count", |m| {
                m.attachments[0].subscriptions = vec![Default::default(); MAX_STREAMS + 1]
            }),
            ("subscription without grant", |m| {
                m.attachments[0].capabilities.clear()
            }),
            ("subscription zero revision", |m| {
                m.attachments[0].subscriptions[0].revision = 0
            }),
            ("subscription closed domain", |m| {
                m.attachments[0].subscriptions[0].domain = 999
            }),
            ("subscription duplicate domain", |m| {
                let cursor = m.attachments[0].subscriptions[0];
                m.attachments[0].subscriptions.push(cursor);
            }),
            ("request count", |m| {
                m.attachments[0].transferable_requests = vec![Default::default(); MAX_REQUESTS + 1]
            }),
            ("request absent", |m| {
                m.attachments[0].transferable_requests[0].request = None
            }),
            ("request id zero", |m| {
                m.attachments[0].transferable_requests[0]
                    .request
                    .as_mut()
                    .unwrap()
                    .request_id = 0
            }),
            ("request duplicate", |m| {
                let request = m.attachments[0].transferable_requests[0].clone();
                m.attachments[0].transferable_requests.push(request)
            }),
            ("request committed", |m| {
                m.attachments[0].transferable_requests[0].committed = true
            }),
            ("request remaining zero", |m| {
                m.attachments[0].transferable_requests[0].deadline_remaining_ms = 0
            }),
            ("request deadline zero", |m| {
                m.attachments[0].transferable_requests[0]
                    .request
                    .as_mut()
                    .unwrap()
                    .deadline_ms = 0
            }),
            ("request remaining beyond deadline", |m| {
                m.attachments[0].transferable_requests[0].deadline_remaining_ms = 30_001
            }),
            ("request operation", |m| {
                m.attachments[0].transferable_requests[0]
                    .request
                    .as_mut()
                    .unwrap()
                    .operation = OperationCode::OperationPing as i32
            }),
            ("request arguments", |m| {
                m.attachments[0].transferable_requests[0]
                    .request
                    .as_mut()
                    .unwrap()
                    .arguments = None
            }),
            ("request digest", |m| {
                m.attachments[0].transferable_requests[0]
                    .request_payload_sha256
                    .pop();
            }),
            ("request id beyond next", |m| {
                let next = m.attachments[0].next_inbound_message_id;
                m.attachments[0].transferable_requests[0]
                    .request
                    .as_mut()
                    .unwrap()
                    .request_id = next
            }),
            ("presentation revision", |m| {
                m.attachments[0].presentation = Some(generated::PresentationCursor {
                    baseline_sequence: 2,
                    frame_sequence: 1,
                    dimensions: Some(generated::Dimensions {
                        columns: 1,
                        rows: 1,
                        pixel_width: 0,
                        pixel_height: 0,
                    }),
                })
            }),
            ("presentation zero baseline", |m| {
                m.attachments[0].presentation = Some(generated::PresentationCursor {
                    baseline_sequence: 0,
                    frame_sequence: 1,
                    dimensions: Some(generated::Dimensions {
                        columns: 1,
                        rows: 1,
                        pixel_width: 0,
                        pixel_height: 0,
                    }),
                })
            }),
            ("presentation missing dimensions", |m| {
                m.attachments[0].presentation = Some(generated::PresentationCursor {
                    baseline_sequence: 1,
                    frame_sequence: 1,
                    dimensions: None,
                })
            }),
            ("presentation zero rows", |m| {
                m.attachments[0].presentation = Some(generated::PresentationCursor {
                    baseline_sequence: 1,
                    frame_sequence: 1,
                    dimensions: Some(generated::Dimensions {
                        columns: 1,
                        rows: 0,
                        pixel_width: 0,
                        pixel_height: 0,
                    }),
                })
            }),
            ("presentation zero columns", |m| {
                m.attachments[0].presentation = Some(generated::PresentationCursor {
                    baseline_sequence: 1,
                    frame_sequence: 1,
                    dimensions: Some(generated::Dimensions {
                        columns: 0,
                        rows: 1,
                        pixel_width: 0,
                        pixel_height: 0,
                    }),
                })
            }),
            ("fd count", |m| m.fds = vec![m.fds[0].clone(); 65]),
            ("fd token duplicate", |m| m.fds.push(m.fds[0].clone())),
            ("fd kind", |m| m.fds[0].kind = 999),
            ("fd owner", |m| m.fds[0].owner_id.clear()),
            ("fd owner length", |m| m.fds[0].owner_id = "x".repeat(4097)),
            ("fd zero index", |m| m.fds[0].fd_index = 0),
            ("fd duplicate owner", |m| {
                let mut fd = m.fds[0].clone();
                fd.fd_index = 2;
                m.fds.push(fd);
            }),
            ("fd link wrong kind", |m| {
                m.fds[0].kind = HandoffFdKind::PtyMaster as i32
            }),
            ("fd missing link", |m| m.fds.clear()),
            ("nonce count", |m| {
                m.transferable_nonces = vec![Default::default(); 65]
            }),
            ("nonce issue absent", |m| {
                m.transferable_nonces[0].issue = None
            }),
            ("nonce issuer", |m| {
                m.transferable_nonces[0].issuer_attachment_id[0] ^= 1
            }),
            ("nonce bytes", |m| {
                m.transferable_nonces[0].issue.as_mut().unwrap().nonce.pop();
            }),
            ("nonce duplicate", |m| {
                m.transferable_nonces.push(m.transferable_nonces[0].clone())
            }),
            ("nonce ttl", |m| {
                m.transferable_nonces[0].issue.as_mut().unwrap().ttl_ms = 1
            }),
            ("nonce client", |m| {
                m.transferable_nonces[0]
                    .issue
                    .as_mut()
                    .unwrap()
                    .client_instance_id[0] ^= 1
            }),
            ("nonce role", |m| {
                m.transferable_nonces[0].issue.as_mut().unwrap().role = Role::Automation as i32
            }),
            ("nonce session", |m| {
                m.transferable_nonces[0]
                    .issue
                    .as_mut()
                    .unwrap()
                    .session_id
                    .clear()
            }),
            ("nonce destination", |m| {
                m.transferable_nonces[0]
                    .issue
                    .as_mut()
                    .unwrap()
                    .destination_server_lineage
                    .clear()
            }),
            ("nonce context", |m| {
                m.transferable_nonces[0]
                    .issue
                    .as_mut()
                    .unwrap()
                    .target_context_id
                    .clear()
            }),
            ("nonce principal", |m| {
                m.transferable_nonces[0].principal = Some(TransportPrincipal::unix(2000).proto())
            }),
            ("ownership absent", |m| m.ownership_record = None),
            ("ownership digest", |m| {
                m.ownership_record.as_mut().unwrap().state_digest[0] ^= 1
            }),
            ("ownership epoch", |m| {
                m.ownership_record.as_mut().unwrap().ownership_epoch += 1
            }),
            ("ownership owner", |m| {
                m.ownership_record.as_mut().unwrap().old_process_epoch[0] ^= 1
            }),
            ("ownership format", |m| {
                m.ownership_record.as_mut().unwrap().format_version = 2
            }),
            ("ownership server", |m| {
                m.ownership_record.as_mut().unwrap().server_instance_id[0] ^= 1
            }),
            ("ownership new owner", |m| {
                m.ownership_record.as_mut().unwrap().new_process_epoch[0] ^= 1
            }),
            ("ownership phase", |m| {
                m.ownership_record.as_mut().unwrap().phase = HandoffPhase::Owned as i32
            }),
            ("ownership sequence", |m| {
                m.ownership_record.as_mut().unwrap().journal_sequence = 0
            }),
        ];
        assert_eq!(mutations.len(), ManifestValidationCode::ALL.len());
        assert_eq!(mutations.len(), FrozenManifest::validation_labels().len());
        let labels: std::collections::HashSet<_> =
            mutations.iter().map(|(label, _)| *label).collect();
        assert_eq!(labels.len(), mutations.len(), "duplicate validation label");
        assert_eq!(
            labels,
            FrozenManifest::validation_labels()
                .iter()
                .copied()
                .collect(),
            "declared labels and mutation labels differ"
        );
        let declared: std::collections::HashSet<_> =
            ManifestValidationCode::ALL.into_iter().collect();
        let exercised: std::collections::HashSet<_> = ManifestValidationCode::ALL
            .iter()
            .copied()
            .zip(mutations)
            .map(|(code, _)| code)
            .collect();
        assert_eq!(
            declared, exercised,
            "declared and exercised validation codes differ"
        );
        assert_eq!(
            declared.len(),
            ManifestValidationCode::ALL.len(),
            "duplicate validation code"
        );
        assert_eq!(FrozenManifest::validation_code(manifest().get()), Ok(()));
        for (expected_code, (expected_label, mutate)) in
            ManifestValidationCode::ALL.iter().copied().zip(mutations)
        {
            let mut bad = manifest().get().clone();
            mutate(&mut bad);
            assert_eq!(
                FrozenManifest::validation_code(&bad),
                Err(expected_code),
                "wrong validation code for mutation labeled {expected_label}"
            );
            assert!(
                matches!(
                    FrozenManifest::validate(bad),
                    Err(LifecycleError::ProtocolViolation)
                ),
                "public boundary changed for mutation labeled {expected_label}"
            );
        }
    }

    #[derive(Clone, Debug, Eq, Hash, PartialEq)]
    enum DurabilityStep {
        LockOld,
        WriteManifest,
        Record(HandoffPhase),
        UnlockOld,
        ReadRecord,
        LockNew,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum FaultSide {
        Before,
        After,
    }

    #[derive(Clone)]
    struct FaultDurability {
        inner: MemoryHandoffDurability,
        control: Arc<Mutex<FaultControl>>,
    }
    #[derive(Default)]
    struct FaultControl {
        fail: Option<(DurabilityStep, FaultSide)>,
        labels: Vec<(DurabilityStep, FaultSide)>,
    }
    impl FaultDurability {
        fn new(inner: MemoryHandoffDurability) -> Self {
            Self {
                inner,
                control: Arc::new(Mutex::new(FaultControl::default())),
            }
        }
        fn arm(&self, step: DurabilityStep, side: FaultSide) {
            self.control.lock().unwrap().fail = Some((step, side));
        }
        fn point(&self, step: DurabilityStep, side: FaultSide) -> Result<(), LifecycleError> {
            let mut control = self.control.lock().unwrap();
            control.labels.push((step.clone(), side));
            if control.fail.as_ref() == Some(&(step, side)) {
                control.fail = None;
                Err(LifecycleError::Unavailable)
            } else {
                Ok(())
            }
        }
    }
    impl HandoffDurability for FaultDurability {
        fn acquire_exclusive(&mut self, epoch: [u8; 16]) -> Result<(), LifecycleError> {
            let step = if epoch == [2; 16] {
                DurabilityStep::LockOld
            } else {
                DurabilityStep::LockNew
            };
            self.point(step.clone(), FaultSide::Before)?;
            self.inner.acquire_exclusive(epoch)?;
            self.point(step, FaultSide::After)
        }
        fn release_exclusive(&mut self, epoch: [u8; 16]) -> Result<(), LifecycleError> {
            self.point(DurabilityStep::UnlockOld, FaultSide::Before)?;
            self.inner.release_exclusive(epoch)?;
            self.point(DurabilityStep::UnlockOld, FaultSide::After)
        }
        fn fsync_manifest(&mut self, manifest: HandoffManifest) -> Result<(), LifecycleError> {
            self.point(DurabilityStep::WriteManifest, FaultSide::Before)?;
            self.inner.fsync_manifest(manifest)?;
            self.point(DurabilityStep::WriteManifest, FaultSide::After)
        }
        fn fsync_record(&mut self, record: HandoffOwnershipRecord) -> Result<(), LifecycleError> {
            let step = DurabilityStep::Record(HandoffPhase::try_from(record.phase).unwrap());
            self.point(step.clone(), FaultSide::Before)?;
            self.inner.fsync_record(record)?;
            self.point(step, FaultSide::After)
        }
        fn load(&self) -> Result<DurableHandoffState, LifecycleError> {
            self.point(DurabilityStep::ReadRecord, FaultSide::Before)?;
            let state = self.inner.load()?;
            self.point(DurabilityStep::ReadRecord, FaultSide::After)?;
            Ok(state)
        }
    }

    fn run_durable_lifecycle(durability: FaultDurability) -> Result<(), LifecycleError> {
        let mut h =
            ReplacementLifecycle::with_durability([1; 16], [2; 16], [3; 16], 7, durability)?;
        h.prepare(manifest())?;
        h.restored()?;
        h.ready()?;
        h.commit()?;
        h.acquire_committed([3; 16], 7)?;
        h.owned()
    }

    #[test]
    fn durability_fault_labels_cover_every_before_after_operation_and_recover_fresh() {
        let expected_steps = [
            DurabilityStep::LockOld,
            DurabilityStep::WriteManifest,
            DurabilityStep::Record(HandoffPhase::Prepare),
            DurabilityStep::Record(HandoffPhase::Restored),
            DurabilityStep::Record(HandoffPhase::Ready),
            DurabilityStep::Record(HandoffPhase::Commit),
            DurabilityStep::UnlockOld,
            DurabilityStep::ReadRecord,
            DurabilityStep::LockNew,
            DurabilityStep::Record(HandoffPhase::Owned),
        ];
        let baseline = FaultDurability::new(MemoryHandoffDurability::default());
        run_durable_lifecycle(baseline.clone()).unwrap();
        let observed: std::collections::HashSet<_> = baseline
            .control
            .lock()
            .unwrap()
            .labels
            .iter()
            .map(|(step, _)| step.clone())
            .collect();
        assert_eq!(
            observed,
            expected_steps.iter().cloned().collect(),
            "new durability operation needs an injected-failure case"
        );

        for step in expected_steps {
            for side in [FaultSide::Before, FaultSide::After] {
                let memory = MemoryHandoffDurability::default();
                let fault = FaultDurability::new(memory.clone());
                fault.arm(step.clone(), side);
                assert!(run_durable_lifecycle(fault).is_err(), "{step:?} {side:?}");
                let recovered = ReplacementLifecycle::recover(memory.clone());
                match recovered {
                    Ok(lifecycle) => assert_eq!(lifecycle.io_owners(), 1, "{step:?} {side:?}"),
                    Err(_) => {
                        let durable = memory.load().unwrap();
                        assert!(
                            durable.record.is_none() || durable.lock_owner.is_some(),
                            "{step:?} {side:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn durability_transition_matrix_fsyncs_monotonic_records() {
        let durability = MemoryHandoffDurability::default();
        let mut h =
            ReplacementLifecycle::with_durability([1; 16], [2; 16], [3; 16], 7, durability.clone())
                .unwrap();
        h.prepare(manifest()).unwrap();
        assert_eq!(
            durability.read_record().unwrap().phase,
            HandoffPhase::Prepare as i32
        );
        h.restored().unwrap();
        h.ready().unwrap();
        h.commit().unwrap();
        assert_eq!(
            durability.read_record().unwrap().phase,
            HandoffPhase::Commit as i32
        );
        h.acquire_committed([3; 16], 7).unwrap();
        h.owned().unwrap();
        let record = durability.read_record().unwrap();
        assert_eq!(record.phase, HandoffPhase::Owned as i32);
        assert_eq!(record.journal_sequence, 5);
        assert_eq!(h.io_owners(), 1);
    }

    #[test]
    fn fresh_lifecycle_recovers_every_persisted_crash_point() {
        for phase in 0..5 {
            let durability = MemoryHandoffDurability::default();
            {
                let mut h = ReplacementLifecycle::with_durability(
                    [1; 16],
                    [2; 16],
                    [3; 16],
                    7,
                    durability.clone(),
                )
                .unwrap();
                h.prepare(manifest()).unwrap();
                if phase > 0 {
                    h.restored().unwrap();
                }
                if phase > 1 {
                    h.ready().unwrap();
                }
                if phase > 2 {
                    h.commit().unwrap();
                }
                if phase > 3 {
                    h.acquire_committed([3; 16], 7).unwrap();
                    h.owned().unwrap();
                }
            }
            let recovered = ReplacementLifecycle::recover(durability.clone()).unwrap();
            if phase > 2 {
                assert_eq!(recovered.state, OwnershipState::Owned);
                assert_eq!(recovered.io_owners(), 1);
                assert_eq!(durability.load().unwrap().lock_owner, Some([3; 16]));
            } else {
                assert_eq!(recovered.state, OwnershipState::Aborted);
                assert_eq!(recovered.io_owners(), 1);
                assert_eq!(durability.load().unwrap().lock_owner, Some([2; 16]));
            }
        }
    }

    #[test]
    fn ambiguous_crash_lock_windows_fail_closed() {
        for (phase, ambiguous_owner) in [
            (HandoffPhase::Prepare, [3; 16]),
            (HandoffPhase::Restored, [3; 16]),
            (HandoffPhase::Ready, [3; 16]),
            (HandoffPhase::Commit, [2; 16]),
            (HandoffPhase::Owned, [2; 16]),
        ] {
            let durability = MemoryHandoffDurability::default();
            let mut h = ReplacementLifecycle::with_durability(
                [1; 16],
                [2; 16],
                [3; 16],
                7,
                durability.clone(),
            )
            .unwrap();
            h.prepare(manifest()).unwrap();
            if phase as i32 >= HandoffPhase::Restored as i32 {
                h.restored().unwrap();
            }
            if phase as i32 >= HandoffPhase::Ready as i32 {
                h.ready().unwrap();
            }
            if phase as i32 >= HandoffPhase::Commit as i32 {
                h.commit().unwrap();
            }
            if phase == HandoffPhase::Owned {
                h.acquire_committed([3; 16], 7).unwrap();
                h.owned().unwrap();
            }
            durability.state.lock().unwrap().owner = Some(ambiguous_owner);
            assert!(
                ReplacementLifecycle::recover(durability.clone()).is_err(),
                "accepted ambiguous {phase:?}"
            );
            assert_eq!(durability.load().unwrap().lock_owner, Some(ambiguous_owner));
        }
    }

    #[test]
    fn corrupt_recovery_fails_closed_without_releasing_lock() {
        let durability = MemoryHandoffDurability::default();
        let mut h =
            ReplacementLifecycle::with_durability([1; 16], [2; 16], [3; 16], 7, durability.clone())
                .unwrap();
        h.prepare(manifest()).unwrap();
        durability
            .state
            .lock()
            .unwrap()
            .record
            .as_mut()
            .unwrap()
            .state_digest[0] ^= 1;
        assert!(ReplacementLifecycle::recover(durability.clone()).is_err());
        assert_eq!(durability.load().unwrap().lock_owner, Some([2; 16]));
    }

    #[test]
    fn platform_matrix_requires_windows_typed_drain_reconnect() {
        assert_ne!(
            PlatformReplacement::WindowsReconnect,
            PlatformReplacement::UnixTransfer
        );
        let ReplacementMode::DrainReconnect(state) = ReplacementMode::windows([2; 16], [3; 16])
        else {
            panic!("Windows must never select descriptor transfer")
        };
        assert_eq!(state.old_process_epoch, [2; 16]);
        assert_eq!(state.new_process_epoch, [3; 16]);
        assert!(state.full_resync_required);
        assert!(!state.fd_transfer_allowed);
    }
}
