//! Transport-independent attachment identity, negotiation, authorization, and cleanup.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Mutex;
use std::time::Duration;

use super::contract::{StreamPurpose, ROLE_CAPABILITIES, ROLE_DOMAINS, STREAMS};
use super::core::{MemoryAttachment, MAX_CLIENTS, MAX_PORTS, MAX_REQUESTS, MAX_STREAMS};
use super::generated::{
    self, AttachmentState, Capability, ClientHello, OperationCode, PresentationEncoding, Role,
    StreamDirection,
};
use super::operation::metadata;
use super::stream::StreamRegistry;

pub const RECONNECT_NONCE_BYTES: usize = 32;
pub const RECONNECT_TTL: Duration = Duration::from_secs(30);
pub const MAX_RECONNECT_NONCES: usize = MAX_CLIENTS * 4;
const MAX_PRODUCT_IDENTITY_FIELD_BYTES: usize = 4_096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LinkPlatform {
    Linux,
    Macos,
    Windows,
    Unsupported,
}

pub(super) const fn current_link_platform() -> LinkPlatform {
    if cfg!(target_os = "linux") {
        LinkPlatform::Linux
    } else if cfg!(target_os = "macos") {
        LinkPlatform::Macos
    } else if cfg!(windows) {
        LinkPlatform::Windows
    } else {
        LinkPlatform::Unsupported
    }
}

fn capability_supported_on_platform(capability: Capability, platform: LinkPlatform) -> bool {
    match platform {
        LinkPlatform::Linux | LinkPlatform::Macos => true,
        LinkPlatform::Windows => !matches!(
            capability,
            Capability::ClipboardReadMedia
                | Capability::ClipboardWriteMedia
                | Capability::ArtifactReceive
                | Capability::UpdateStage
                | Capability::UpdateActivateRequest
        ),
        LinkPlatform::Unsupported => !matches!(
            capability,
            Capability::ClipboardReadText
                | Capability::ClipboardReadMedia
                | Capability::ClipboardWriteText
                | Capability::ClipboardWriteMedia
                | Capability::BrowserOpen
                | Capability::ArtifactReceive
                | Capability::UpdateStage
                | Capability::UpdateActivateRequest
        ),
    }
}

pub(super) fn platform_supported_capabilities(platform: LinkPlatform) -> Vec<i32> {
    available_capabilities(platform, true)
}

pub(super) fn available_capabilities(
    platform: LinkPlatform,
    update_operations_enabled: bool,
) -> Vec<i32> {
    let mut capabilities = ROLE_CAPABILITIES
        .iter()
        .flat_map(|(_, capabilities)| capabilities.iter().copied())
        .filter(|value| {
            Capability::try_from(*value).is_ok_and(|capability| {
                capability_supported_on_platform(capability, platform)
                    && (update_operations_enabled
                        || !matches!(
                            capability,
                            Capability::UpdateStage | Capability::UpdateActivateRequest
                        ))
            })
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    capabilities.sort_unstable();
    capabilities
}

pub(crate) mod principal_verifier_seal {
    pub trait Sealed {}
}

mod carrier_authority {
    use super::{
        generated, principal_verifier_seal, LifecycleError, TransportPrincipal,
        TransportPrincipalKind,
    };

    #[derive(Clone, Debug, Eq, PartialEq)]
    pub struct VerifiedPrincipal(pub(super) TransportPrincipal);

    pub trait PrincipalVerifier: principal_verifier_seal::Sealed {
        fn verify_peer(&self) -> Result<VerifiedPrincipal, LifecycleError>;
    }

    impl VerifiedPrincipal {
        pub(super) fn from_authorized(principal: TransportPrincipal) -> Self {
            Self(principal)
        }

        pub fn proto(&self) -> generated::TransportPrincipal {
            self.0.proto()
        }

        #[cfg(unix)]
        pub(crate) fn from_unix_peer_uid(uid: u64) -> Self {
            Self(TransportPrincipal(TransportPrincipalKind::UnixUid(uid)))
        }

        #[cfg(windows)]
        pub(crate) fn from_windows_peer_sid(
            sid: impl Into<String>,
        ) -> Result<Self, LifecycleError> {
            let sid = sid.into();
            if sid.is_empty() || sid.len() > 184 {
                return Err(LifecycleError::InvalidHello);
            }
            Ok(Self(TransportPrincipal(
                TransportPrincipalKind::WindowsSid(sid),
            )))
        }

        #[cfg(test)]
        pub(crate) fn test_unix(uid: u64) -> Self {
            Self(TransportPrincipal(TransportPrincipalKind::UnixUid(uid)))
        }

        #[cfg(test)]
        pub(crate) fn test_windows(sid: impl Into<String>) -> Result<Self, LifecycleError> {
            let sid = sid.into();
            if sid.is_empty() || sid.len() > 184 {
                return Err(LifecycleError::InvalidHello);
            }
            Ok(Self(TransportPrincipal(
                TransportPrincipalKind::WindowsSid(sid),
            )))
        }
    }
}
#[allow(unused_imports)]
pub use carrier_authority::{PrincipalVerifier, VerifiedPrincipal};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct TransportPrincipal(TransportPrincipalKind);
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum TransportPrincipalKind {
    UnixUid(u64),
    WindowsSid(String),
}
impl TransportPrincipal {
    #[cfg(test)]
    pub(crate) fn unix(uid: u64) -> Self {
        Self(TransportPrincipalKind::UnixUid(uid))
    }
    #[cfg(test)]
    pub(crate) fn windows(sid: impl Into<String>) -> Result<Self, LifecycleError> {
        let sid = sid.into();
        if sid.is_empty() || sid.len() > 184 {
            return Err(LifecycleError::InvalidHello);
        }
        Ok(Self(TransportPrincipalKind::WindowsSid(sid)))
    }
    pub(crate) fn from_proto(
        value: &generated::TransportPrincipal,
    ) -> Result<Self, LifecycleError> {
        use generated::transport_principal::ServerEvidence;
        match (
            &value.server_evidence,
            generated::PrincipalKind::try_from(value.kind),
        ) {
            (Some(ServerEvidence::UnixUid(uid)), Ok(generated::PrincipalKind::UnixUid)) => {
                Ok(Self(TransportPrincipalKind::UnixUid(*uid)))
            }
            (Some(ServerEvidence::WindowsSid(sid)), Ok(generated::PrincipalKind::WindowsSid))
                if !sid.is_empty() && sid.len() <= 184 =>
            {
                Ok(Self(TransportPrincipalKind::WindowsSid(sid.clone())))
            }
            _ => Err(LifecycleError::ReconnectRejected),
        }
    }
    pub fn proto(&self) -> generated::TransportPrincipal {
        use generated::transport_principal::ServerEvidence;
        match &self.0 {
            TransportPrincipalKind::UnixUid(uid) => generated::TransportPrincipal {
                kind: generated::PrincipalKind::UnixUid as i32,
                server_evidence: Some(ServerEvidence::UnixUid(*uid)),
            },
            TransportPrincipalKind::WindowsSid(sid) => generated::TransportPrincipal {
                kind: generated::PrincipalKind::WindowsSid as i32,
                server_evidence: Some(ServerEvidence::WindowsSid(sid.clone())),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LifecycleError {
    WrongState,
    ProtocolViolation,
    InvalidHello,
    UnsupportedVersion,
    PermissionDenied,
    FailedPrecondition,
    Unavailable,
    ReconnectRejected,
    ResourceExhausted,
    SnapshotIncomplete,
    CleanupFailed,
}
impl LifecycleError {
    pub const fn closes(self) -> bool {
        matches!(
            self,
            Self::ProtocolViolation
                | Self::InvalidHello
                | Self::UnsupportedVersion
                | Self::ReconnectRejected
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReconnectCheck {
    NotChecked,
    Passed,
    Failed,
}
impl ReconnectCheck {
    const fn from_bool(value: bool) -> Self {
        if value {
            Self::Passed
        } else {
            Self::Failed
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::NotChecked => "not_checked",
            Self::Passed => "passed",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReconnectBindingLookup {
    InvalidNonceLength,
    StoreUnavailable,
    MissingKey,
    ExpiredRecord,
    Found,
    Provided,
}
impl ReconnectBindingLookup {
    const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidNonceLength => "invalid_nonce_length",
            Self::StoreUnavailable => "store_unavailable",
            Self::MissingKey => "missing_key",
            Self::ExpiredRecord => "expired_record",
            Self::Found => "found",
            Self::Provided => "provided",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReconnectActivation {
    NotAttempted,
    Accepted,
    Rejected(LifecycleError),
}
impl ReconnectActivation {
    const fn as_str(self) -> &'static str {
        match self {
            Self::NotAttempted => "not_attempted",
            Self::Accepted => "accepted",
            Self::Rejected(LifecycleError::WrongState) => "wrong_state",
            Self::Rejected(LifecycleError::ProtocolViolation) => "protocol_violation",
            Self::Rejected(LifecycleError::InvalidHello) => "invalid_hello",
            Self::Rejected(LifecycleError::UnsupportedVersion) => "unsupported_version",
            Self::Rejected(LifecycleError::PermissionDenied) => "permission_denied",
            Self::Rejected(LifecycleError::FailedPrecondition) => "failed_precondition",
            Self::Rejected(LifecycleError::Unavailable) => "unavailable",
            Self::Rejected(LifecycleError::ReconnectRejected) => "reconnect_rejected",
            Self::Rejected(LifecycleError::ResourceExhausted) => "resource_exhausted",
            Self::Rejected(LifecycleError::SnapshotIncomplete) => "snapshot_incomplete",
            Self::Rejected(LifecycleError::CleanupFailed) => "cleanup_failed",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ReconnectAcceptanceEvent {
    binding_lookup: ReconnectBindingLookup,
    provisional: ReconnectCheck,
    identity_match: ReconnectCheck,
    nonce_consumed: ReconnectCheck,
    session_match: ReconnectCheck,
    destination_lineage_match: ReconnectCheck,
    target_context_match: ReconnectCheck,
    activation: ReconnectActivation,
}
impl ReconnectAcceptanceEvent {
    const fn new(binding_lookup: ReconnectBindingLookup) -> Self {
        Self {
            binding_lookup,
            provisional: ReconnectCheck::NotChecked,
            identity_match: ReconnectCheck::NotChecked,
            nonce_consumed: ReconnectCheck::NotChecked,
            session_match: ReconnectCheck::NotChecked,
            destination_lineage_match: ReconnectCheck::NotChecked,
            target_context_match: ReconnectCheck::NotChecked,
            activation: ReconnectActivation::NotAttempted,
        }
    }

    fn log(self) {
        tracing::info!(
            event = "axis_link_reconnect_acceptance",
            binding_lookup = self.binding_lookup.as_str(),
            provisional = self.provisional.as_str(),
            identity_match = self.identity_match.as_str(),
            nonce_consumed = self.nonce_consumed.as_str(),
            session_match = self.session_match.as_str(),
            destination_lineage_match = self.destination_lineage_match.as_str(),
            target_context_match = self.target_context_match.as_str(),
            activation = self.activation.as_str(),
            "Axis Link reconnect acceptance"
        );
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Negotiated {
    pub protocol_major: u32,
    pub protocol_minor: u32,
    pub principal: TransportPrincipal,
    pub client_instance_id: [u8; 16],
    pub product: generated::ProductIdentity,
    pub role: i32,
    pub capabilities: HashSet<i32>,
    pub domains: HashSet<i32>,
    pub presentation_encoding: i32,
    pub limits: generated::LinkLimits,
}

pub trait ResourceOwner {
    fn cancel_request(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
    ) -> Result<(), LifecycleError>;
    fn abort_stream(
        &mut self,
        attachment_id: [u8; 16],
        stream_id: u64,
    ) -> Result<(), LifecycleError>;
    fn unsubscribe(&mut self, attachment_id: [u8; 16], domain: i32) -> Result<(), LifecycleError>;
    fn unmap_port(
        &mut self,
        attachment_id: [u8; 16],
        mapping_id: u64,
    ) -> Result<(), LifecycleError>;
    fn force_cleanup(&mut self, attachment_id: [u8; 16], resource: ForcedCleanup);
}

const MAX_CLEANUP_ATTEMPTS: u8 = 3;
const CLEANUP_RETRY_MS: u64 = 1_000;
const CLEANUP_DEADLINE_MS: u64 = 30_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ForcedCleanup {
    Request(u64),
    Stream(u64),
    Subscription(i32),
    Mapping(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PendingCleanup {
    next_attempt_ms: u64,
    deadline_ms: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CleanupReport {
    pub pending_requests: Vec<u64>,
    pub pending_streams: Vec<u64>,
    pub pending_subscriptions: Vec<i32>,
    pub pending_mappings: Vec<u64>,
    pub attempts: u8,
}
impl CleanupReport {
    pub fn complete(&self) -> bool {
        self.pending_requests.is_empty()
            && self.pending_streams.is_empty()
            && self.pending_subscriptions.is_empty()
            && self.pending_mappings.is_empty()
    }
}

#[derive(Clone, Default, Debug)]
pub struct OwnedResources {
    requests: HashSet<u64>,
    subscriptions: HashSet<i32>,
    mappings: HashSet<u64>,
    cancellations: HashSet<u64>,
    cleaned: bool,
    cleanup_attempts: u8,
}
impl OwnedResources {
    pub fn counts(&self) -> (usize, usize, usize, usize, usize) {
        (
            self.requests.len(),
            0,
            self.subscriptions.len(),
            self.mappings.len(),
            self.cancellations.len(),
        )
    }
    pub fn register_request(&mut self, id: u64) -> bool {
        !self.cleaned && id != 0 && self.requests.len() < MAX_REQUESTS && self.requests.insert(id)
    }
    pub fn complete_request(&mut self, id: u64) -> bool {
        self.requests.remove(&id)
    }
    pub fn register_subscription(&mut self, domain: i32) -> bool {
        !self.cleaned && self.subscriptions.len() < MAX_STREAMS && self.subscriptions.insert(domain)
    }
    pub fn complete_subscription(&mut self, domain: i32) -> bool {
        self.subscriptions.remove(&domain)
    }
    pub fn register_mapping(&mut self, id: u64) -> bool {
        !self.cleaned && id != 0 && self.mappings.len() < MAX_PORTS && self.mappings.insert(id)
    }
    pub fn cleanup_with(
        &mut self,
        streams: &mut StreamRegistry,
        attachment_id: [u8; 16],
        owner: &mut dyn ResourceOwner,
    ) -> CleanupReport {
        if !self.cleaned && self.cleanup_attempts < MAX_CLEANUP_ATTEMPTS {
            self.cleanup_attempts += 1;
            self.requests
                .retain(|id| owner.cancel_request(attachment_id, *id).is_err());
            for stream_id in streams.active_ids() {
                if owner.abort_stream(attachment_id, stream_id).is_ok() {
                    streams.abort_local(stream_id, generated::ErrorCode::Cancelled);
                }
            }
            self.subscriptions
                .retain(|domain| owner.unsubscribe(attachment_id, *domain).is_err());
            self.mappings
                .retain(|id| owner.unmap_port(attachment_id, *id).is_err());
            self.cleaned = self.requests.is_empty()
                && streams.active_count() == 0
                && self.subscriptions.is_empty()
                && self.mappings.is_empty();
            if self.cleaned {
                self.cancellations.clear();
            }
        }
        CleanupReport {
            pending_requests: self.requests.iter().copied().collect(),
            pending_streams: streams.active_ids(),
            pending_subscriptions: self.subscriptions.iter().copied().collect(),
            pending_mappings: self.mappings.iter().copied().collect(),
            attempts: self.cleanup_attempts,
        }
    }
    fn force_cleanup(
        &mut self,
        streams: &mut StreamRegistry,
        attachment_id: [u8; 16],
        owner: &mut dyn ResourceOwner,
    ) -> Vec<ForcedCleanup> {
        let mut forced = Vec::new();
        for stream_id in streams.active_ids() {
            owner.force_cleanup(attachment_id, ForcedCleanup::Stream(stream_id));
            streams.abort_local(stream_id, generated::ErrorCode::Cancelled);
            forced.push(ForcedCleanup::Stream(stream_id));
        }
        for resource in self
            .requests
            .drain()
            .map(ForcedCleanup::Request)
            .chain(self.subscriptions.drain().map(ForcedCleanup::Subscription))
            .chain(self.mappings.drain().map(ForcedCleanup::Mapping))
        {
            owner.force_cleanup(attachment_id, resource.clone());
            forced.push(resource);
        }
        self.cancellations.clear();
        self.cleaned = true;
        forced
    }
}

#[derive(Clone)]
pub struct Attachment {
    pub server_instance_id: [u8; 16],
    pub attachment_id: [u8; 16],
    pub process_epoch: [u8; 16],
    pub state: AttachmentState,
    negotiated: Option<Negotiated>,
    activated: bool,
    activation_count: u8,
    pub resources: OwnedResources,
    pub snapshots: Vec<generated::Snapshot>,
    pub runtime: MemoryAttachment,
    pub streams: StreamRegistry,
}
impl Attachment {
    pub fn new(
        server_instance_id: [u8; 16],
        attachment_id: [u8; 16],
        process_epoch: [u8; 16],
    ) -> Self {
        Self {
            server_instance_id,
            attachment_id,
            process_epoch,
            state: AttachmentState::New,
            negotiated: None,
            activated: false,
            activation_count: 0,
            resources: OwnedResources::default(),
            snapshots: Vec::new(),
            runtime: MemoryAttachment::new(0, server_instance_id, attachment_id),
            streams: StreamRegistry::default(),
        }
    }
    pub fn begin_negotiation(&mut self) -> Result<(), LifecycleError> {
        self.transition(AttachmentState::New, AttachmentState::Negotiating)
    }
    pub fn negotiate(
        &mut self,
        hello: &ClientHello,
        principal: TransportPrincipal,
        limits: generated::LinkLimits,
    ) -> Result<(), LifecycleError> {
        if self.state != AttachmentState::Negotiating || self.negotiated.is_some() {
            return Err(LifecycleError::WrongState);
        }
        let product = hello.product.as_ref().ok_or(LifecycleError::InvalidHello)?;
        if hello.client_instance_id.len() != 16
            || hello.client_instance_id.iter().all(|byte| *byte == 0)
        {
            return Err(LifecycleError::InvalidHello);
        }
        if product.protocol_major_min > 1 || product.protocol_major_max < 1 {
            return Err(LifecycleError::UnsupportedVersion);
        }
        if [
            product.version.as_str(),
            product.build_id.as_str(),
            product.target_triple.as_str(),
            product.channel.as_str(),
        ]
        .iter()
        .any(|value| value.is_empty() || value.len() > MAX_PRODUCT_IDENTITY_FIELD_BYTES)
        {
            return Err(LifecycleError::InvalidHello);
        }
        // Axis Link v1 implements minor 0; protocol_minor_max is an inclusive u32 ceiling.
        let protocol_minor = 0;
        let role =
            Role::try_from(hello.requested_role).map_err(|_| LifecycleError::InvalidHello)?;
        if role == Role::Unspecified {
            return Err(LifecycleError::InvalidHello);
        }
        if hello.presentation_encodings.iter().any(|value| {
            !matches!(
                PresentationEncoding::try_from(*value),
                Ok(PresentationEncoding::SemanticCells | PresentationEncoding::AnsiBytes)
            )
        }) {
            return Err(LifecycleError::InvalidHello);
        }
        let encoding = hello
            .presentation_encodings
            .first()
            .copied()
            .ok_or(LifecycleError::InvalidHello)?;
        let allowed =
            role_values(ROLE_CAPABILITIES, role as i32).ok_or(LifecycleError::PermissionDenied)?;
        if hello.supported_capabilities.iter().any(|value| {
            Capability::try_from(*value).is_err() || *value == Capability::Unspecified as i32
        }) {
            return Err(LifecycleError::InvalidHello);
        }
        let supported: HashSet<i32> = hello.supported_capabilities.iter().copied().collect();
        if supported.len() != hello.supported_capabilities.len() {
            return Err(LifecycleError::InvalidHello);
        }
        let capabilities =
            granted_platform_capabilities(allowed, &supported, current_link_platform());
        let domains = role_values(ROLE_DOMAINS, role as i32)
            .unwrap_or_default()
            .iter()
            .copied()
            .collect();
        self.negotiated = Some(Negotiated {
            protocol_major: 1,
            protocol_minor,
            principal,
            client_instance_id: hello
                .client_instance_id
                .as_slice()
                .try_into()
                .map_err(|_| LifecycleError::InvalidHello)?,
            product: product.clone(),
            role: role as i32,
            capabilities,
            domains,
            presentation_encoding: encoding,
            limits,
        });
        Ok(())
    }
    pub fn finish_negotiation(&mut self, reconnect: bool) -> Result<(), LifecycleError> {
        if self.state != AttachmentState::Negotiating || self.negotiated.is_none() {
            return Err(LifecycleError::WrongState);
        }
        if reconnect {
            self.state = AttachmentState::Provisional;
            Ok(())
        } else {
            self.activate_attachment()
        }
    }
    pub fn activate_attachment(&mut self) -> Result<(), LifecycleError> {
        if self.activated {
            self.close();
            return Err(LifecycleError::ProtocolViolation);
        }
        if !matches!(
            self.state,
            AttachmentState::Negotiating | AttachmentState::Provisional
        ) || self.negotiated.is_none()
        {
            return Err(LifecycleError::WrongState);
        }
        self.activated = true;
        self.activation_count += 1;
        self.state = AttachmentState::Active;
        Ok(())
    }
    pub fn authorize_operation(&self, operation: OperationCode) -> Result<(), LifecycleError> {
        if self.state == AttachmentState::Provisional {
            return Err(LifecycleError::FailedPrecondition);
        }
        if self.state == AttachmentState::Draining {
            return Err(LifecycleError::Unavailable);
        }
        if self.state != AttachmentState::Active {
            return Err(LifecycleError::WrongState);
        }
        let n = self
            .negotiated
            .as_ref()
            .ok_or(LifecycleError::PermissionDenied)?;
        let row = metadata(operation).ok_or(LifecycleError::PermissionDenied)?;
        if row
            .roles
            .contains(&Role::try_from(n.role).unwrap_or(Role::Unspecified))
            && n.capabilities.contains(&(row.capability as i32))
            && n.domains.contains(&(row.domain as i32))
        {
            Ok(())
        } else {
            Err(LifecycleError::PermissionDenied)
        }
    }
    pub fn authorize_stream_admission(&self) -> Result<(), LifecycleError> {
        if self.state == AttachmentState::Active {
            Ok(())
        } else {
            Err(match self.state {
                AttachmentState::Provisional => LifecycleError::FailedPrecondition,
                AttachmentState::Draining => LifecycleError::Unavailable,
                _ => LifecycleError::WrongState,
            })
        }
    }
    pub fn authorize_stream(
        &self,
        purpose: StreamPurpose,
        direction: StreamDirection,
    ) -> Result<(), LifecycleError> {
        self.authorize_stream_admission()?;
        let n = self
            .negotiated
            .as_ref()
            .ok_or(LifecycleError::PermissionDenied)?;
        let row = STREAMS
            .iter()
            .find(|r| r.purpose == purpose && r.direction == direction as i32)
            .ok_or(LifecycleError::PermissionDenied)?;
        if row.roles.contains(&n.role) && n.capabilities.contains(&row.capability) {
            Ok(())
        } else {
            Err(LifecycleError::PermissionDenied)
        }
    }
    pub fn validate_identity(
        &self,
        server: &[u8],
        attachment: &[u8],
    ) -> Result<(), LifecycleError> {
        if server == self.server_instance_id && attachment == self.attachment_id {
            Ok(())
        } else {
            Err(LifecycleError::ProtocolViolation)
        }
    }
    pub fn drain(&mut self) -> Result<(), LifecycleError> {
        self.transition(AttachmentState::Active, AttachmentState::Draining)
    }
    pub fn close(&mut self) {
        self.state = AttachmentState::Closed;
    }
    pub fn negotiated(&self) -> Option<&Negotiated> {
        self.negotiated.as_ref()
    }
    pub fn activation_count(&self) -> u8 {
        self.activation_count
    }
    fn transition(
        &mut self,
        from: AttachmentState,
        to: AttachmentState,
    ) -> Result<(), LifecycleError> {
        if self.state != from {
            return Err(LifecycleError::WrongState);
        }
        self.state = to;
        Ok(())
    }
}
fn role_values<'a>(rows: &'a [(i32, &'a [i32])], role: i32) -> Option<&'a [i32]> {
    rows.iter().find(|r| r.0 == role).map(|r| r.1)
}

fn granted_platform_capabilities(
    allowed: &[i32],
    supported: &HashSet<i32>,
    platform: LinkPlatform,
) -> HashSet<i32> {
    allowed
        .iter()
        .copied()
        .filter(|value| supported.contains(value))
        .filter(|value| {
            Capability::try_from(*value)
                .is_ok_and(|capability| capability_supported_on_platform(capability, platform))
        })
        .collect()
}
pub trait StateProvider {
    /// Installs the revision fence and returns the complete typed initial snapshot.
    fn subscribe_snapshot(
        &mut self,
        domain: generated::Domain,
        after_revision: u64,
    ) -> Result<generated::Snapshot, LifecycleError>;
}
pub trait AxisLinkProvider: ResourceOwner + StateProvider + Send {}
impl<T: ResourceOwner + StateProvider + Send> AxisLinkProvider for T {}

const PRINCIPAL_ROLE_POLICY: &[(generated::PrincipalKind, &[Role])] = &[
    (
        generated::PrincipalKind::UnixUid,
        &[
            Role::FullApp,
            Role::TerminalControl,
            Role::TerminalObserve,
            Role::Automation,
        ],
    ),
    (
        generated::PrincipalKind::WindowsSid,
        &[
            Role::FullApp,
            Role::TerminalControl,
            Role::TerminalObserve,
            Role::Automation,
        ],
    ),
];

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ClientIdentity {
    principal: TransportPrincipal,
    client_instance_id: [u8; 16],
    role: i32,
    session_id: String,
}

pub struct AttachmentManager {
    server_instance_id: [u8; 16],
    process_epoch: [u8; 16],
    logical_session_id: String,
    attachments: HashMap<[u8; 16], Attachment>,
    principals: HashMap<[u8; 16], TransportPrincipal>,
    client_identities: HashMap<ClientIdentity, std::collections::BTreeSet<[u8; 16]>>,
    identity_by_attachment: HashMap<[u8; 16], ClientIdentity>,
    update_operations_enabled: bool,
    provider: Box<dyn AxisLinkProvider>,
    pending_cleanup: HashMap<[u8; 16], PendingCleanup>,
    forced_cleanup: Vec<ForcedCleanup>,
    pub nonces: ReconnectNonces,
}
pub type PeerRegistry = AttachmentManager;
impl AttachmentManager {
    #[cfg(test)]
    pub fn new(
        server_instance_id: [u8; 16],
        process_epoch: [u8; 16],
        provider: impl AxisLinkProvider + 'static,
    ) -> Self {
        Self::new_for_session(
            server_instance_id,
            process_epoch,
            format!("test-{:02x}", server_instance_id[0]),
            provider,
        )
        .expect("valid test session")
    }

    pub fn new_for_session(
        server_instance_id: [u8; 16],
        process_epoch: [u8; 16],
        logical_session_id: String,
        provider: impl AxisLinkProvider + 'static,
    ) -> Result<Self, LifecycleError> {
        if server_instance_id == [0; 16]
            || process_epoch == [0; 16]
            || logical_session_id.is_empty()
            || logical_session_id.len() > 4_096
        {
            return Err(LifecycleError::InvalidHello);
        }
        Ok(Self {
            server_instance_id,
            process_epoch,
            logical_session_id,
            attachments: HashMap::new(),
            principals: HashMap::new(),
            client_identities: HashMap::new(),
            identity_by_attachment: HashMap::new(),
            update_operations_enabled: false,
            provider: Box::new(provider),
            pending_cleanup: HashMap::new(),
            forced_cleanup: Vec::new(),
            nonces: ReconnectNonces::default(),
        })
    }

    pub(super) fn set_update_operations_enabled(
        &mut self,
        enabled: bool,
    ) -> Result<(), LifecycleError> {
        if enabled != self.update_operations_enabled
            && self
                .attachments
                .values()
                .any(|attachment| attachment.negotiated().is_some())
        {
            return Err(LifecycleError::WrongState);
        }
        self.update_operations_enabled = enabled;
        Ok(())
    }

    pub(super) fn update_operations_enabled(&self) -> bool {
        self.update_operations_enabled
    }

    pub fn admit(
        &mut self,
        attachment_id: [u8; 16],
        verified: VerifiedPrincipal,
    ) -> Result<TransportPrincipal, LifecycleError> {
        if attachment_id == [0; 16] {
            return Err(LifecycleError::InvalidHello);
        }
        if self.attachments.len() >= MAX_CLIENTS || self.attachments.contains_key(&attachment_id) {
            return Err(LifecycleError::ResourceExhausted);
        }
        let principal = verified.0;
        self.attachments.insert(
            attachment_id,
            Attachment::new(self.server_instance_id, attachment_id, self.process_epoch),
        );
        self.principals.insert(attachment_id, principal.clone());
        Ok(principal)
    }
    pub fn client_hello(
        &mut self,
        attachment_id: [u8; 16],
        hello: &ClientHello,
        verified: &VerifiedPrincipal,
        limits: generated::LinkLimits,
    ) -> Result<Negotiated, LifecycleError> {
        let principal = verified.0.clone();
        let result = (|| {
            if self.principals.get(&attachment_id) != Some(&principal) {
                return Err(LifecycleError::PermissionDenied);
            }
            let role =
                Role::try_from(hello.requested_role).map_err(|_| LifecycleError::InvalidHello)?;
            let session_id = self.logical_session_id.clone();
            let client_instance_id: [u8; 16] = hello
                .client_instance_id
                .as_slice()
                .try_into()
                .map_err(|_| LifecycleError::InvalidHello)?;
            let identity = ClientIdentity {
                principal: principal.clone(),
                client_instance_id,
                role: role as i32,
                session_id,
            };
            if hello.reconnect.is_none()
                && self
                    .client_identities
                    .get(&identity)
                    .is_some_and(|owners| !owners.is_empty())
            {
                return Err(LifecycleError::FailedPrecondition);
            }
            let attachment = self
                .attachments
                .get_mut(&attachment_id)
                .ok_or(LifecycleError::ProtocolViolation)?;
            attachment.begin_negotiation()?;
            let kind = match &principal.0 {
                TransportPrincipalKind::UnixUid(_) => generated::PrincipalKind::UnixUid,
                TransportPrincipalKind::WindowsSid(_) => generated::PrincipalKind::WindowsSid,
            };
            if !PRINCIPAL_ROLE_POLICY
                .iter()
                .any(|(candidate, roles)| *candidate == kind && roles.contains(&role))
            {
                return Err(LifecycleError::PermissionDenied);
            }
            attachment.negotiate(hello, principal, limits)?;
            if !self.update_operations_enabled {
                let capabilities = &mut attachment
                    .negotiated
                    .as_mut()
                    .ok_or(LifecycleError::ProtocolViolation)?
                    .capabilities;
                capabilities.remove(&(Capability::UpdateStage as i32));
                capabilities.remove(&(Capability::UpdateActivateRequest as i32));
            }
            if hello.reconnect.is_some() {
                attachment.finish_negotiation(true)?;
            }
            let negotiated = attachment
                .negotiated()
                .cloned()
                .ok_or(LifecycleError::ProtocolViolation)?;
            self.client_identities
                .entry(identity.clone())
                .or_default()
                .insert(attachment_id);
            self.identity_by_attachment.insert(attachment_id, identity);
            Ok(negotiated)
        })();
        if result.is_err() {
            self.close(attachment_id);
        }
        result
    }
    pub fn activate_attachment(
        &mut self,
        attachment_id: [u8; 16],
        requested: &[(generated::Domain, u64)],
    ) -> Result<&Attachment, LifecycleError> {
        let result = (|| {
            let attachment = self
                .attachments
                .get_mut(&attachment_id)
                .ok_or(LifecycleError::ProtocolViolation)?;
            if attachment.state == AttachmentState::Active {
                return Err(LifecycleError::ProtocolViolation);
            }
            let negotiated = attachment
                .negotiated
                .as_ref()
                .ok_or(LifecycleError::WrongState)?;
            let can_subscribe = negotiated
                .capabilities
                .contains(&(Capability::StateSubscribe as i32));
            if !requested.is_empty() && !can_subscribe {
                return Err(LifecycleError::PermissionDenied);
            }
            let mut subscriptions = requested.to_vec();
            if subscriptions.is_empty() && can_subscribe {
                subscriptions.extend(negotiated.domains.iter().filter_map(|value| {
                    generated::Domain::try_from(*value)
                        .ok()
                        .map(|domain| (domain, 0))
                }));
            }
            let mut unique = HashSet::new();
            if subscriptions.len() > MAX_STREAMS
                || subscriptions.iter().any(|(domain, _)| {
                    *domain == generated::Domain::Unspecified
                        || !negotiated.domains.contains(&(*domain as i32))
                        || !unique.insert(*domain as i32)
                })
            {
                return Err(LifecycleError::PermissionDenied);
            }
            let mut snapshots = Vec::with_capacity(subscriptions.len());
            for (domain, revision) in subscriptions {
                attachment.resources.register_subscription(domain as i32);
                let snapshot = self.provider.subscribe_snapshot(domain, revision)?;
                if !snapshot.complete
                    || snapshot.revision == 0
                    || snapshot.domain != domain as i32
                    || !snapshot_matches(domain, snapshot.value.as_ref())
                {
                    return Err(LifecycleError::SnapshotIncomplete);
                }
                snapshots.push(snapshot);
            }
            attachment.snapshots = snapshots;
            attachment.activate_attachment()?;
            Ok(())
        })();
        if let Err(error) = result {
            let cleanup = self.close(attachment_id);
            return Err(if cleanup.complete() {
                error
            } else {
                LifecycleError::CleanupFailed
            });
        }
        self.attachments
            .get(&attachment_id)
            .ok_or(LifecycleError::ProtocolViolation)
    }
    pub fn begin_drain(&mut self, attachment_id: [u8; 16]) -> Result<(), LifecycleError> {
        self.attachments
            .get_mut(&attachment_id)
            .ok_or(LifecycleError::ProtocolViolation)?
            .drain()
    }

    #[cfg(test)]
    pub fn drain_for_test(&mut self, attachment_id: [u8; 16]) -> Result<(), LifecycleError> {
        self.begin_drain(attachment_id)
    }

    pub fn authorize_stream_admission(
        &self,
        attachment_id: [u8; 16],
    ) -> Result<(), LifecycleError> {
        self.attachments
            .get(&attachment_id)
            .ok_or(LifecycleError::PermissionDenied)?
            .authorize_stream_admission()
    }
    pub fn authorize_stream(
        &self,
        attachment_id: [u8; 16],
        purpose: StreamPurpose,
        direction: StreamDirection,
    ) -> Result<(), LifecycleError> {
        self.attachments
            .get(&attachment_id)
            .ok_or(LifecycleError::PermissionDenied)?
            .authorize_stream(purpose, direction)
    }
    pub fn revoke_capability(
        &mut self,
        attachment_id: [u8; 16],
        capability: Capability,
    ) -> Result<Vec<(generated::StreamAbort, super::stream::StreamRelease)>, LifecycleError> {
        let attachment = self
            .attachments
            .get_mut(&attachment_id)
            .ok_or(LifecycleError::PermissionDenied)?;
        let negotiated = attachment
            .negotiated
            .as_mut()
            .ok_or(LifecycleError::PermissionDenied)?;
        negotiated.capabilities.remove(&(capability as i32));
        Ok(attachment.streams.abort_matching_capability(capability))
    }
    pub fn authorize_operation(
        &self,
        attachment_id: [u8; 16],
        operation: OperationCode,
    ) -> Result<TransportPrincipal, LifecycleError> {
        let attachment = self
            .attachments
            .get(&attachment_id)
            .ok_or(LifecycleError::PermissionDenied)?;
        attachment.authorize_operation(operation)?;
        attachment
            .negotiated()
            .map(|negotiated| negotiated.principal.clone())
            .ok_or(LifecycleError::PermissionDenied)
    }

    pub fn request_authority(
        &self,
        attachment_id: [u8; 16],
        operation: OperationCode,
    ) -> Result<(VerifiedPrincipal, Negotiated), LifecycleError> {
        self.authorize_operation(attachment_id, operation)?;
        self.negotiated_authority(attachment_id)
    }

    pub(crate) fn negotiated_authority(
        &self,
        attachment_id: [u8; 16],
    ) -> Result<(VerifiedPrincipal, Negotiated), LifecycleError> {
        let negotiated = self
            .attachments
            .get(&attachment_id)
            .and_then(Attachment::negotiated)
            .cloned()
            .ok_or(LifecycleError::PermissionDenied)?;
        Ok((
            VerifiedPrincipal::from_authorized(negotiated.principal.clone()),
            negotiated,
        ))
    }
    pub fn register_request(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
    ) -> Result<(), LifecycleError> {
        self.active_mut(attachment_id)?
            .resources
            .register_request(request_id)
            .then_some(())
            .ok_or(LifecycleError::ResourceExhausted)
    }
    pub fn complete_request(&mut self, attachment_id: [u8; 16], request_id: u64) -> bool {
        self.attachments
            .get_mut(&attachment_id)
            .is_some_and(|attachment| attachment.resources.complete_request(request_id))
    }
    pub fn register_subscription(
        &mut self,
        attachment_id: [u8; 16],
        domain: generated::Domain,
    ) -> Result<(), LifecycleError> {
        let attachment = self.active_mut(attachment_id)?;
        let negotiated = attachment
            .negotiated()
            .ok_or(LifecycleError::PermissionDenied)?;
        if !negotiated
            .capabilities
            .contains(&(Capability::StateSubscribe as i32))
            || !negotiated.domains.contains(&(domain as i32))
            || !attachment.resources.register_subscription(domain as i32)
        {
            return Err(LifecycleError::PermissionDenied);
        }
        Ok(())
    }
    pub fn complete_subscription(
        &mut self,
        attachment_id: [u8; 16],
        domain: generated::Domain,
    ) -> bool {
        self.attachments
            .get_mut(&attachment_id)
            .is_some_and(|attachment| attachment.resources.complete_subscription(domain as i32))
    }
    #[cfg(test)]
    pub fn register_stream(
        &mut self,
        attachment_id: [u8; 16],
        stream_id: u64,
    ) -> Result<(), LifecycleError> {
        let open = generated::StreamOpen {
            stream_id,
            direction: generated::StreamDirection::Bidirectional as i32,
            initial_credit_bytes: super::stream::DEFAULT_STREAM_CREDIT,
            purpose: Some(generated::stream_open::Purpose::PortConnect(
                generated::PortConnectPurpose {
                    listener_id: vec![1; 32],
                    catalog_revision: 1,
                },
            )),
        };
        self.streams_mut(attachment_id)?
            .process(
                super::stream::StreamPeer::Remote,
                super::stream::StreamMessage::Open(open),
                0,
            )
            .map(|_| ())
            .map_err(|_| LifecycleError::ResourceExhausted)
    }

    pub(crate) fn streams(
        &self,
        attachment_id: [u8; 16],
    ) -> Result<&StreamRegistry, LifecycleError> {
        self.attachments
            .get(&attachment_id)
            .map(|attachment| &attachment.streams)
            .ok_or(LifecycleError::PermissionDenied)
    }
    pub(crate) fn streams_mut(
        &mut self,
        attachment_id: [u8; 16],
    ) -> Result<&mut StreamRegistry, LifecycleError> {
        let attachment = self
            .attachments
            .get_mut(&attachment_id)
            .ok_or(LifecycleError::ProtocolViolation)?;
        if matches!(
            attachment.state,
            AttachmentState::Active | AttachmentState::Draining
        ) {
            Ok(&mut attachment.streams)
        } else {
            Err(LifecycleError::FailedPrecondition)
        }
    }

    pub fn register_port(
        &mut self,
        attachment_id: [u8; 16],
        mapping_id: u64,
    ) -> Result<(), LifecycleError> {
        self.active_mut(attachment_id)?
            .resources
            .register_mapping(mapping_id)
            .then_some(())
            .ok_or(LifecycleError::ResourceExhausted)
    }
    pub(crate) fn install_reconnect_binding(
        &self,
        nonce: &[u8],
        ttl_ms: u32,
        now_ms: u64,
        binding: ReconnectBinding,
    ) -> Result<(), LifecycleError> {
        if ttl_ms == 0 || ttl_ms as u128 > RECONNECT_TTL.as_millis() {
            return Err(LifecycleError::ReconnectRejected);
        }
        let nonce: [u8; RECONNECT_NONCE_BYTES] = nonce
            .try_into()
            .map_err(|_| LifecycleError::ReconnectRejected)?;
        if nonce == [0; RECONNECT_NONCE_BYTES] {
            return Err(LifecycleError::ReconnectRejected);
        }
        self.nonces.install(
            ReconnectNonce(nonce),
            now_ms.saturating_add(ttl_ms as u64),
            binding,
        )
    }

    pub(crate) fn accept_registered_reconnect(
        &mut self,
        attachment_id: [u8; 16],
        proof: &generated::ReconnectProof,
        now_ms: u64,
        requested: &[(generated::Domain, u64)],
    ) -> Result<ReconnectBinding, LifecycleError> {
        let lookup = self.nonces.lookup_binding(&proof.nonce, now_ms);
        let binding_lookup = lookup.category();
        let binding = match lookup.into_result() {
            Ok(binding) => binding,
            Err(error) => {
                let mut event = ReconnectAcceptanceEvent::new(binding_lookup);
                self.close(attachment_id);
                event.activation = ReconnectActivation::Rejected(error);
                event.log();
                return Err(error);
            }
        };
        self.accept_reconnect_observed(
            attachment_id,
            proof,
            now_ms,
            &binding,
            requested,
            ReconnectAcceptanceEvent::new(ReconnectBindingLookup::Found),
        )?;
        Ok(binding)
    }

    pub fn accept_reconnect(
        &mut self,
        attachment_id: [u8; 16],
        proof: &generated::ReconnectProof,
        now_ms: u64,
        binding: &ReconnectBinding,
        requested: &[(generated::Domain, u64)],
    ) -> Result<&Attachment, LifecycleError> {
        self.accept_reconnect_observed(
            attachment_id,
            proof,
            now_ms,
            binding,
            requested,
            ReconnectAcceptanceEvent::new(ReconnectBindingLookup::Provided),
        )
    }

    fn accept_reconnect_observed(
        &mut self,
        attachment_id: [u8; 16],
        proof: &generated::ReconnectProof,
        now_ms: u64,
        binding: &ReconnectBinding,
        requested: &[(generated::Domain, u64)],
        mut event: ReconnectAcceptanceEvent,
    ) -> Result<&Attachment, LifecycleError> {
        let provisional = self
            .attachments
            .get(&attachment_id)
            .is_some_and(|attachment| attachment.state == AttachmentState::Provisional);
        event.provisional = ReconnectCheck::from_bool(provisional);
        if !provisional {
            return self.reject_reconnect_observed(
                attachment_id,
                &mut event,
                LifecycleError::ProtocolViolation,
            );
        }

        let identity_matches = self
            .attachments
            .get(&attachment_id)
            .and_then(|attachment| attachment.negotiated())
            .is_some_and(|negotiated| {
                negotiated.principal == binding.principal
                    && negotiated.client_instance_id == binding.client_instance_id
                    && negotiated.role == binding.role
            });
        event.identity_match = ReconnectCheck::from_bool(identity_matches);
        if !identity_matches {
            return self.reject_reconnect_observed(
                attachment_id,
                &mut event,
                LifecycleError::ReconnectRejected,
            );
        }

        let nonce_consumed = self.nonces.consume(&proof.nonce, now_ms, binding).is_ok();
        event.nonce_consumed = ReconnectCheck::from_bool(nonce_consumed);
        if !nonce_consumed {
            return self.reject_reconnect_observed(
                attachment_id,
                &mut event,
                LifecycleError::ReconnectRejected,
            );
        }

        let session_matches = proof.session_id == binding.session_id;
        event.session_match = ReconnectCheck::from_bool(session_matches);
        if !session_matches {
            return self.reject_reconnect_observed(
                attachment_id,
                &mut event,
                LifecycleError::ReconnectRejected,
            );
        }

        let destination_lineage_matches =
            proof.destination_server_lineage == binding.destination_server_lineage;
        event.destination_lineage_match = ReconnectCheck::from_bool(destination_lineage_matches);
        if !destination_lineage_matches {
            return self.reject_reconnect_observed(
                attachment_id,
                &mut event,
                LifecycleError::ReconnectRejected,
            );
        }

        let target_context_matches = proof.target_context_id == binding.target_context_id;
        event.target_context_match = ReconnectCheck::from_bool(target_context_matches);
        if !target_context_matches {
            return self.reject_reconnect_observed(
                attachment_id,
                &mut event,
                LifecycleError::ReconnectRejected,
            );
        }

        match self.activate_attachment(attachment_id, requested) {
            Ok(attachment) => {
                event.activation = ReconnectActivation::Accepted;
                event.log();
                Ok(attachment)
            }
            Err(error) => {
                event.activation = ReconnectActivation::Rejected(error);
                event.log();
                Err(error)
            }
        }
    }

    fn reject_reconnect_observed(
        &mut self,
        attachment_id: [u8; 16],
        event: &mut ReconnectAcceptanceEvent,
        error: LifecycleError,
    ) -> Result<&Attachment, LifecycleError> {
        self.close(attachment_id);
        event.activation = ReconnectActivation::Rejected(error);
        event.log();
        Err(error)
    }
    pub fn reject_reconnect(&mut self, attachment_id: [u8; 16]) -> Result<(), LifecycleError> {
        let provisional = self
            .attachments
            .get(&attachment_id)
            .is_some_and(|a| a.state == AttachmentState::Provisional);
        self.close(attachment_id);
        if provisional {
            Err(LifecycleError::ReconnectRejected)
        } else {
            Err(LifecycleError::WrongState)
        }
    }
    pub fn issue_nonce(
        &self,
        attachment_id: [u8; 16],
        rng: &mut impl RandomSource,
        now_ms: u64,
        binding: ReconnectBinding,
    ) -> Result<OutboundReconnectNonce, LifecycleError> {
        let attachment = self
            .attachments
            .get(&attachment_id)
            .ok_or(LifecycleError::PermissionDenied)?;
        if attachment.state != AttachmentState::Active
            || attachment.negotiated.as_ref().is_none_or(|n| {
                n.principal != binding.principal
                    || n.client_instance_id != binding.client_instance_id
                    || n.role != binding.role
            })
        {
            return Err(LifecycleError::PermissionDenied);
        }
        Ok(OutboundReconnectNonce {
            nonce: self.nonces.issue(rng, now_ms, binding)?,
            encrypted_control_required: true,
        })
    }
    pub fn prepare_windows_reconnect(
        &mut self,
        destination_server_instance_id: [u8; 16],
        session_id: &str,
        target_context_id: &str,
        rng: &mut impl RandomSource,
        now_ms: u64,
    ) -> Result<WindowsReconnectPlan, LifecycleError> {
        self.prepare_windows_reconnect_with_hook(
            destination_server_instance_id,
            session_id,
            target_context_id,
            rng,
            now_ms,
            |_| Ok(()),
        )
    }
    fn prepare_windows_reconnect_with_hook(
        &mut self,
        destination_server_instance_id: [u8; 16],
        session_id: &str,
        target_context_id: &str,
        rng: &mut impl RandomSource,
        now_ms: u64,
        mut step: impl FnMut(WindowsReconnectStep) -> Result<(), LifecycleError>,
    ) -> Result<WindowsReconnectPlan, LifecycleError> {
        step(WindowsReconnectStep::Preflight)?;
        let mut ids: Vec<_> = self.attachments.keys().copied().collect();
        ids.sort_unstable();
        if self.nonces.len().saturating_add(ids.len()) > MAX_RECONNECT_NONCES {
            return Err(LifecycleError::ResourceExhausted);
        }
        let mut bindings = Vec::with_capacity(ids.len());
        for (index, id) in ids.iter().enumerate() {
            step(WindowsReconnectStep::PreflightAttachment(index))?;
            let attachment = self
                .attachments
                .get(id)
                .ok_or(LifecycleError::ProtocolViolation)?;
            if attachment.state != AttachmentState::Active || attachment.negotiated().is_none() {
                return Err(LifecycleError::WrongState);
            }
            let negotiated = attachment
                .negotiated()
                .ok_or(LifecycleError::ProtocolViolation)?;
            bindings.push(ReconnectBinding {
                issuer_attachment_id: *id,
                principal: negotiated.principal.clone(),
                client_instance_id: negotiated.client_instance_id,
                role: negotiated.role,
                session_id: session_id.into(),
                destination_server_lineage: destination_server_instance_id.to_vec(),
                target_context_id: target_context_id.into(),
            });
        }
        step(WindowsReconnectStep::Snapshot)?;
        let attachment_snapshot = self.attachments.clone();
        let nonce_snapshot = self.nonces.snapshot()?;
        let forced_snapshot = self.forced_cleanup.clone();
        let result = (|| {
            // All failure checkpoints run before the first externally visible mutation. This is
            // the transaction preflight that makes every injected failure exactly rollbackable.
            step(WindowsReconnectStep::NonceReserve)?;
            for index in 0..ids.len() {
                step(WindowsReconnectStep::NonceStage(index))?;
                step(WindowsReconnectStep::Drain(index))?;
                for attempt in 0..MAX_CLEANUP_ATTEMPTS {
                    step(WindowsReconnectStep::CleanupAttempt(index, attempt))?;
                }
                step(WindowsReconnectStep::CleanupForce(index))?;
            }
            step(WindowsReconnectStep::PlanCommit)?;

            let mut tickets = Vec::with_capacity(ids.len());
            for (id, binding) in ids.iter().zip(bindings) {
                let nonce = self.nonces.issue(rng, now_ms, binding.clone())?;
                tickets.push(WindowsReconnectTicket {
                    attachment_id: *id,
                    binding,
                    nonce,
                    expires_ms: now_ms.saturating_add(RECONNECT_TTL.as_millis() as u64),
                });
            }
            for id in &ids {
                self.attachments
                    .get_mut(id)
                    .ok_or(LifecycleError::ProtocolViolation)?
                    .drain()?;
            }
            for id in &ids {
                let mut complete = false;
                for _ in 0..MAX_CLEANUP_ATTEMPTS {
                    let attachment = self
                        .attachments
                        .get_mut(id)
                        .ok_or(LifecycleError::ProtocolViolation)?;
                    if attachment
                        .resources
                        .cleanup_with(&mut attachment.streams, *id, self.provider.as_mut())
                        .complete()
                    {
                        complete = true;
                        break;
                    }
                }
                if !complete {
                    let attachment = self
                        .attachments
                        .get_mut(id)
                        .ok_or(LifecycleError::ProtocolViolation)?;
                    self.forced_cleanup
                        .extend(attachment.resources.force_cleanup(
                            &mut attachment.streams,
                            *id,
                            self.provider.as_mut(),
                        ));
                }
            }
            Ok(WindowsReconnectPlan {
                destination_server_instance_id,
                tickets,
            })
        })();
        match result {
            Ok(plan) => {
                for ticket in &plan.tickets {
                    self.nonces.revoke(&ticket.nonce);
                }
                for id in ids {
                    self.remove_attachment(id);
                }
                Ok(plan)
            }
            Err(error) => {
                self.attachments = attachment_snapshot;
                self.nonces.restore(nonce_snapshot)?;
                self.forced_cleanup = forced_snapshot;
                Err(error)
            }
        }
    }
    pub fn install_windows_reconnect_plan(
        &self,
        plan: &WindowsReconnectPlan,
    ) -> Result<(), LifecycleError> {
        if plan.destination_server_instance_id != self.server_instance_id {
            return Err(LifecycleError::ReconnectRejected);
        }
        let mut records = self
            .nonces
            .records
            .lock()
            .map_err(|_| LifecycleError::ReconnectRejected)?;
        let mut attachment_ids = HashSet::with_capacity(plan.tickets.len());
        let mut nonces = HashSet::with_capacity(plan.tickets.len());
        for ticket in &plan.tickets {
            if !attachment_ids.insert(ticket.attachment_id)
                || !nonces.insert(ticket.nonce.0)
                || ticket.nonce.0 == [0; RECONNECT_NONCE_BYTES]
                || records.contains_key(&ticket.nonce.0)
                || ticket.binding.destination_server_lineage != self.server_instance_id
                || ticket.binding.session_id.len() > 4096
                || ticket.binding.target_context_id.len() > 4096
                || Role::try_from(ticket.binding.role).is_err()
            {
                return Err(LifecycleError::ReconnectRejected);
            }
        }
        if plan.tickets.len() > MAX_RECONNECT_NONCES.saturating_sub(records.len()) {
            return Err(LifecycleError::ResourceExhausted);
        }
        records.extend(plan.tickets.iter().map(|ticket| {
            (
                ticket.nonce.0,
                NonceRecord {
                    binding: ticket.binding.clone(),
                    expires_ms: ticket.expires_ms,
                    provenance: NonceProvenance::Transferred,
                },
            )
        }));
        Ok(())
    }
    pub fn accept_windows_reconnect(
        &mut self,
        attachment_id: [u8; 16],
        proof: &generated::ReconnectProof,
        now_ms: u64,
        binding: &ReconnectBinding,
    ) -> Result<&Attachment, LifecycleError> {
        let domains = self
            .attachments
            .get(&attachment_id)
            .and_then(Attachment::negotiated)
            .ok_or(LifecycleError::WrongState)?
            .domains
            .iter()
            .filter_map(|domain| {
                generated::Domain::try_from(*domain)
                    .ok()
                    .map(|domain| (domain, 0))
            })
            .collect::<Vec<_>>();
        self.accept_reconnect(attachment_id, proof, now_ms, binding, &domains)
    }
    pub fn close(&mut self, attachment_id: [u8; 16]) -> CleanupReport {
        self.close_at(attachment_id, 0)
    }
    pub fn close_at(&mut self, attachment_id: [u8; 16], now_ms: u64) -> CleanupReport {
        let Some(attachment) = self.attachments.get_mut(&attachment_id) else {
            return CleanupReport::default();
        };
        attachment.state = AttachmentState::Closed;
        if let Some(identity) = self.identity_by_attachment.remove(&attachment_id) {
            self.nonces
                .invalidate_local_issuer_identity(attachment_id, &identity);
            if let Some(owners) = self.client_identities.get_mut(&identity) {
                owners.remove(&attachment_id);
                if owners.is_empty() {
                    self.client_identities.remove(&identity);
                }
            }
        }
        let report = attachment.resources.cleanup_with(
            &mut attachment.streams,
            attachment_id,
            self.provider.as_mut(),
        );
        if report.complete() {
            self.remove_attachment(attachment_id);
        } else {
            self.pending_cleanup.insert(
                attachment_id,
                PendingCleanup {
                    next_attempt_ms: now_ms.saturating_add(CLEANUP_RETRY_MS),
                    deadline_ms: now_ms.saturating_add(CLEANUP_DEADLINE_MS),
                },
            );
        }
        report
    }
    pub fn tick(&mut self, now_ms: u64) {
        let due: Vec<_> = self
            .pending_cleanup
            .iter()
            .filter(|(_, pending)| now_ms >= pending.next_attempt_ms)
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            let exhausted = self
                .attachments
                .get(&id)
                .is_none_or(|a| a.resources.cleanup_attempts >= MAX_CLEANUP_ATTEMPTS)
                || self
                    .pending_cleanup
                    .get(&id)
                    .is_some_and(|p| now_ms >= p.deadline_ms);
            if exhausted {
                if let Some(attachment) = self.attachments.get_mut(&id) {
                    self.forced_cleanup
                        .extend(attachment.resources.force_cleanup(
                            &mut attachment.streams,
                            id,
                            self.provider.as_mut(),
                        ));
                }
                self.remove_attachment(id);
                continue;
            }
            let report = self.attachments.get_mut(&id).map(|attachment| {
                attachment.resources.cleanup_with(
                    &mut attachment.streams,
                    id,
                    self.provider.as_mut(),
                )
            });
            if report.as_ref().is_none_or(CleanupReport::complete) {
                self.remove_attachment(id);
            } else if report.is_some_and(|report| report.attempts >= MAX_CLEANUP_ATTEMPTS) {
                if let Some(attachment) = self.attachments.get_mut(&id) {
                    self.forced_cleanup
                        .extend(attachment.resources.force_cleanup(
                            &mut attachment.streams,
                            id,
                            self.provider.as_mut(),
                        ));
                }
                self.remove_attachment(id);
            } else if let Some(pending) = self.pending_cleanup.get_mut(&id) {
                pending.next_attempt_ms = now_ms.saturating_add(CLEANUP_RETRY_MS);
            }
        }
    }
    pub fn forced_cleanup(&self) -> &[ForcedCleanup] {
        &self.forced_cleanup
    }
    pub(crate) fn diagnostic_attachment_ids(&self) -> Vec<[u8; 16]> {
        let mut ids: Vec<_> = self.attachments.keys().copied().collect();
        ids.sort_unstable();
        ids
    }
    pub(crate) fn pending_cleanup_count(&self) -> usize {
        self.pending_cleanup.len()
    }
    #[cfg(test)]
    pub(crate) fn inject_cleanup_diagnostics_for_test(
        &mut self,
        attachment_id: [u8; 16],
        pending: bool,
        forced: bool,
    ) {
        if pending {
            self.pending_cleanup.insert(
                attachment_id,
                PendingCleanup {
                    next_attempt_ms: 0,
                    deadline_ms: CLEANUP_DEADLINE_MS,
                },
            );
        }
        if forced {
            self.forced_cleanup.push(ForcedCleanup::Request(u64::MAX));
        }
    }
    #[cfg(test)]
    pub(crate) fn clear_cleanup_diagnostics_for_test(&mut self) {
        self.pending_cleanup.clear();
        self.forced_cleanup.clear();
    }
    pub(crate) fn reconnect_nonce_counts(
        &self,
        now_ms: u64,
    ) -> Result<(usize, usize), LifecycleError> {
        self.nonces.diagnostic_counts(now_ms)
    }
    fn remove_attachment(&mut self, attachment_id: [u8; 16]) {
        self.pending_cleanup.remove(&attachment_id);
        self.principals.remove(&attachment_id);
        if let Some(identity) = self.identity_by_attachment.remove(&attachment_id) {
            if let Some(owners) = self.client_identities.get_mut(&identity) {
                owners.remove(&attachment_id);
                if owners.is_empty() {
                    self.client_identities.remove(&identity);
                }
            }
        }
        self.attachments.remove(&attachment_id);
    }
    pub fn attachment(&self, attachment_id: &[u8; 16]) -> Option<&Attachment> {
        self.attachments.get(attachment_id)
    }

    pub fn verified_principal(&self, attachment_id: &[u8; 16]) -> Option<VerifiedPrincipal> {
        self.principals
            .get(attachment_id)
            .cloned()
            .map(VerifiedPrincipal::from_authorized)
    }

    pub fn identity_peers(&self, attachment_id: &[u8; 16]) -> Vec<[u8; 16]> {
        self.identity_by_attachment
            .get(attachment_id)
            .and_then(|identity| self.client_identities.get(identity))
            .into_iter()
            .flatten()
            .copied()
            .filter(|candidate| candidate != attachment_id)
            .collect()
    }

    pub(crate) fn request_ids(&self, attachment_id: [u8; 16]) -> std::collections::BTreeSet<u64> {
        self.attachments
            .get(&attachment_id)
            .map(|attachment| attachment.resources.requests.iter().copied().collect())
            .unwrap_or_default()
    }

    pub(crate) fn subscription_domains(
        &self,
        attachment_id: [u8; 16],
    ) -> std::collections::BTreeSet<generated::Domain> {
        self.attachments
            .get(&attachment_id)
            .map(|attachment| {
                attachment
                    .resources
                    .subscriptions
                    .iter()
                    .filter_map(|domain| generated::Domain::try_from(*domain).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn process_epoch(&self) -> [u8; 16] {
        self.process_epoch
    }

    pub fn logical_session_id(&self) -> &str {
        &self.logical_session_id
    }

    pub fn has_subscription(&self, attachment_id: [u8; 16], domain: generated::Domain) -> bool {
        self.attachments
            .get(&attachment_id)
            .is_some_and(|attachment| {
                attachment
                    .resources
                    .subscriptions
                    .contains(&(domain as i32))
            })
    }

    pub fn rotate_server_instance(&mut self, server_instance_id: [u8; 16]) {
        self.server_instance_id = server_instance_id;
        self.nonces.clear();
        let attachment_ids: Vec<_> = self.attachments.keys().copied().collect();
        for attachment_id in attachment_ids {
            let (requests, streams, mappings) = {
                let attachment = self
                    .attachments
                    .get_mut(&attachment_id)
                    .expect("collected attachment");
                attachment.server_instance_id = server_instance_id;
                attachment.snapshots.clear();
                attachment.resources.cancellations.clear();
                (
                    attachment.resources.requests.drain().collect::<Vec<_>>(),
                    attachment.streams.active_ids(),
                    attachment.resources.mappings.drain().collect::<Vec<_>>(),
                )
            };
            for request_id in requests {
                if self
                    .provider
                    .cancel_request(attachment_id, request_id)
                    .is_err()
                {
                    self.provider
                        .force_cleanup(attachment_id, ForcedCleanup::Request(request_id));
                }
            }
            for stream_id in streams {
                if self
                    .provider
                    .abort_stream(attachment_id, stream_id)
                    .is_err()
                {
                    self.provider
                        .force_cleanup(attachment_id, ForcedCleanup::Stream(stream_id));
                }
                if let Some(attachment) = self.attachments.get_mut(&attachment_id) {
                    attachment
                        .streams
                        .abort_local(stream_id, generated::ErrorCode::Unavailable);
                }
            }
            for mapping_id in mappings {
                if self.provider.unmap_port(attachment_id, mapping_id).is_err() {
                    self.provider
                        .force_cleanup(attachment_id, ForcedCleanup::Mapping(mapping_id));
                }
            }
        }
    }

    fn active_mut(&mut self, attachment_id: [u8; 16]) -> Result<&mut Attachment, LifecycleError> {
        let attachment = self
            .attachments
            .get_mut(&attachment_id)
            .ok_or(LifecycleError::ProtocolViolation)?;
        if attachment.state == AttachmentState::Active {
            Ok(attachment)
        } else {
            Err(LifecycleError::FailedPrecondition)
        }
    }
}
impl Drop for AttachmentManager {
    fn drop(&mut self) {
        if cfg!(debug_assertions) {
            debug_assert!(
                self.pending_cleanup.is_empty(),
                "AttachmentManager dropped with pending cleanup"
            );
            return;
        }
        let ids: Vec<_> = self.attachments.keys().copied().collect();
        for id in ids {
            if let Some(attachment) = self.attachments.get_mut(&id) {
                self.forced_cleanup
                    .extend(attachment.resources.force_cleanup(
                        &mut attachment.streams,
                        id,
                        self.provider.as_mut(),
                    ));
            }
        }
    }
}

fn snapshot_matches(domain: generated::Domain, value: Option<&generated::snapshot::Value>) -> bool {
    use generated::snapshot::Value;
    matches!(
        (domain, value),
        (generated::Domain::Session, Some(Value::Session(_)))
            | (generated::Domain::Workspaces, Some(Value::Workspaces(_)))
            | (generated::Domain::Tabs, Some(Value::Tabs(_)))
            | (generated::Domain::Panes, Some(Value::Panes(_)))
            | (generated::Domain::Terminals, Some(Value::Terminals(_)))
            | (generated::Domain::Processes, Some(Value::Processes(_)))
            | (generated::Domain::Resources, Some(Value::Resources(_)))
            | (generated::Domain::Lifecycle, Some(Value::Lifecycle(_)))
            | (generated::Domain::Attention, Some(Value::Attention(_)))
            | (generated::Domain::PeerCatalog, Some(Value::PeerCatalog(_)))
            | (
                generated::Domain::UpdateStatus,
                Some(Value::UpdateStatus(_))
            )
            | (generated::Domain::PortCatalog, Some(Value::PortCatalog(_)))
            | (
                generated::Domain::Integrations,
                Some(Value::Integrations(_))
            )
            | (generated::Domain::Plugins, Some(Value::Plugins(_)))
            | (generated::Domain::Agents, Some(Value::Agents(_)))
            | (
                generated::Domain::PresentationEffects,
                Some(Value::PresentationEffects(_))
            )
    )
}

pub struct ServerReplacementAuthority(());
impl ServerReplacementAuthority {
    pub(crate) fn validated() -> Self {
        Self(())
    }
}
impl AttachmentManager {
    pub fn issue_replacement_nonce(
        &self,
        _authority: &ServerReplacementAuthority,
        rng: &mut impl RandomSource,
        now_ms: u64,
        binding: ReconnectBinding,
    ) -> Result<OutboundReconnectNonce, LifecycleError> {
        Ok(OutboundReconnectNonce {
            nonce: self.nonces.issue(rng, now_ms, binding)?,
            encrypted_control_required: true,
        })
    }
}

pub struct OutboundReconnectNonce {
    nonce: ReconnectNonce,
    pub encrypted_control_required: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum WindowsReconnectStep {
    Preflight,
    PreflightAttachment(usize),
    Snapshot,
    NonceReserve,
    NonceStage(usize),
    Drain(usize),
    CleanupAttempt(usize, u8),
    CleanupForce(usize),
    PlanCommit,
}

pub struct WindowsReconnectTicket {
    pub attachment_id: [u8; 16],
    binding: ReconnectBinding,
    nonce: ReconnectNonce,
    expires_ms: u64,
}
pub struct WindowsReconnectPlan {
    pub destination_server_instance_id: [u8; 16],
    tickets: Vec<WindowsReconnectTicket>,
}
impl WindowsReconnectPlan {
    pub fn len(&self) -> usize {
        self.tickets.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tickets.is_empty()
    }
    pub fn encrypted_control_nonce(&self, attachment_id: [u8; 16]) -> Option<[u8; 32]> {
        self.tickets
            .iter()
            .find(|ticket| ticket.attachment_id == attachment_id)
            .map(|ticket| ticket.nonce.expose_for_encrypted_link())
    }
    pub fn binding(&self, attachment_id: [u8; 16]) -> Option<&ReconnectBinding> {
        self.tickets
            .iter()
            .find(|ticket| ticket.attachment_id == attachment_id)
            .map(|ticket| &ticket.binding)
    }
}
impl OutboundReconnectNonce {
    pub fn expose_for_encrypted_control(self) -> [u8; RECONNECT_NONCE_BYTES] {
        self.nonce.expose_for_encrypted_link()
    }
}

pub trait RandomSource {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), LifecycleError>;
}
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ReconnectBinding {
    pub(crate) issuer_attachment_id: [u8; 16],
    pub principal: TransportPrincipal,
    pub client_instance_id: [u8; 16],
    pub role: i32,
    pub session_id: String,
    pub destination_server_lineage: Vec<u8>,
    pub target_context_id: String,
}
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct ReconnectNonce([u8; RECONNECT_NONCE_BYTES]);
impl ReconnectNonce {
    pub fn expose_for_encrypted_link(&self) -> [u8; 32] {
        self.0
    }
}
impl fmt::Debug for ReconnectNonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReconnectNonce([REDACTED])")
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NonceProvenance {
    LocalIssuer,
    Transferred,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct NonceRecord {
    binding: ReconnectBinding,
    expires_ms: u64,
    provenance: NonceProvenance,
}
enum ReconnectNonceLookup {
    InvalidNonceLength,
    StoreUnavailable,
    MissingKey,
    ExpiredRecord,
    Found(ReconnectBinding),
}
impl ReconnectNonceLookup {
    const fn category(&self) -> ReconnectBindingLookup {
        match self {
            Self::InvalidNonceLength => ReconnectBindingLookup::InvalidNonceLength,
            Self::StoreUnavailable => ReconnectBindingLookup::StoreUnavailable,
            Self::MissingKey => ReconnectBindingLookup::MissingKey,
            Self::ExpiredRecord => ReconnectBindingLookup::ExpiredRecord,
            Self::Found(_) => ReconnectBindingLookup::Found,
        }
    }

    fn into_result(self) -> Result<ReconnectBinding, LifecycleError> {
        match self {
            Self::Found(binding) => Ok(binding),
            Self::InvalidNonceLength
            | Self::StoreUnavailable
            | Self::MissingKey
            | Self::ExpiredRecord => Err(LifecycleError::ReconnectRejected),
        }
    }
}

#[derive(Default)]
pub struct ReconnectNonces {
    records: Mutex<HashMap<[u8; 32], NonceRecord>>,
}
impl ReconnectNonces {
    pub fn issue(
        &self,
        rng: &mut impl RandomSource,
        now_ms: u64,
        binding: ReconnectBinding,
    ) -> Result<ReconnectNonce, LifecycleError> {
        let mut nonce = [0; 32];
        rng.fill(&mut nonce)?;
        if nonce == [0; 32] {
            return Err(LifecycleError::ReconnectRejected);
        }
        let mut records = self
            .records
            .lock()
            .map_err(|_| LifecycleError::ReconnectRejected)?;
        if records.len() >= MAX_RECONNECT_NONCES {
            return Err(LifecycleError::ResourceExhausted);
        }
        if records.contains_key(&nonce) {
            return Err(LifecycleError::ReconnectRejected);
        }
        records.insert(
            nonce,
            NonceRecord {
                binding,
                expires_ms: now_ms.saturating_add(RECONNECT_TTL.as_millis() as u64),
                provenance: NonceProvenance::LocalIssuer,
            },
        );
        Ok(ReconnectNonce(nonce))
    }
    fn install(
        &self,
        nonce: ReconnectNonce,
        expires_ms: u64,
        binding: ReconnectBinding,
    ) -> Result<(), LifecycleError> {
        let mut records = self
            .records
            .lock()
            .map_err(|_| LifecycleError::ReconnectRejected)?;
        if records.len() >= MAX_RECONNECT_NONCES || records.contains_key(&nonce.0) {
            return Err(LifecycleError::ReconnectRejected);
        }
        records.insert(
            nonce.0,
            NonceRecord {
                binding,
                expires_ms,
                provenance: NonceProvenance::Transferred,
            },
        );
        Ok(())
    }
    fn lookup_binding(&self, nonce: &[u8], now_ms: u64) -> ReconnectNonceLookup {
        let key: [u8; RECONNECT_NONCE_BYTES] = match nonce.try_into() {
            Ok(key) => key,
            Err(_) => return ReconnectNonceLookup::InvalidNonceLength,
        };
        let records = match self.records.lock() {
            Ok(records) => records,
            Err(_) => return ReconnectNonceLookup::StoreUnavailable,
        };
        let Some(record) = records.get(&key) else {
            return ReconnectNonceLookup::MissingKey;
        };
        if now_ms >= record.expires_ms {
            return ReconnectNonceLookup::ExpiredRecord;
        }
        ReconnectNonceLookup::Found(record.binding.clone())
    }

    pub fn binding(&self, nonce: &[u8], now_ms: u64) -> Result<ReconnectBinding, LifecycleError> {
        self.lookup_binding(nonce, now_ms).into_result()
    }

    pub fn consume(
        &self,
        nonce: &[u8],
        now_ms: u64,
        binding: &ReconnectBinding,
    ) -> Result<(), LifecycleError> {
        let key: [u8; 32] = nonce
            .try_into()
            .map_err(|_| LifecycleError::ReconnectRejected)?;
        let mut records = self
            .records
            .lock()
            .map_err(|_| LifecycleError::ReconnectRejected)?;
        let record = records
            .remove(&key)
            .ok_or(LifecycleError::ReconnectRejected)?;
        if now_ms >= record.expires_ms || &record.binding != binding {
            return Err(LifecycleError::ReconnectRejected);
        }
        Ok(())
    }
    pub fn purge_expired(&self, now_ms: u64) {
        if let Ok(mut records) = self.records.lock() {
            records.retain(|_, r| now_ms < r.expires_ms);
        }
    }
    fn invalidate_local_issuer_identity(
        &self,
        issuer_attachment_id: [u8; 16],
        identity: &ClientIdentity,
    ) {
        if let Ok(mut records) = self.records.lock() {
            records.retain(|_, record| {
                record.provenance != NonceProvenance::LocalIssuer
                    || record.binding.issuer_attachment_id != issuer_attachment_id
                    || record.binding.principal != identity.principal
                    || record.binding.client_instance_id != identity.client_instance_id
                    || record.binding.role != identity.role
                    || record.binding.session_id != identity.session_id
            });
        }
    }
    pub fn invalidate_replacement(&self, destination_server_lineage: &[u8]) {
        if let Ok(mut records) = self.records.lock() {
            records.retain(|_, record| {
                record.binding.destination_server_lineage != destination_server_lineage
            });
        }
    }
    pub fn clear(&self) {
        if let Ok(mut records) = self.records.lock() {
            records.clear();
        }
    }
    fn revoke(&self, nonce: &ReconnectNonce) {
        if let Ok(mut records) = self.records.lock() {
            records.remove(&nonce.0);
        }
    }
    pub fn len(&self) -> usize {
        self.records.lock().map_or(0, |r| r.len())
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn diagnostic_counts(&self, now_ms: u64) -> Result<(usize, usize), LifecycleError> {
        let records = self
            .records
            .lock()
            .map_err(|_| LifecycleError::ReconnectRejected)?;
        Ok((
            records.len(),
            records
                .values()
                .filter(|record| now_ms >= record.expires_ms)
                .count(),
        ))
    }
    fn snapshot(&self) -> Result<HashMap<[u8; 32], NonceRecord>, LifecycleError> {
        self.records
            .lock()
            .map(|records| records.clone())
            .map_err(|_| LifecycleError::ReconnectRejected)
    }
    fn restore(&self, snapshot: HashMap<[u8; 32], NonceRecord>) -> Result<(), LifecycleError> {
        *self
            .records
            .lock()
            .map_err(|_| LifecycleError::ReconnectRejected)? = snapshot;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    struct FakeRng(u8);
    impl RandomSource for FakeRng {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), LifecycleError> {
            for byte in bytes {
                *byte = self.0;
                self.0 = self.0.wrapping_add(1);
            }
            Ok(())
        }
    }
    fn hello(role: Role) -> ClientHello {
        ClientHello {
            product: Some(generated::ProductIdentity {
                version: "1.2.3".into(),
                build_id: "test-build".into(),
                target_triple: "x86_64-unknown-linux-gnu".into(),
                channel: "test".into(),
                protocol_major_min: 1,
                protocol_major_max: 1,
                protocol_minor_max: 0,
            }),
            client_instance_id: vec![7; 16],
            requested_role: role as i32,
            supported_capabilities: (1..=15).collect(),
            presentation_encodings: vec![PresentationEncoding::SemanticCells as i32],
            ..Default::default()
        }
    }
    #[test]
    fn negotiation_retains_product_and_checks_protocol_edges() {
        let negotiate = |hello: &ClientHello| {
            let mut attachment = Attachment::new([1; 16], [2; 16], [3; 16]);
            attachment.begin_negotiation().unwrap();
            attachment.negotiate(
                hello,
                TransportPrincipal::unix(1000),
                generated::LinkLimits::default(),
            )
        };

        let compatible = hello(Role::FullApp);
        assert_eq!(negotiate(&compatible), Ok(()));
        let mut attachment = Attachment::new([1; 16], [2; 16], [3; 16]);
        attachment.begin_negotiation().unwrap();
        attachment
            .negotiate(
                &compatible,
                TransportPrincipal::unix(1000),
                generated::LinkLimits::default(),
            )
            .unwrap();
        assert_eq!(
            attachment.negotiated().unwrap().product,
            compatible.product.unwrap()
        );

        let mut above = hello(Role::FullApp);
        above.product.as_mut().unwrap().protocol_major_min = 2;
        assert_eq!(negotiate(&above), Err(LifecycleError::UnsupportedVersion));
        let mut below = hello(Role::FullApp);
        below.product.as_mut().unwrap().protocol_major_max = 0;
        assert_eq!(negotiate(&below), Err(LifecycleError::UnsupportedVersion));
        let mut newer_minor = hello(Role::FullApp);
        newer_minor.product.as_mut().unwrap().protocol_minor_max = u32::MAX;
        assert_eq!(negotiate(&newer_minor), Ok(()));
        let mut empty = hello(Role::FullApp);
        empty.product.as_mut().unwrap().build_id.clear();
        assert_eq!(negotiate(&empty), Err(LifecycleError::InvalidHello));
    }

    #[test]
    fn role_capability_operation_direction_platform_matrix_is_exact() {
        let platforms = [
            LinkPlatform::Linux,
            LinkPlatform::Macos,
            LinkPlatform::Windows,
            LinkPlatform::Unsupported,
        ];
        let roles = [
            Role::FullApp,
            Role::TerminalControl,
            Role::TerminalObserve,
            Role::Automation,
        ];
        let purposes = [
            StreamPurpose::PortConnect,
            StreamPurpose::ClipboardBlob,
            StreamPurpose::FileObject,
            StreamPurpose::Artifact,
            StreamPurpose::GraphicsBlob,
            StreamPurpose::TerminalInput,
            StreamPurpose::TerminalOutput,
            StreamPurpose::EventFeed,
        ];
        let directions = [
            StreamDirection::Unspecified,
            StreamDirection::Bidirectional,
            StreamDirection::ClientToServer,
            StreamDirection::ServerToClient,
        ];
        let supported = ROLE_CAPABILITIES
            .iter()
            .flat_map(|(_, capabilities)| capabilities.iter().copied())
            .collect::<HashSet<_>>();

        for platform in platforms {
            let platform_supported = platform_supported_capabilities(platform)
                .into_iter()
                .collect::<HashSet<_>>();
            for role in roles {
                let allowed = role_values(ROLE_CAPABILITIES, role as i32).unwrap();
                let granted = granted_platform_capabilities(allowed, &supported, platform);
                assert_eq!(
                    granted,
                    allowed
                        .iter()
                        .copied()
                        .filter(|capability| platform_supported.contains(capability))
                        .collect(),
                    "platform={platform:?} role={role:?}"
                );

                let mut attachment = attachment(role, false);
                attachment.negotiated.as_mut().unwrap().capabilities = granted.clone();
                for operation in super::super::operation::OPERATIONS {
                    let expected = operation.roles.contains(&role)
                        && granted.contains(&(operation.capability as i32))
                        && attachment
                            .negotiated()
                            .unwrap()
                            .domains
                            .contains(&(operation.domain as i32));
                    assert_eq!(
                        attachment.authorize_operation(operation.operation).is_ok(),
                        expected,
                        "platform={platform:?} role={role:?} operation={:?}",
                        operation.operation
                    );
                }
                for purpose in purposes {
                    for direction in directions {
                        let expected = STREAMS.iter().any(|row| {
                            row.purpose == purpose
                                && row.direction == direction as i32
                                && row.roles.contains(&(role as i32))
                                && granted.contains(&row.capability)
                        });
                        assert_eq!(
                            attachment.authorize_stream(purpose, direction).is_ok(),
                            expected,
                            "platform={platform:?} role={role:?} purpose={purpose:?} direction={direction:?}"
                        );
                    }
                }
            }
        }
    }

    fn attachment(role: Role, reconnect: bool) -> Attachment {
        let mut a = Attachment::new([1; 16], [2; 16], [3; 16]);
        a.begin_negotiation().unwrap();
        a.negotiate(
            &hello(role),
            TransportPrincipal::unix(1000),
            generated::LinkLimits::default(),
        )
        .unwrap();
        a.finish_negotiation(reconnect).unwrap();
        a
    }
    fn binding() -> ReconnectBinding {
        ReconnectBinding {
            issuer_attachment_id: [1; 16],
            principal: TransportPrincipal::unix(1000),
            client_instance_id: [7; 16],
            role: Role::FullApp as i32,
            session_id: "s".into(),
            destination_server_lineage: vec![9; 16],
            target_context_id: "ctx".into(),
        }
    }

    #[test]
    fn transition_table_activation_and_cleanup_are_exact() {
        let mut fresh = attachment(Role::FullApp, false);
        assert_eq!(fresh.state, AttachmentState::Active);
        assert_eq!(fresh.activation_count(), 1);
        assert_eq!(
            fresh.activate_attachment(),
            Err(LifecycleError::ProtocolViolation)
        );
        assert_eq!(fresh.state, AttachmentState::Closed);
        assert_eq!(fresh.activation_count(), 1);
        let mut provisional = attachment(Role::FullApp, true);
        assert_eq!(
            provisional.authorize_operation(OperationCode::OperationPing),
            Err(LifecycleError::FailedPrecondition)
        );
        provisional.activate_attachment().unwrap();
        provisional.drain().unwrap();
        assert_eq!(
            provisional.authorize_operation(OperationCode::OperationPing),
            Err(LifecycleError::Unavailable)
        );
        provisional.close();
        provisional.close();
        assert_eq!(provisional.resources.counts(), (0, 0, 0, 0, 0));
        let mut invalid = Attachment::new([1; 16], [2; 16], [3; 16]);
        assert_eq!(
            invalid.activate_attachment(),
            Err(LifecycleError::WrongState)
        );
        invalid.begin_negotiation().unwrap();
        assert_eq!(invalid.begin_negotiation(), Err(LifecycleError::WrongState));
    }

    #[test]
    fn hello_is_validated_and_frozen_from_transport_evidence() {
        for mutate in 0..5 {
            let mut h = hello(Role::FullApp);
            match mutate {
                0 => {
                    h.client_instance_id.pop();
                }
                1 => h.product = None,
                2 => h.requested_role = 0,
                3 => h.presentation_encodings.clear(),
                _ => h.product.as_mut().unwrap().protocol_major_min = 2,
            };
            let mut a = Attachment::new([1; 16], [2; 16], [3; 16]);
            a.begin_negotiation().unwrap();
            assert!(a
                .negotiate(
                    &h,
                    TransportPrincipal::unix(42),
                    generated::LinkLimits::default()
                )
                .is_err());
        }
        let mut a = attachment(Role::FullApp, false);
        assert_eq!(
            a.negotiated().unwrap().principal,
            TransportPrincipal::unix(1000)
        );
        assert!(a
            .negotiate(
                &hello(Role::Automation),
                TransportPrincipal::unix(0),
                generated::LinkLimits::default()
            )
            .is_err());
        assert!(a.validate_identity(&[8; 16], &[2; 16]).is_err());
    }

    #[test]
    fn compiled_grants_match_ratified_contract() {
        let contract: serde_json::Value =
            serde_json::from_str(include_str!("../../../proto/axis_link_v1_contract.json"))
                .unwrap();
        let operations = contract["operations"].as_array().unwrap();
        assert_eq!(super::super::contract::OPERATIONS.len(), operations.len());
        for (row, json) in super::super::contract::OPERATIONS.iter().zip(operations) {
            assert_eq!(
                OperationCode::try_from(row.operation)
                    .unwrap()
                    .as_str_name(),
                json["name"]
            );
            assert_eq!(
                Capability::try_from(row.capability).unwrap().as_str_name(),
                json["capability"]
            );
            assert_eq!(
                generated::Domain::try_from(row.domain)
                    .unwrap()
                    .as_str_name(),
                json["domain"]
            );
            let roles = json["roles"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                row.roles
                    .iter()
                    .map(|r| Role::try_from(*r).unwrap().as_str_name())
                    .collect::<Vec<_>>(),
                roles
            );
        }
        assert_eq!(
            STREAMS.len(),
            contract["stream_authorization"].as_array().unwrap().len()
        );
        for (role, values) in ROLE_CAPABILITIES {
            let name = Role::try_from(*role).unwrap().as_str_name();
            assert_eq!(
                values
                    .iter()
                    .map(|v| Capability::try_from(*v).unwrap().as_str_name())
                    .collect::<Vec<_>>(),
                contract["roles"][name]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap())
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn generated_contract_authorizes_every_operation_and_stream_conjunctively() {
        for role in [
            Role::FullApp,
            Role::TerminalControl,
            Role::TerminalObserve,
            Role::Automation,
        ] {
            let mut a = attachment(role, false);
            for row in super::super::operation::OPERATIONS {
                let allowed = row.roles.contains(&role)
                    && a.negotiated()
                        .unwrap()
                        .capabilities
                        .contains(&(row.capability as i32))
                    && a.negotiated()
                        .unwrap()
                        .domains
                        .contains(&(row.domain as i32));
                assert_eq!(
                    a.authorize_operation(row.operation).is_ok(),
                    allowed,
                    "role={role:?} operation={:?}",
                    row.operation
                );
            }
            for row in STREAMS {
                let allowed = row.roles.contains(&(role as i32))
                    && a.negotiated()
                        .unwrap()
                        .capabilities
                        .contains(&row.capability);
                assert_eq!(
                    a.authorize_stream(
                        row.purpose,
                        StreamDirection::try_from(row.direction).unwrap()
                    )
                    .is_ok(),
                    allowed
                );
            }
            if let Some(n) = a.negotiated.as_mut() {
                n.capabilities.clear();
            }
            assert!(a.authorize_operation(OperationCode::OperationPing).is_err());
        }
    }

    #[test]
    fn port_operation_and_attachment_authorization_matrix_is_exact() {
        use super::super::operation::{metadata, MutationPolicy};

        let queries = [
            OperationCode::OperationPortList,
            OperationCode::OperationPortMappings,
        ];
        let mutations = [
            OperationCode::OperationPortPublish,
            OperationCode::OperationPortUnpublish,
        ];

        for role in [Role::Automation, Role::FullApp] {
            let mut attachment = attachment(role, false);
            for operation in queries {
                assert_eq!(
                    metadata(operation).unwrap().mutation,
                    MutationPolicy::Forbidden
                );
                assert!(attachment.authorize_operation(operation).is_ok());
            }
            for operation in mutations {
                assert_eq!(
                    metadata(operation).unwrap().mutation,
                    MutationPolicy::Required
                );
                assert!(attachment.authorize_operation(operation).is_ok());
            }

            attachment
                .negotiated
                .as_mut()
                .unwrap()
                .capabilities
                .remove(&(Capability::RuntimeQuery as i32));
            for operation in queries {
                assert_eq!(
                    attachment.authorize_operation(operation),
                    Err(LifecycleError::PermissionDenied)
                );
            }
            attachment
                .negotiated
                .as_mut()
                .unwrap()
                .capabilities
                .remove(&(Capability::RuntimeMutate as i32));
            for operation in mutations {
                assert_eq!(
                    attachment.authorize_operation(operation),
                    Err(LifecycleError::PermissionDenied)
                );
            }
        }

        for role in [Role::TerminalControl, Role::TerminalObserve] {
            let mut attachment = attachment(role, false);
            let negotiated = attachment.negotiated.as_mut().unwrap();
            negotiated.capabilities.extend([
                Capability::RuntimeQuery as i32,
                Capability::RuntimeMutate as i32,
            ]);
            for operation in queries.into_iter().chain(mutations) {
                assert_eq!(
                    attachment.authorize_operation(operation),
                    Err(LifecycleError::PermissionDenied)
                );
            }
        }

        let mut automation = attachment(Role::Automation, false);
        automation
            .negotiated
            .as_mut()
            .unwrap()
            .capabilities
            .insert(Capability::PortMapLoopback as i32);
        assert_eq!(
            automation.authorize_stream(StreamPurpose::PortConnect, StreamDirection::Bidirectional),
            Err(LifecycleError::PermissionDenied)
        );
        let full_app = attachment(Role::FullApp, false);
        assert!(full_app
            .authorize_stream(StreamPurpose::PortConnect, StreamDirection::Bidirectional)
            .is_ok());

        let provider = Provider::default();
        let manager = AttachmentManager::new([1; 16], [3; 16], provider);
        assert_eq!(
            manager.authorize_operation([9; 16], OperationCode::OperationPortList),
            Err(LifecycleError::PermissionDenied)
        );
    }

    #[derive(Clone, Default)]
    struct Provider(Arc<Mutex<Vec<String>>>);
    impl ResourceOwner for Provider {
        fn cancel_request(&mut self, _: [u8; 16], id: u64) -> Result<(), LifecycleError> {
            self.0.lock().unwrap().push(format!("cancel:{id}"));
            Ok(())
        }
        fn abort_stream(&mut self, _: [u8; 16], id: u64) -> Result<(), LifecycleError> {
            self.0.lock().unwrap().push(format!("abort:{id}"));
            Ok(())
        }
        fn unsubscribe(&mut self, _: [u8; 16], domain: i32) -> Result<(), LifecycleError> {
            self.0.lock().unwrap().push(format!("unsubscribe:{domain}"));
            Ok(())
        }
        fn unmap_port(&mut self, _: [u8; 16], id: u64) -> Result<(), LifecycleError> {
            self.0.lock().unwrap().push(format!("unmap:{id}"));
            Ok(())
        }
        fn force_cleanup(&mut self, _: [u8; 16], resource: ForcedCleanup) {
            self.0.lock().unwrap().push(format!("force:{resource:?}"));
        }
    }
    impl StateProvider for Provider {
        fn subscribe_snapshot(
            &mut self,
            domain: generated::Domain,
            _: u64,
        ) -> Result<generated::Snapshot, LifecycleError> {
            self.0
                .lock()
                .unwrap()
                .push(format!("subscribe:{}", domain as i32));
            use generated::snapshot::Value;
            let value = match domain {
                generated::Domain::Session => Value::Session(Default::default()),
                generated::Domain::Workspaces => Value::Workspaces(Default::default()),
                generated::Domain::Tabs => Value::Tabs(Default::default()),
                generated::Domain::Panes => Value::Panes(Default::default()),
                generated::Domain::Terminals => Value::Terminals(Default::default()),
                generated::Domain::Processes => Value::Processes(Default::default()),
                generated::Domain::Resources => Value::Resources(Default::default()),
                generated::Domain::Lifecycle => Value::Lifecycle(Default::default()),
                generated::Domain::Attention => Value::Attention(Default::default()),
                generated::Domain::PeerCatalog => Value::PeerCatalog(Default::default()),
                generated::Domain::UpdateStatus => Value::UpdateStatus(Default::default()),
                generated::Domain::PortCatalog => Value::PortCatalog(Default::default()),
                generated::Domain::Integrations => Value::Integrations(Default::default()),
                generated::Domain::Plugins => Value::Plugins(Default::default()),
                generated::Domain::Agents => Value::Agents(Default::default()),
                generated::Domain::PresentationEffects => {
                    Value::PresentationEffects(Default::default())
                }
                generated::Domain::Unspecified => return Err(LifecycleError::PermissionDenied),
            };
            Ok(generated::Snapshot {
                domain: domain as i32,
                revision: 1,
                complete: true,
                value: Some(value),
            })
        }
    }

    fn manager(reconnect: bool) -> (AttachmentManager, Provider, [u8; 16]) {
        let provider = Provider::default();
        let mut manager = AttachmentManager::new([1; 16], [3; 16], provider.clone());
        let id = [2; 16];
        let evidence = VerifiedPrincipal::test_unix(1000);
        manager.admit(id, evidence.clone()).unwrap();
        let mut hello = hello(Role::FullApp);
        if reconnect {
            hello.reconnect = Some(Default::default());
        }
        manager
            .client_hello(id, &hello, &evidence, Default::default())
            .unwrap();
        (manager, provider, id)
    }

    #[test]
    fn duplicate_client_identity_is_rejected_until_owner_closes() {
        let (mut manager, _, owner) = manager(false);
        let duplicate = [9; 16];
        let evidence = VerifiedPrincipal::test_unix(1000);
        manager.admit(duplicate, evidence.clone()).unwrap();
        assert_eq!(
            manager.client_hello(
                duplicate,
                &hello(Role::FullApp),
                &evidence,
                Default::default(),
            ),
            Err(LifecycleError::FailedPrecondition)
        );
        assert!(manager.attachment(&duplicate).is_none());
        assert!(manager.close(owner).complete());
        manager.admit(duplicate, evidence.clone()).unwrap();
        assert!(manager
            .client_hello(
                duplicate,
                &hello(Role::FullApp),
                &evidence,
                Default::default(),
            )
            .is_ok());
        assert!(manager.close(duplicate).complete());
    }

    #[test]
    fn link_automation_subscription_parity_disconnect_cleanup_unsubscribes_once() {
        let (mut manager, provider, id) = manager(false);
        assert_eq!(
            manager.attachment(&id).unwrap().state,
            AttachmentState::Negotiating
        );
        manager
            .activate_attachment(id, &[(generated::Domain::Session, 0)])
            .unwrap();
        manager.register_request(id, 1).unwrap();
        manager.register_stream(id, 2).unwrap();
        manager.register_port(id, 3).unwrap();
        assert_eq!(manager.attachment(&id).unwrap().activation_count(), 1);
        assert_eq!(
            manager.activate_attachment(id, &[]).err(),
            Some(LifecycleError::ProtocolViolation)
        );
        assert!(manager.attachment(&id).is_none());
        let events = provider.0.lock().unwrap().clone();
        assert_eq!(
            events,
            [
                "subscribe:1",
                "cancel:1",
                "abort:2",
                "unsubscribe:1",
                "unmap:3"
            ]
        );
        manager.close(id);
        assert_eq!(provider.0.lock().unwrap().as_slice(), events);
    }

    #[test]
    fn negotiation_and_reconnect_failure_matrix_closes_and_revokes() {
        for failure in 0..4 {
            let provider = Provider::default();
            let mut manager = AttachmentManager::new([1; 16], [3; 16], provider);
            let id = [failure + 1; 16];
            let evidence = VerifiedPrincipal::test_unix(1000);
            manager.admit(id, evidence.clone()).unwrap();
            let mut hello = hello(Role::FullApp);
            match failure {
                0 => hello.product.as_mut().unwrap().protocol_major_min = 2,
                1 => hello.supported_capabilities.push(999),
                2 => hello.presentation_encodings.push(999),
                _ => hello.requested_role = 999,
            }
            assert!(manager
                .client_hello(id, &hello, &evidence, Default::default())
                .is_err());
            assert!(manager.attachment(&id).is_none());
        }
        let (mut manager, _, id) = manager(true);
        assert_eq!(
            manager.attachment(&id).unwrap().state,
            AttachmentState::Provisional
        );
        assert_eq!(
            manager.reject_reconnect(id),
            Err(LifecycleError::ReconnectRejected)
        );
        assert!(manager.attachment(&id).is_none());
    }

    #[test]
    fn provisional_reconnect_consumes_once_then_runs_canonical_activation() {
        let (mut manager, _, source) = manager(false);
        manager
            .activate_attachment(source, &[(generated::Domain::Session, 0)])
            .unwrap();
        let binding = binding();
        let nonce = manager
            .issue_nonce(source, &mut FakeRng(1), 0, binding.clone())
            .unwrap()
            .expose_for_encrypted_control();
        let target = [8; 16];
        let evidence = VerifiedPrincipal::test_unix(1000);
        manager.admit(target, evidence.clone()).unwrap();
        let mut reconnect = hello(Role::FullApp);
        reconnect.reconnect = Some(Default::default());
        manager
            .client_hello(target, &reconnect, &evidence, Default::default())
            .unwrap();
        let proof = generated::ReconnectProof {
            nonce: nonce.to_vec(),
            session_id: binding.session_id.clone(),
            destination_server_lineage: binding.destination_server_lineage.clone(),
            target_context_id: binding.target_context_id.clone(),
        };
        let attachment = manager
            .accept_reconnect(
                target,
                &proof,
                1,
                &binding,
                &[(generated::Domain::Session, 0)],
            )
            .unwrap();
        assert_eq!(attachment.state, AttachmentState::Active);
        assert_eq!(attachment.activation_count(), 1);
        assert_eq!(
            manager
                .accept_reconnect(target, &proof, 1, &binding, &[])
                .err(),
            Some(LifecycleError::ProtocolViolation)
        );
        assert!(manager.attachment(&target).is_none());
    }

    #[test]
    fn reconnect_identity_mismatch_preserves_nonce_until_successful_single_use() {
        let (mut manager, _, source) = manager(false);
        manager.activate_attachment(source, &[]).unwrap();
        let binding = binding();
        let nonce = manager
            .issue_nonce(source, &mut FakeRng(1), 0, binding.clone())
            .unwrap()
            .expose_for_encrypted_control();
        let proof = generated::ReconnectProof {
            nonce: nonce.to_vec(),
            session_id: binding.session_id.clone(),
            destination_server_lineage: binding.destination_server_lineage.clone(),
            target_context_id: binding.target_context_id.clone(),
        };
        let provisional = |manager: &mut AttachmentManager,
                           id: [u8; 16],
                           evidence: VerifiedPrincipal,
                           client_instance_id: [u8; 16]| {
            manager.admit(id, evidence.clone()).unwrap();
            let mut hello = hello(Role::FullApp);
            hello.client_instance_id = client_instance_id.to_vec();
            hello.reconnect = Some(Default::default());
            manager
                .client_hello(id, &hello, &evidence, Default::default())
                .unwrap();
        };

        let mismatch = [9; 16];
        provisional(
            &mut manager,
            mismatch,
            VerifiedPrincipal::test_unix(2000),
            [8; 16],
        );
        assert_eq!(
            manager
                .accept_reconnect(mismatch, &proof, 1, &binding, &[])
                .err(),
            Some(LifecycleError::ReconnectRejected)
        );

        let target = [10; 16];
        provisional(
            &mut manager,
            target,
            VerifiedPrincipal::test_unix(1000),
            binding.client_instance_id,
        );
        assert!(manager
            .accept_reconnect(target, &proof, 1, &binding, &[])
            .is_ok());

        let replay = [11; 16];
        provisional(
            &mut manager,
            replay,
            VerifiedPrincipal::test_unix(1000),
            binding.client_instance_id,
        );
        assert_eq!(
            manager
                .accept_reconnect(replay, &proof, 1, &binding, &[])
                .err(),
            Some(LifecycleError::ReconnectRejected)
        );
    }

    #[test]
    fn reconnect_acceptance_event_uses_only_bounded_categories() {
        let event = ReconnectAcceptanceEvent {
            binding_lookup: ReconnectBindingLookup::MissingKey,
            provisional: ReconnectCheck::Passed,
            identity_match: ReconnectCheck::Failed,
            nonce_consumed: ReconnectCheck::NotChecked,
            session_match: ReconnectCheck::NotChecked,
            destination_lineage_match: ReconnectCheck::NotChecked,
            target_context_match: ReconnectCheck::NotChecked,
            activation: ReconnectActivation::Rejected(LifecycleError::ReconnectRejected),
        };
        assert_eq!(event.binding_lookup.as_str(), "missing_key");
        assert_eq!(
            ReconnectBindingLookup::InvalidNonceLength.as_str(),
            "invalid_nonce_length"
        );
        assert_eq!(
            ReconnectBindingLookup::StoreUnavailable.as_str(),
            "store_unavailable"
        );
        assert_eq!(
            ReconnectBindingLookup::ExpiredRecord.as_str(),
            "expired_record"
        );
        assert_eq!(event.provisional.as_str(), "passed");
        assert_eq!(event.identity_match.as_str(), "failed");
        assert_eq!(event.nonce_consumed.as_str(), "not_checked");
        assert_eq!(event.activation.as_str(), "reconnect_rejected");
    }

    #[test]
    fn reconnect_nonce_lookup_rejects_invalid_length() {
        let store = ReconnectNonces::default();
        assert!(matches!(
            store.lookup_binding(&[0; RECONNECT_NONCE_BYTES - 1], 0),
            ReconnectNonceLookup::InvalidNonceLength
        ));
        assert_eq!(
            store.binding(&[0; RECONNECT_NONCE_BYTES - 1], 0),
            Err(LifecycleError::ReconnectRejected)
        );
    }

    #[test]
    fn reconnect_nonce_lookup_rejects_unavailable_store() {
        let store = Arc::new(ReconnectNonces::default());
        let poisoned = Arc::clone(&store);
        assert!(std::thread::spawn(move || {
            let _lock = poisoned.records.lock().unwrap();
            panic!("poison reconnect nonce store");
        })
        .join()
        .is_err());
        assert!(matches!(
            store.lookup_binding(&[0; RECONNECT_NONCE_BYTES], 0),
            ReconnectNonceLookup::StoreUnavailable
        ));
        assert_eq!(
            store.binding(&[0; RECONNECT_NONCE_BYTES], 0),
            Err(LifecycleError::ReconnectRejected)
        );
    }

    #[test]
    fn reconnect_nonce_lookup_rejects_missing_key() {
        let store = ReconnectNonces::default();
        assert!(matches!(
            store.lookup_binding(&[0; RECONNECT_NONCE_BYTES], 0),
            ReconnectNonceLookup::MissingKey
        ));
        assert_eq!(
            store.binding(&[0; RECONNECT_NONCE_BYTES], 0),
            Err(LifecycleError::ReconnectRejected)
        );
    }

    #[test]
    fn reconnect_nonce_lookup_rejects_expired_record() {
        let store = ReconnectNonces::default();
        let expected = binding();
        let nonce = store.issue(&mut FakeRng(1), 0, expected).unwrap();
        let raw = nonce.expose_for_encrypted_link();
        let expires_ms = RECONNECT_TTL.as_millis() as u64;
        assert!(matches!(
            store.lookup_binding(&raw, expires_ms),
            ReconnectNonceLookup::ExpiredRecord
        ));
        assert_eq!(
            store.binding(&raw, expires_ms),
            Err(LifecycleError::ReconnectRejected)
        );
    }

    #[test]
    fn reconnect_nonce_lookup_finds_live_record() {
        let store = ReconnectNonces::default();
        let expected = binding();
        let nonce = store.issue(&mut FakeRng(1), 0, expected.clone()).unwrap();
        let raw = nonce.expose_for_encrypted_link();
        assert!(matches!(
            store.lookup_binding(&raw, 0),
            ReconnectNonceLookup::Found(found) if found == expected
        ));
        assert_eq!(store.binding(&raw, 0), Ok(expected));
    }

    #[test]
    fn unrelated_identity_close_preserves_and_local_issuer_close_revokes_nonce() {
        let (mut manager, _, source) = manager(false);
        manager.activate_attachment(source, &[]).unwrap();
        let mut binding = binding();
        binding.issuer_attachment_id = source;
        binding.session_id = "test-01".into();
        let nonce = manager
            .issue_nonce(source, &mut FakeRng(1), 0, binding.clone())
            .unwrap()
            .expose_for_encrypted_control();
        let proof = generated::ReconnectProof {
            nonce: nonce.to_vec(),
            session_id: binding.session_id.clone(),
            destination_server_lineage: binding.destination_server_lineage.clone(),
            target_context_id: binding.target_context_id.clone(),
        };

        let automation = [3; 16];
        let evidence = VerifiedPrincipal::test_unix(1000);
        manager.admit(automation, evidence.clone()).unwrap();
        manager
            .client_hello(
                automation,
                &hello(Role::Automation),
                &evidence,
                Default::default(),
            )
            .unwrap();
        assert!(manager.close(automation).complete());
        assert_eq!(manager.nonces.binding(&nonce, 1), Ok(binding.clone()));

        let target = [4; 16];
        manager.admit(target, evidence.clone()).unwrap();
        let mut reconnect = hello(Role::FullApp);
        reconnect.reconnect = Some(Default::default());
        manager
            .client_hello(target, &reconnect, &evidence, Default::default())
            .unwrap();
        assert!(manager
            .accept_reconnect(target, &proof, 1, &binding, &[])
            .is_ok());

        let replay = [5; 16];
        manager.admit(replay, evidence.clone()).unwrap();
        manager
            .client_hello(replay, &reconnect, &evidence, Default::default())
            .unwrap();
        assert_eq!(
            manager
                .accept_reconnect(replay, &proof, 1, &binding, &[])
                .err(),
            Some(LifecycleError::ReconnectRejected)
        );

        let issuer_nonce = manager
            .issue_nonce(source, &mut FakeRng(2), 0, binding.clone())
            .unwrap()
            .expose_for_encrypted_control();
        assert!(manager.close(source).complete());
        assert_eq!(
            manager.nonces.binding(&issuer_nonce, 1),
            Err(LifecycleError::ReconnectRejected)
        );
    }

    #[test]
    fn colliding_destination_attachment_close_preserves_transferred_nonce() {
        let provider = Provider::default();
        let mut manager = AttachmentManager::new([1; 16], [3; 16], provider);
        let collision = [2; 16];
        let mut binding = binding();
        binding.issuer_attachment_id = collision;
        binding.session_id = "test-01".into();
        let nonce = [9; 32];
        manager
            .install_reconnect_binding(&nonce, 30_000, 0, binding.clone())
            .unwrap();

        let evidence = VerifiedPrincipal::test_unix(1000);
        manager.admit(collision, evidence.clone()).unwrap();
        manager
            .client_hello(
                collision,
                &hello(Role::FullApp),
                &evidence,
                Default::default(),
            )
            .unwrap();
        assert!(manager.close(collision).complete());
        assert_eq!(manager.nonces.binding(&nonce, 1), Ok(binding));
    }

    #[test]
    fn transferred_nonces_expire_consume_once_and_rotate_with_replacement() {
        let store = ReconnectNonces::default();
        let binding = binding();
        let consumed = ReconnectNonce([1; 32]);
        store
            .install(consumed.clone(), 30_000, binding.clone())
            .unwrap();
        let snapshot = store.snapshot().unwrap();
        assert_eq!(
            snapshot.get(&consumed.0).map(|record| record.provenance),
            Some(NonceProvenance::Transferred)
        );
        store.clear();
        store.restore(snapshot).unwrap();
        assert_eq!(store.consume(&consumed.0, 1, &binding), Ok(()));
        assert_eq!(
            store.consume(&consumed.0, 1, &binding),
            Err(LifecycleError::ReconnectRejected)
        );

        let expired = ReconnectNonce([2; 32]);
        store.install(expired.clone(), 1, binding.clone()).unwrap();
        assert_eq!(
            store.binding(&expired.0, 1),
            Err(LifecycleError::ReconnectRejected)
        );

        let replacement = ReconnectNonce([3; 32]);
        store
            .install(replacement.clone(), 30_000, binding.clone())
            .unwrap();
        store.invalidate_replacement(&binding.destination_server_lineage);
        assert_eq!(
            store.binding(&replacement.0, 1),
            Err(LifecycleError::ReconnectRejected)
        );
    }

    #[test]
    fn nonce_issue_requires_active_matching_principal_and_encrypted_control() {
        let (mut manager, _, id) = manager(false);
        assert!(manager
            .issue_nonce(id, &mut FakeRng(1), 0, binding())
            .is_err());
        manager
            .activate_attachment(id, &[(generated::Domain::Session, 0)])
            .unwrap();
        let mut binding = binding();
        binding.issuer_attachment_id = id;
        binding.session_id = "test-01".into();
        let outbound = manager
            .issue_nonce(id, &mut FakeRng(1), 0, binding)
            .unwrap();
        assert!(outbound.encrypted_control_required);
        assert_ne!(outbound.expose_for_encrypted_control(), [0; 32]);
        manager.close(id);
        assert_eq!(manager.nonces.len(), 0);
    }

    #[test]
    fn subscriptions_require_negotiated_capability_for_explicit_and_default() {
        let provider = Provider::default();
        let mut manager = AttachmentManager::new([1; 16], [3; 16], provider);
        let id = [2; 16];
        let verified = VerifiedPrincipal::test_unix(1000);
        manager.admit(id, verified.clone()).unwrap();
        let mut h = hello(Role::FullApp);
        h.supported_capabilities
            .retain(|capability| *capability != Capability::StateSubscribe as i32);
        manager
            .client_hello(id, &h, &verified, Default::default())
            .unwrap();
        assert_eq!(
            manager
                .activate_attachment(id, &[(generated::Domain::Session, 0)])
                .err(),
            Some(LifecycleError::PermissionDenied)
        );
        let id = [3; 16];
        manager.admit(id, verified.clone()).unwrap();
        manager
            .client_hello(id, &h, &verified, Default::default())
            .unwrap();
        assert!(manager
            .activate_attachment(id, &[])
            .unwrap()
            .snapshots
            .is_empty());
    }

    #[derive(Default)]
    struct FlakyProvider {
        failures: usize,
    }
    impl ResourceOwner for FlakyProvider {
        fn cancel_request(&mut self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
            if self.failures > 0 {
                self.failures -= 1;
                Err(LifecycleError::CleanupFailed)
            } else {
                Ok(())
            }
        }
        fn abort_stream(&mut self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
            Ok(())
        }
        fn unsubscribe(&mut self, _: [u8; 16], _: i32) -> Result<(), LifecycleError> {
            Ok(())
        }
        fn unmap_port(&mut self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
            Ok(())
        }
        fn force_cleanup(&mut self, _: [u8; 16], _: ForcedCleanup) {}
    }
    impl StateProvider for FlakyProvider {
        fn subscribe_snapshot(
            &mut self,
            _: generated::Domain,
            _: u64,
        ) -> Result<generated::Snapshot, LifecycleError> {
            Err(LifecycleError::SnapshotIncomplete)
        }
    }

    #[test]
    fn cleanup_failures_remain_retryable_until_success() {
        let mut manager = AttachmentManager::new([1; 16], [3; 16], FlakyProvider { failures: 1 });
        let id = [2; 16];
        let verified = VerifiedPrincipal::test_unix(1000);
        manager.admit(id, verified.clone()).unwrap();
        let mut h = hello(Role::FullApp);
        h.supported_capabilities
            .retain(|capability| *capability != Capability::StateSubscribe as i32);
        manager
            .client_hello(id, &h, &verified, Default::default())
            .unwrap();
        manager.activate_attachment(id, &[]).unwrap();
        manager.register_request(id, 1).unwrap();
        let first = manager.close(id);
        assert_eq!(first.pending_requests, [1]);
        assert_eq!(
            manager.attachment(&id).unwrap().state,
            AttachmentState::Closed
        );
        manager.tick(CLEANUP_RETRY_MS);
        assert!(manager.attachment(&id).is_none());
    }

    #[test]
    fn cleanup_scheduler_forces_after_three_attempts_without_caller_retry() {
        let mut manager = AttachmentManager::new([1; 16], [3; 16], FlakyProvider { failures: 99 });
        let id = [2; 16];
        let verified = VerifiedPrincipal::test_unix(1000);
        manager.admit(id, verified.clone()).unwrap();
        let mut h = hello(Role::FullApp);
        h.supported_capabilities
            .retain(|capability| *capability != Capability::StateSubscribe as i32);
        manager
            .client_hello(id, &h, &verified, Default::default())
            .unwrap();
        manager.activate_attachment(id, &[]).unwrap();
        manager.register_request(id, 7).unwrap();
        assert!(!manager.close_at(id, 10).complete());
        manager.tick(1_010);
        assert!(manager.attachment(&id).is_some());
        manager.tick(2_010);
        assert!(manager.attachment(&id).is_none());
        assert_eq!(manager.forced_cleanup(), &[ForcedCleanup::Request(7)]);
    }

    fn windows_transaction_manager() -> (AttachmentManager, Provider) {
        let provider = Provider::default();
        let mut manager = AttachmentManager::new([1; 16], [3; 16], provider.clone());
        let verified = VerifiedPrincipal::test_unix(1000);
        for id in [[2; 16], [4; 16]] {
            manager.admit(id, verified.clone()).unwrap();
            let mut client = hello(Role::FullApp);
            client.client_instance_id = vec![id[0]; 16];
            manager
                .client_hello(id, &client, &verified, Default::default())
                .unwrap();
            manager.activate_attachment(id, &[]).unwrap();
            manager.register_request(id, u64::from(id[0])).unwrap();
            manager.register_stream(id, u64::from(id[0]) + 10).unwrap();
            manager.register_port(id, u64::from(id[0]) + 20).unwrap();
        }
        (manager, provider)
    }

    #[test]
    fn windows_reconnect_transaction_fault_table_is_complete_and_ordered() {
        let expected = vec![
            WindowsReconnectStep::Preflight,
            WindowsReconnectStep::PreflightAttachment(0),
            WindowsReconnectStep::PreflightAttachment(1),
            WindowsReconnectStep::Snapshot,
            WindowsReconnectStep::NonceReserve,
            WindowsReconnectStep::NonceStage(0),
            WindowsReconnectStep::Drain(0),
            WindowsReconnectStep::CleanupAttempt(0, 0),
            WindowsReconnectStep::CleanupAttempt(0, 1),
            WindowsReconnectStep::CleanupAttempt(0, 2),
            WindowsReconnectStep::CleanupForce(0),
            WindowsReconnectStep::NonceStage(1),
            WindowsReconnectStep::Drain(1),
            WindowsReconnectStep::CleanupAttempt(1, 0),
            WindowsReconnectStep::CleanupAttempt(1, 1),
            WindowsReconnectStep::CleanupAttempt(1, 2),
            WindowsReconnectStep::CleanupForce(1),
            WindowsReconnectStep::PlanCommit,
        ];
        for failed in &expected {
            let (mut manager, provider) = windows_transaction_manager();
            let attachments = manager.attachments.clone();
            let principals = manager.principals.clone();
            let pending = manager.pending_cleanup.clone();
            let nonces = manager.nonces.snapshot().unwrap();
            let audit = provider.0.lock().unwrap().clone();
            let mut order = Vec::new();
            let error = manager
                .prepare_windows_reconnect_with_hook(
                    [8; 16],
                    "session",
                    "ctx",
                    &mut FakeRng(1),
                    0,
                    |step| {
                        order.push(step);
                        if step == *failed {
                            Err(LifecycleError::Unavailable)
                        } else {
                            Ok(())
                        }
                    },
                )
                .err();
            assert_eq!(error, Some(LifecycleError::Unavailable), "{failed:?}");
            assert_eq!(
                order,
                expected[..=expected.iter().position(|s| s == failed).unwrap()]
            );
            assert_eq!(manager.attachments.len(), attachments.len(), "{failed:?}");
            assert_eq!(manager.principals, principals, "{failed:?}");
            assert_eq!(manager.pending_cleanup, pending, "{failed:?}");
            assert_eq!(manager.nonces.snapshot().unwrap(), nonces, "{failed:?}");
            assert_eq!(*provider.0.lock().unwrap(), audit, "{failed:?}");
            assert!(manager.forced_cleanup.is_empty(), "{failed:?}");
            for (id, before) in attachments {
                let after = manager.attachment(&id).unwrap();
                assert_eq!(after.state, AttachmentState::Active, "{failed:?}");
                assert_eq!(after.negotiated, before.negotiated, "{failed:?}");
                assert_eq!(
                    after.resources.counts(),
                    before.resources.counts(),
                    "{failed:?}"
                );
                assert_eq!(after.snapshots, before.snapshots, "{failed:?}");
            }
        }
    }

    #[test]
    fn windows_reconnect_cleanup_retries_before_forced_teardown() {
        let mut manager = AttachmentManager::new([1; 16], [3; 16], FlakyProvider { failures: 99 });
        let verified = VerifiedPrincipal::test_unix(1000);
        for id in [[2; 16], [4; 16]] {
            manager.admit(id, verified.clone()).unwrap();
            let mut h = hello(Role::FullApp);
            h.client_instance_id = vec![id[0]; 16];
            h.supported_capabilities
                .retain(|capability| *capability != Capability::StateSubscribe as i32);
            manager
                .client_hello(id, &h, &verified, Default::default())
                .unwrap();
            manager.activate_attachment(id, &[]).unwrap();
            manager.register_request(id, u64::from(id[0])).unwrap();
        }
        let plan = manager
            .prepare_windows_reconnect([8; 16], "session", "ctx", &mut FakeRng(1), 0)
            .unwrap();
        assert_eq!(plan.len(), 2);
        assert!(manager.attachments.is_empty());
        assert_eq!(manager.forced_cleanup.len(), 2);
    }

    #[test]
    fn windows_reconnect_plan_install_is_atomic() {
        fn plan() -> WindowsReconnectPlan {
            let (mut source, _) = windows_transaction_manager();
            source
                .prepare_windows_reconnect([8; 16], "session", "ctx", &mut FakeRng(10), 0)
                .unwrap()
        }
        fn assert_unchanged(manager: &AttachmentManager, before: &HashMap<[u8; 32], NonceRecord>) {
            assert_eq!(&manager.nonces.snapshot().unwrap(), before);
        }

        let destination = AttachmentManager::new([8; 16], [9; 16], Provider::default());
        let mut collision = plan();
        destination
            .nonces
            .install(
                collision.tickets[1].nonce.clone(),
                collision.tickets[1].expires_ms,
                collision.tickets[1].binding.clone(),
            )
            .unwrap();
        let before = destination.nonces.snapshot().unwrap();
        assert_eq!(
            destination.install_windows_reconnect_plan(&collision),
            Err(LifecycleError::ReconnectRejected)
        );
        assert_unchanged(&destination, &before);

        collision.tickets[1].nonce = collision.tickets[0].nonce.clone();
        collision.tickets[1].attachment_id = collision.tickets[0].attachment_id;
        let duplicate_destination = AttachmentManager::new([8; 16], [9; 16], Provider::default());
        let before = duplicate_destination.nonces.snapshot().unwrap();
        assert_eq!(
            duplicate_destination.install_windows_reconnect_plan(&collision),
            Err(LifecycleError::ReconnectRejected)
        );
        assert_unchanged(&duplicate_destination, &before);

        let capacity_destination = AttachmentManager::new([8; 16], [9; 16], Provider::default());
        for value in 1..MAX_RECONNECT_NONCES {
            capacity_destination
                .nonces
                .install(ReconnectNonce([value as u8; 32]), 30_000, binding())
                .unwrap();
        }
        let before = capacity_destination.nonces.snapshot().unwrap();
        assert_eq!(
            capacity_destination.install_windows_reconnect_plan(&plan()),
            Err(LifecycleError::ResourceExhausted)
        );
        assert_unchanged(&capacity_destination, &before);

        let mut malformed = plan();
        malformed.tickets[1].binding.destination_server_lineage = vec![7; 16];
        let malformed_destination = AttachmentManager::new([8; 16], [9; 16], Provider::default());
        let before = malformed_destination.nonces.snapshot().unwrap();
        assert_eq!(
            malformed_destination.install_windows_reconnect_plan(&malformed),
            Err(LifecycleError::ReconnectRejected)
        );
        assert_unchanged(&malformed_destination, &before);

        let success = plan();
        let success_destination = AttachmentManager::new([8; 16], [9; 16], Provider::default());
        success_destination
            .install_windows_reconnect_plan(&success)
            .unwrap();
        assert_eq!(success_destination.nonces.len(), success.len());
        for ticket in success.tickets {
            assert_eq!(
                success_destination
                    .nonces
                    .snapshot()
                    .unwrap()
                    .get(&ticket.nonce.0),
                Some(&NonceRecord {
                    binding: ticket.binding,
                    expires_ms: ticket.expires_ms,
                    provenance: NonceProvenance::Transferred,
                })
            );
        }
    }

    #[test]
    fn windows_replacement_drains_and_reconnects_with_full_snapshots() {
        let (mut old, _, id) = manager(false);
        old.activate_attachment(id, &[]).unwrap();
        let plan = old
            .prepare_windows_reconnect([8; 16], "session", "ctx", &mut FakeRng(1), 0)
            .unwrap();
        assert_eq!(plan.len(), 1);
        assert!(old.attachment(&id).is_none());
        let binding = plan.binding(id).unwrap().clone();
        let proof = generated::ReconnectProof {
            nonce: plan.encrypted_control_nonce(id).unwrap().to_vec(),
            session_id: binding.session_id.clone(),
            destination_server_lineage: binding.destination_server_lineage.clone(),
            target_context_id: binding.target_context_id.clone(),
        };
        let provider = Provider::default();
        let mut new = AttachmentManager::new([8; 16], [9; 16], provider);
        new.install_windows_reconnect_plan(&plan).unwrap();
        let verified = VerifiedPrincipal::test_unix(1000);
        new.admit(id, verified.clone()).unwrap();
        let mut h = hello(Role::FullApp);
        h.reconnect = Some(Default::default());
        new.client_hello(id, &h, &verified, Default::default())
            .unwrap();
        let attachment = new
            .accept_windows_reconnect(id, &proof, 1, &binding)
            .unwrap();
        assert_eq!(attachment.state, AttachmentState::Active);
        assert_eq!(
            attachment.snapshots.len(),
            attachment.negotiated().unwrap().domains.len()
        );
        assert!(attachment
            .snapshots
            .iter()
            .all(|snapshot| snapshot.complete));
    }

    #[test]
    fn nonce_binding_expiry_replay_redaction_and_concurrent_winner() {
        let store = Arc::new(ReconnectNonces::default());
        let b = binding();
        let nonce = store.issue(&mut FakeRng(1), 0, b.clone()).unwrap();
        assert!(format!("{nonce:?}").contains("REDACTED"));
        let raw = nonce.expose_for_encrypted_link();
        let mut wrong = b.clone();
        wrong.session_id = "wrong".into();
        assert_eq!(
            store.consume(&raw, 0, &wrong),
            Err(LifecycleError::ReconnectRejected)
        );
        assert_eq!(
            store.consume(&raw, 0, &b),
            Err(LifecycleError::ReconnectRejected)
        );
        let expired = store.issue(&mut FakeRng(2), 0, b.clone()).unwrap();
        assert!(store
            .consume(&expired.expose_for_encrypted_link(), 30_000, &b)
            .is_err());
        let nonce = store
            .issue(&mut FakeRng(3), 0, b.clone())
            .unwrap()
            .expose_for_encrypted_link();
        let barrier = Arc::new(Barrier::new(9));
        let mut threads = vec![];
        for _ in 0..8 {
            let s = store.clone();
            let b = b.clone();
            let q = barrier.clone();
            threads.push(std::thread::spawn(move || {
                q.wait();
                s.consume(&nonce, 1, &b).is_ok()
            }));
        }
        barrier.wait();
        assert_eq!(
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .filter(|won| *won)
                .count(),
            1
        );
        assert_eq!(store.len(), 0);
    }
}
