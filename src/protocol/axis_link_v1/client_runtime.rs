//! Direct Axis Link client handshake and client-owned state/presentation projection.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use prost::Message as _;

#[cfg(test)]
use super::attachment::platform_supported_capabilities;
use super::attachment::{available_capabilities, current_link_platform, VerifiedPrincipal};
use super::carrier::LocalConnection;
use super::contract::{StreamPurpose, ROLE_DOMAINS};
use super::generated::{
    self, envelope, presentation_control, Capability, ClientHello, Domain, Envelope, InputBatch,
    PresentationBaseline, PresentationControl, PresentationEncoding, Priority, ProductIdentity,
    Role, ServerHello,
};
use super::presentation::{PresentationError, PresentationProjection, MAX_GRAPHICS_BLOB_BYTES};
use super::runtime::{CanonicalRuntime, RuntimeError};
use super::state::{ClientProjection, StateError};
use super::stream::{
    self, StreamEffect, StreamFailure, StreamMessage, StreamPeer, StreamRegistry,
    DEFAULT_STREAM_CREDIT, MAX_FILE_BYTES, MAX_STREAM_DATA,
};
use super::{core, request::Clock};
use sha2::{Digest as _, Sha256};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientRuntimeError {
    InvalidHandshake,
    ProtocolViolation,
    PermissionDenied,
    BaselineRequired,
    State,
    Transport,
    ReconnectRequired,
    InvalidReconnect,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DrainAction {
    Exit,
    Reconnect {
        proof: generated::ReconnectProof,
        deadline: Instant,
    },
}

impl From<PresentationError> for ClientRuntimeError {
    fn from(error: PresentationError) -> Self {
        match error {
            PresentationError::BaselineRequired
            | PresentationError::InvalidSequence
            | PresentationError::StaleFrame => Self::BaselineRequired,
            _ => Self::ProtocolViolation,
        }
    }
}

impl From<StateError> for ClientRuntimeError {
    fn from(_: StateError) -> Self {
        Self::State
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientPresentationState {
    pub mode: String,
    pub selection: Option<String>,
    pub modal: Option<String>,
    pub sidebar_open: bool,
    pub theme: String,
    pub mouse_capture: bool,
    pub mouse_capture_revision: u64,
    pub keybinding_revision: String,
    pub input_source: String,
    pub input_source_revision: u64,
    pub sound_revision: String,
    pub sound_enabled: bool,
    pub sound_control_revision: u64,
    pub window_title: Option<Option<String>>,
    pub notifications: Vec<(String, String, String)>,
}

pub const MAX_CLIENT_GRAPHICS_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_ATTACHMENT_GRAPHICS_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_CLIENT_STREAM_EFFECTS: usize = 256;
pub const MAX_CLIENT_HOST_EFFECTS: usize = core::MAX_REQUESTS;
const MAX_CLIPBOARD_MEDIA_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CLIPBOARD_CACHE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CLIPBOARD_OBJECTS: usize = 256;
const MAX_FILE_OBJECTS: usize = 256;
const MAX_FILE_MEDIA_TYPE_BYTES: usize = 4_096;
const MAX_ARTIFACT_UPLOADS: usize = 4;
const MAX_ARTIFACT_QUEUED_BYTES: usize = DEFAULT_STREAM_CREDIT as usize;

#[derive(Clone, Debug, PartialEq)]
pub enum ClientHostEffect {
    BrowserOpen {
        request_id: u64,
        target: generated::BrowserTarget,
    },
    Notification {
        request_id: u64,
        notification: generated::Notification,
    },
    Clipboard {
        request_id: u64,
        capability: Capability,
        request: generated::ClipboardRequest,
    },
}

impl ClientHostEffect {
    pub fn request_id(&self) -> u64 {
        match self {
            Self::BrowserOpen { request_id, .. }
            | Self::Notification { request_id, .. }
            | Self::Clipboard { request_id, .. } => *request_id,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ClientStreamEvent {
    Opened {
        stream_id: u64,
        port: generated::PortConnectPurpose,
    },
    Accepted {
        stream_id: u64,
        initial_credit_bytes: u64,
    },
    Data {
        stream_id: u64,
        offset: u64,
        data: Vec<u8>,
    },
    Credit {
        stream_id: u64,
        additional_bytes: u64,
    },
    HalfClosed {
        stream_id: u64,
        direction: i32,
    },
    Released {
        stream_id: u64,
    },
    Aborted {
        stream_id: u64,
        error: Option<generated::Error>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReceivedFileObject {
    pub media_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
struct PendingFileObject {
    object_id: String,
    media_type: String,
    declared_size: u64,
    sha256: [u8; 32],
    bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
struct PendingGraphicsObject {
    object_id: String,
    declared_size: u64,
    bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
struct ClipboardObject {
    offer: generated::ClipboardOffer,
    bytes: Vec<u8>,
}

#[derive(Debug)]
struct PendingClipboardDownload {
    offer: generated::ClipboardOffer,
    bytes: Vec<u8>,
}

#[derive(Debug)]
struct PendingClipboardUpload {
    object_id: String,
    request_id: Option<u64>,
    offset: usize,
    credit: u64,
    half_closed: bool,
    finished: bool,
}

#[derive(Debug)]
struct PendingArtifactUpload {
    object_id: String,
    declared_size: u64,
    sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq)]
pub enum ArtifactUploadResult {
    Complete {
        stream_id: u64,
        object_id: String,
    },
    Aborted {
        stream_id: u64,
        object_id: String,
        error: Option<generated::Error>,
    },
}

pub struct ClientLinkRuntime {
    client_instance_id: [u8; 16],
    attachment_id: [u8; 16],
    requested_role: Role,
    supported_capabilities: Vec<i32>,
    presentation_encodings: Vec<i32>,
    server_instance_id: Option<[u8; 16]>,
    process_epoch: Option<[u8; 16]>,
    principal: Option<generated::TransportPrincipal>,
    granted_capabilities: HashSet<i32>,
    negotiated_encoding: i32,
    last_server_message_id: u64,
    next_client_message_id: u64,
    draining: bool,
    reconnect_issue: Option<(generated::ReconnectNonceIssue, Instant)>,
    reconnect_result: Option<Result<(), String>>,
    drain_action: Option<DrainAction>,
    streams: StreamRegistry,
    port_purposes: BTreeMap<u64, generated::PortConnectPurpose>,
    stream_effects: VecDeque<ClientStreamEvent>,
    host_effects: VecDeque<ClientHostEffect>,
    pending_host_effects: HashSet<u64>,
    control_plane_requests: VecDeque<generated::ClientControlPlaneRequest>,
    pending_file_objects: BTreeMap<u64, PendingFileObject>,
    file_objects: BTreeMap<String, ReceivedFileObject>,
    file_reserved_bytes: u64,
    pending_graphics: BTreeMap<u64, PendingGraphicsObject>,
    graphics_objects: BTreeMap<String, Vec<u8>>,
    pending_presentation_objects: HashSet<String>,
    graphics_reserved_bytes: u64,
    clipboard_objects: BTreeMap<String, ClipboardObject>,
    pending_clipboard_downloads: BTreeMap<u64, PendingClipboardDownload>,
    pending_clipboard_uploads: BTreeMap<u64, PendingClipboardUpload>,
    clipboard_reserved_bytes: u64,
    next_clipboard_stream_id: u64,
    next_clipboard_object_nonce: u64,
    pending_artifact_uploads: BTreeMap<u64, PendingArtifactUpload>,
    artifact_upload_results: VecDeque<ArtifactUploadResult>,
    next_artifact_stream_id: u64,
    next_artifact_object_nonce: u64,
    artifact_queued_bytes: usize,
    stream_outbound: VecDeque<Envelope>,
    pub runtime_state: ClientProjection,
    pub presentation: PresentationProjection,
    pub presentation_state: ClientPresentationState,
}

impl ClientLinkRuntime {
    pub fn new(
        client_instance_id: [u8; 16],
        attachment_id: [u8; 16],
        requested_role: Role,
        presentation_encodings: Vec<PresentationEncoding>,
    ) -> Result<Self, ClientRuntimeError> {
        if client_instance_id == [0; 16]
            || attachment_id == [0; 16]
            || requested_role == Role::Unspecified
            || presentation_encodings.is_empty()
        {
            return Err(ClientRuntimeError::InvalidHandshake);
        }
        let supported_capabilities = available_capabilities(
            current_link_platform(),
            super::update_manifest_verifier::production_update_manifest_verifier()
                .has_configured_keys(),
        );
        Ok(Self {
            client_instance_id,
            attachment_id,
            requested_role,
            supported_capabilities,
            presentation_encodings: presentation_encodings
                .into_iter()
                .map(|encoding| encoding as i32)
                .collect(),
            server_instance_id: None,
            process_epoch: None,
            principal: None,
            granted_capabilities: HashSet::new(),
            negotiated_encoding: 0,
            last_server_message_id: 0,
            next_client_message_id: 1,
            draining: false,
            reconnect_issue: None,
            reconnect_result: None,
            drain_action: None,
            streams: StreamRegistry::default(),
            port_purposes: BTreeMap::new(),
            stream_effects: VecDeque::new(),
            host_effects: VecDeque::new(),
            pending_host_effects: HashSet::new(),
            control_plane_requests: VecDeque::new(),
            pending_file_objects: BTreeMap::new(),
            file_objects: BTreeMap::new(),
            file_reserved_bytes: 0,
            pending_graphics: BTreeMap::new(),
            graphics_objects: BTreeMap::new(),
            pending_presentation_objects: HashSet::new(),
            graphics_reserved_bytes: 0,
            clipboard_objects: BTreeMap::new(),
            pending_clipboard_downloads: BTreeMap::new(),
            pending_clipboard_uploads: BTreeMap::new(),
            clipboard_reserved_bytes: 0,
            next_clipboard_stream_id: 1 << 63,
            next_clipboard_object_nonce: 1,
            pending_artifact_uploads: BTreeMap::new(),
            artifact_upload_results: VecDeque::new(),
            next_artifact_stream_id: 1 << 62,
            next_artifact_object_nonce: 1,
            artifact_queued_bytes: 0,
            stream_outbound: VecDeque::new(),
            runtime_state: ClientProjection::default(),
            presentation: PresentationProjection::default(),
            presentation_state: ClientPresentationState::default(),
        })
    }

    pub fn hello_envelope(&mut self, reconnect: Option<generated::ReconnectProof>) -> Envelope {
        let body = envelope::Body::ClientHello(ClientHello {
            product: Some(product_identity()),
            client_instance_id: self.client_instance_id.to_vec(),
            requested_role: self.requested_role as i32,
            supported_capabilities: self.supported_capabilities.clone(),
            presentation_encodings: self.presentation_encodings.clone(),
            connection_name: "local".into(),
            hostname: String::new(),
            reconnect,
        });
        self.outbound(body)
    }

    pub fn accept_server_envelope(&mut self, envelope: Envelope) -> Result<(), ClientRuntimeError> {
        self.accept_server_envelope_inner(envelope)
            .inspect_err(|_| {
                self.clear_graphics();
                self.clear_clipboard();
                self.clear_file_objects();
                self.clear_artifact_uploads(generated::ErrorCode::IntegrityFailed);
            })
    }

    fn accept_server_envelope_inner(
        &mut self,
        envelope: Envelope,
    ) -> Result<(), ClientRuntimeError> {
        if envelope.protocol_major != 1
            || envelope.attachment_id.as_slice() != self.attachment_id
            || envelope.server_instance_id.len() != 16
            || envelope.server_instance_id.iter().all(|byte| *byte == 0)
            || envelope.message_id == 0
            || envelope
                .body
                .as_ref()
                .is_none_or(|body| core::body_priority(body) as i32 != envelope.priority)
        {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        let server_instance_id: [u8; 16] = envelope
            .server_instance_id
            .as_slice()
            .try_into()
            .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
        if self
            .server_instance_id
            .is_some_and(|current| current != server_instance_id)
        {
            self.runtime_state = ClientProjection::default();
            self.presentation = PresentationProjection::default();
            self.presentation_state = ClientPresentationState::default();
            self.stream_outbound.clear();
            self.clear_host_effects();
            self.control_plane_requests.clear();
            self.clear_graphics();
            self.clear_clipboard();
            self.clear_file_objects();
            self.clear_artifact_uploads(generated::ErrorCode::Cancelled);
            self.last_server_message_id = 0;
        }
        if envelope.message_id <= self.last_server_message_id {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        self.server_instance_id = Some(server_instance_id);
        self.last_server_message_id = envelope.message_id;

        match envelope.body.ok_or(ClientRuntimeError::ProtocolViolation)? {
            envelope::Body::ServerHello(hello) => self.accept_server_hello(hello),
            envelope::Body::Snapshot(snapshot) => self
                .runtime_state
                .apply_snapshot(server_instance_id, snapshot)
                .map(|_| ())
                .map_err(Into::into),
            envelope::Body::Delta(delta) => {
                self.runtime_state.apply_delta(delta).map_err(Into::into)
            }
            envelope::Body::ResyncRequired(resync) => {
                let domain = Domain::try_from(resync.domain)
                    .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
                if domain == Domain::Unspecified {
                    return Err(ClientRuntimeError::ProtocolViolation);
                }
                self.presentation.require_baseline();
                Err(ClientRuntimeError::State)
            }
            envelope::Body::PresentationBaseline(baseline) => {
                self.presentation.apply_baseline(baseline)?;
                self.retain_referenced_graphics();
                Ok(())
            }
            envelope::Body::PresentationFrame(frame) => {
                self.presentation.apply_frame(frame)?;
                self.retain_referenced_graphics();
                Ok(())
            }
            envelope::Body::PresentationControl(control) => {
                self.apply_presentation_control(control)
            }
            envelope::Body::ClientEffect(effect) => self.apply_client_effect(effect),
            envelope::Body::ClientControlPlaneRequest(request) => {
                if self.requested_role != Role::FullApp
                    || !self
                        .granted_capabilities
                        .contains(&(Capability::ClientControlPlane as i32))
                    || request.client_id == 0
                    || request.epoch == 0
                    || request.request_id == 0
                    || request.operation.is_none()
                    || self.control_plane_requests.len() >= MAX_CLIENT_HOST_EFFECTS
                {
                    return Err(ClientRuntimeError::ProtocolViolation);
                }
                self.control_plane_requests.push_back(request);
                Ok(())
            }
            envelope::Body::ClientControlPlaneResult(_) => {
                Err(ClientRuntimeError::ProtocolViolation)
            }
            envelope::Body::ReconnectNonceIssue(issue) => self.accept_reconnect_issue(issue),
            envelope::Body::ReconnectResult(result) => {
                self.reconnect_result = Some(if result.accepted {
                    Ok(())
                } else {
                    Err(result
                        .error
                        .map(|error| error.detail)
                        .filter(|detail| !detail.is_empty())
                        .unwrap_or_else(|| "reconnect rejected".into()))
                });
                Ok(())
            }
            envelope::Body::Drain(drain) => self.accept_drain(drain),
            envelope::Body::StreamOpen(value) => {
                self.accept_stream(StreamMessage::Open(value), envelope.message_id)
            }
            envelope::Body::StreamAccept(value) => {
                self.accept_stream(StreamMessage::Accept(value), envelope.message_id)
            }
            envelope::Body::StreamData(value) => {
                self.accept_stream(StreamMessage::Data(value), envelope.message_id)
            }
            envelope::Body::StreamCredit(value) => {
                self.accept_stream(StreamMessage::Credit(value), envelope.message_id)
            }
            envelope::Body::StreamHalfClose(value) => {
                self.accept_stream(StreamMessage::HalfClose(value), envelope.message_id)
            }
            envelope::Body::StreamFinish(value) => {
                self.accept_stream(StreamMessage::Finish(value), envelope.message_id)
            }
            envelope::Body::StreamComplete(value) => {
                self.accept_stream(StreamMessage::Complete(value), envelope.message_id)
            }
            envelope::Body::StreamAbort(value) => {
                self.accept_stream(StreamMessage::Abort(value), envelope.message_id)
            }
            _ => Ok(()),
        }
    }

    fn accept_server_hello(&mut self, hello: ServerHello) -> Result<(), ClientRuntimeError> {
        let process_epoch: [u8; 16] = hello
            .process_epoch
            .as_slice()
            .try_into()
            .map_err(|_| ClientRuntimeError::InvalidHandshake)?;
        let capabilities: HashSet<_> = hello.granted_capabilities.iter().copied().collect();
        let limits = hello
            .limits
            .as_ref()
            .ok_or(ClientRuntimeError::InvalidHandshake)?;
        if process_epoch == [0; 16]
            || hello.session_id.is_empty()
            || hello.principal.is_none()
            || hello.role != self.requested_role as i32
            || capabilities.len() != hello.granted_capabilities.len()
            || !capabilities
                .iter()
                .all(|capability| self.supported_capabilities.contains(capability))
            || !self
                .presentation_encodings
                .contains(&hello.presentation_encoding)
            || limits.max_frame_bytes == 0
            || limits.max_frame_bytes as usize > core::MAX_FRAME_BYTES
        {
            return Err(ClientRuntimeError::InvalidHandshake);
        }
        self.process_epoch = Some(process_epoch);
        self.principal = hello.principal;
        self.granted_capabilities = capabilities;
        self.negotiated_encoding = hello.presentation_encoding;
        self.draining = false;
        Ok(())
    }

    pub fn detach(&mut self, reason: impl Into<String>) -> Result<Envelope, ClientRuntimeError> {
        if self.server_instance_id.is_none() {
            return Err(ClientRuntimeError::InvalidHandshake);
        }
        Ok(self.outbound(envelope::Body::Detach(generated::Detach {
            reason: reason.into(),
        })))
    }

    pub fn input_batch(
        &mut self,
        pane_id: String,
        ownership_generation: u64,
        events: Vec<generated::InputEvent>,
    ) -> Result<Envelope, ClientRuntimeError> {
        self.require_capability(Capability::TerminalInput)?;
        if pane_id.is_empty()
            || pane_id.len() > 4096
            || ownership_generation == 0
            || events.is_empty()
            || events.len() > 4096
            || events.iter().any(|event| !valid_input_event(event))
        {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        Ok(self.outbound(envelope::Body::InputBatch(InputBatch {
            pane_id,
            ownership_generation,
            events,
        })))
    }

    pub fn presentation_control(
        &mut self,
        control: PresentationControl,
    ) -> Result<Envelope, ClientRuntimeError> {
        match control.control.as_ref() {
            Some(presentation_control::Control::KeybindingConfig(_)) => {}
            Some(presentation_control::Control::TerminalObserve(_)) => {
                self.require_capability(Capability::TerminalRead)?
            }
            Some(presentation_control::Control::TerminalAttach(_))
            | Some(presentation_control::Control::TerminalTakeover(_))
            | Some(presentation_control::Control::ScrollAttach(_)) => {
                self.require_capability(Capability::TerminalInput)?
            }
            _ => return Err(ClientRuntimeError::ProtocolViolation),
        }
        Ok(self.outbound(envelope::Body::PresentationControl(control)))
    }

    pub fn app_input_target(&self) -> String {
        super::terminal::app_input_target(&self.attachment_id)
    }

    pub fn negotiated_encoding(&self) -> Option<PresentationEncoding> {
        PresentationEncoding::try_from(self.negotiated_encoding).ok()
    }

    pub fn draining(&self) -> bool {
        self.draining
    }

    pub fn take_drain_action(&mut self) -> Option<DrainAction> {
        self.drain_action.take()
    }

    pub fn take_reconnect_result(&mut self) -> Option<Result<(), String>> {
        self.reconnect_result.take()
    }

    pub fn reconnect_runtime(&self, attachment_id: [u8; 16]) -> Result<Self, ClientRuntimeError> {
        Self::new(
            self.client_instance_id,
            attachment_id,
            self.requested_role,
            self.presentation_encodings
                .iter()
                .filter_map(|value| PresentationEncoding::try_from(*value).ok())
                .collect(),
        )
    }

    pub fn client_instance_id(&self) -> [u8; 16] {
        self.client_instance_id
    }

    pub fn requested_role(&self) -> Role {
        self.requested_role
    }

    pub fn take_file_object(&mut self, object_id: &str) -> Option<ReceivedFileObject> {
        let object = self.file_objects.remove(object_id)?;
        self.file_reserved_bytes = self
            .file_reserved_bytes
            .saturating_sub(object.bytes.len() as u64);
        Some(object)
    }

    pub fn graphics_blob(&self, object_id: &str) -> Option<&[u8]> {
        self.graphics_objects.get(object_id).map(Vec::as_slice)
    }

    pub fn take_graphics_blob(&mut self, object_id: &str) -> Option<Vec<u8>> {
        let bytes = self.graphics_objects.remove(object_id)?;
        self.graphics_reserved_bytes = self
            .graphics_reserved_bytes
            .saturating_sub(bytes.len() as u64);
        Some(bytes)
    }

    pub fn graphics_object_referenced(&self, object_id: &str) -> bool {
        self.presentation
            .graphics()
            .iter()
            .any(|placement| placement.object_id == object_id)
    }

    pub fn take_stream_outbound(&mut self) -> Option<Envelope> {
        let envelope = self.stream_outbound.pop_front()?;
        if let Some(envelope::Body::StreamData(data)) = envelope.body.as_ref() {
            if (1 << 62..1 << 63).contains(&data.stream_id) {
                self.artifact_queued_bytes =
                    self.artifact_queued_bytes.saturating_sub(data.data.len());
            }
        }
        Some(envelope)
    }

    pub fn take_artifact_upload_result(&mut self) -> Option<ArtifactUploadResult> {
        self.artifact_upload_results.pop_front()
    }

    pub fn artifact_upload_credit(&self, stream_id: u64) -> Option<u64> {
        let record = self.streams.record(stream_id)?;
        let (granted, sent, _) = record.counters(StreamPeer::Remote);
        granted.checked_sub(sent)
    }

    pub fn active_artifact_upload_ids(&self) -> Vec<u64> {
        self.pending_artifact_uploads.keys().copied().collect()
    }

    pub fn artifact_upload_manifest(&self, stream_id: u64) -> Option<(u64, [u8; 32])> {
        self.pending_artifact_uploads
            .get(&stream_id)
            .map(|pending| (pending.declared_size, pending.sha256))
    }

    pub fn start_artifact_upload(
        &mut self,
        signed_manifest: generated::SignedUpdateManifest,
    ) -> Result<(u64, String), ClientRuntimeError> {
        self.require_capability(Capability::UpdateStage)?;
        if !matches!(self.requested_role, Role::FullApp | Role::Automation) {
            return Err(ClientRuntimeError::PermissionDenied);
        }
        if self.pending_artifact_uploads.len() >= MAX_ARTIFACT_UPLOADS {
            return Err(ClientRuntimeError::Transport);
        }
        let nonce = self.next_artifact_object_nonce;
        let stream_id = self.next_artifact_stream_id;
        let next_nonce = nonce.checked_add(1).ok_or(ClientRuntimeError::Transport)?;
        let next_stream_id = stream_id
            .checked_add(1)
            .filter(|id| *id < 1 << 63)
            .ok_or(ClientRuntimeError::Transport)?;
        let mut digest = Sha256::new();
        digest.update(self.client_instance_id);
        digest.update(nonce.to_be_bytes());
        digest.update(Sha256::digest(&signed_manifest.manifest_protobuf));
        let object_id = hex_digest(&digest.finalize());
        let open = generated::StreamOpen {
            stream_id,
            direction: generated::StreamDirection::ClientToServer as i32,
            initial_credit_bytes: 0,
            purpose: Some(generated::stream_open::Purpose::Artifact(
                generated::ArtifactPurpose {
                    object_id: object_id.clone(),
                    signed_manifest: Some(signed_manifest),
                },
            )),
        };
        let spec = stream::PurposeSpec::from_open(&open)
            .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
        let declared_size = spec
            .declared_length
            .ok_or(ClientRuntimeError::ProtocolViolation)?;
        let sha256 = spec
            .expected_sha256
            .ok_or(ClientRuntimeError::ProtocolViolation)?;
        self.streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(open.clone()),
                self.next_client_message_id,
            )
            .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
        self.next_artifact_object_nonce = next_nonce;
        self.next_artifact_stream_id = next_stream_id;
        self.pending_artifact_uploads.insert(
            stream_id,
            PendingArtifactUpload {
                object_id: object_id.clone(),
                declared_size,
                sha256,
            },
        );
        self.queue_stream(StreamMessage::Open(open));
        Ok((stream_id, object_id))
    }

    pub fn queue_artifact_data(
        &mut self,
        stream_id: u64,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<(), ClientRuntimeError> {
        if !self.pending_artifact_uploads.contains_key(&stream_id)
            || data.is_empty()
            || data.len() > MAX_STREAM_DATA
            || self
                .artifact_queued_bytes
                .checked_add(data.len())
                .is_none_or(|n| n > MAX_ARTIFACT_QUEUED_BYTES)
        {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        let message = StreamMessage::Data(generated::StreamData {
            stream_id,
            offset,
            data,
        });
        if let Err(failure) = self.streams.process(
            StreamPeer::Remote,
            message.clone(),
            self.next_client_message_id,
        ) {
            let error = match failure {
                StreamFailure::Abort { message, .. } => {
                    let error = message.error.clone();
                    self.queue_stream(StreamMessage::Abort(message));
                    error
                }
                StreamFailure::Fatal => None,
            };
            self.release_artifact_upload(stream_id, error);
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        if let StreamMessage::Data(value) = &message {
            self.artifact_queued_bytes += value.data.len();
        }
        self.queue_stream(message);
        Ok(())
    }

    pub fn finish_artifact_upload(&mut self, stream_id: u64) -> Result<(), ClientRuntimeError> {
        let (declared_size, sha256) = self
            .pending_artifact_uploads
            .get(&stream_id)
            .map(|pending| (pending.declared_size, pending.sha256))
            .ok_or(ClientRuntimeError::ProtocolViolation)?;
        let messages = [
            StreamMessage::HalfClose(generated::StreamHalfClose {
                stream_id,
                direction: generated::HalfCloseDirection::SenderToReceiver as i32,
            }),
            StreamMessage::Finish(generated::StreamFinish {
                stream_id,
                final_length: Some(declared_size),
                sha256: Some(sha256.to_vec()),
            }),
        ];
        for message in messages {
            if let Err(failure) = self.streams.process(
                StreamPeer::Remote,
                message.clone(),
                self.next_client_message_id,
            ) {
                let error = match failure {
                    StreamFailure::Abort { message, .. } => {
                        let error = message.error.clone();
                        self.queue_stream(StreamMessage::Abort(message));
                        error
                    }
                    StreamFailure::Fatal => None,
                };
                self.release_artifact_upload(stream_id, error);
                return Err(ClientRuntimeError::ProtocolViolation);
            }
            self.queue_stream(message);
        }
        Ok(())
    }

    pub fn abort_artifact_upload(&mut self, stream_id: u64, code: generated::ErrorCode) -> bool {
        let Some(pending) = self.pending_artifact_uploads.remove(&stream_id) else {
            return false;
        };
        if let Some((abort, _)) = self.streams.abort_local(stream_id, code) {
            self.queue_stream(StreamMessage::Abort(abort.clone()));
            self.artifact_upload_results
                .push_back(ArtifactUploadResult::Aborted {
                    stream_id,
                    object_id: pending.object_id,
                    error: abort.error,
                });
        }
        true
    }

    pub fn take_stream_event(&mut self) -> Option<ClientStreamEvent> {
        self.stream_effects.pop_front()
    }

    pub fn take_host_effect(&mut self) -> Option<ClientHostEffect> {
        self.host_effects.pop_front()
    }

    pub fn take_control_plane_request(&mut self) -> Option<generated::ClientControlPlaneRequest> {
        self.control_plane_requests.pop_front()
    }

    pub fn control_plane_result(
        &mut self,
        result: generated::ClientControlPlaneResult,
    ) -> Result<Envelope, ClientRuntimeError> {
        if self.requested_role != Role::FullApp
            || !self
                .granted_capabilities
                .contains(&(Capability::ClientControlPlane as i32))
            || result.client_id == 0
            || result.epoch == 0
            || result.request_id == 0
            || result
                .error
                .as_ref()
                .is_some_and(|error| error.len() > 1024)
        {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        let identity = (result.client_id, result.epoch, result.request_id);
        let mut envelope = self.outbound(envelope::Body::ClientControlPlaneResult(result));
        if envelope.encoded_len() > core::MAX_FRAME_BYTES {
            envelope.body = Some(envelope::Body::ClientControlPlaneResult(
                generated::ClientControlPlaneResult {
                    client_id: identity.0,
                    epoch: identity.1,
                    request_id: identity.2,
                    error: Some("control-plane catalog exceeds Axis Link frame limit".into()),
                    ..Default::default()
                },
            ));
        }
        Ok(envelope)
    }

    pub fn complete_host_effect(
        &mut self,
        request_id: u64,
        result: Result<(), generated::Error>,
    ) -> bool {
        if !self.pending_host_effects.remove(&request_id) {
            return false;
        }
        self.queue_client_effect_result(request_id, result);
        true
    }

    pub fn complete_clipboard_effect(
        &mut self,
        request_id: u64,
        result: Result<Option<generated::ClipboardOffer>, generated::Error>,
    ) -> bool {
        if !self.pending_host_effects.remove(&request_id) {
            return false;
        }
        let outcome = match result {
            Ok(Some(offer)) => generated::client_effect_result::Outcome::ClipboardOffer(offer),
            Ok(None) => {
                generated::client_effect_result::Outcome::Success(generated::EmptyResult {})
            }
            Err(error) => generated::client_effect_result::Outcome::Error(error),
        };
        let envelope = self.outbound(envelope::Body::ClientEffectResult(
            generated::ClientEffectResult {
                request_id,
                outcome: Some(outcome),
            },
        ));
        self.stream_outbound.push_back(envelope);
        true
    }

    pub fn cache_clipboard_image(
        &mut self,
        bytes: Vec<u8>,
        extension: &str,
    ) -> Result<generated::ClipboardOffer, generated::Error> {
        let media_type = match extension {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "bmp" => "image/bmp",
            _ => {
                return Err(clipboard_error(
                    generated::ErrorCode::InvalidArgument,
                    "unsupported clipboard image type",
                ))
            }
        };
        if !(1..=MAX_CLIPBOARD_MEDIA_BYTES).contains(&(bytes.len() as u64)) {
            return Err(clipboard_error(
                generated::ErrorCode::ResourceExhausted,
                "clipboard image exceeds local limit",
            ));
        }
        while self.clipboard_objects.len() >= MAX_CLIPBOARD_OBJECTS
            || self
                .clipboard_reserved_bytes
                .checked_add(bytes.len() as u64)
                .is_none_or(|total| total > MAX_CLIPBOARD_CACHE_BYTES)
        {
            let uploading = self
                .pending_clipboard_uploads
                .values()
                .map(|upload| upload.object_id.as_str())
                .collect::<HashSet<_>>();
            let Some(candidate) = self
                .clipboard_objects
                .keys()
                .find(|object_id| !uploading.contains(object_id.as_str()))
                .cloned()
            else {
                return Err(clipboard_error(
                    generated::ErrorCode::ResourceExhausted,
                    "clipboard image exceeds local limit",
                ));
            };
            self.discard_clipboard_object(&candidate);
        }
        let digest = Sha256::digest(&bytes).to_vec();
        let nonce = self.next_clipboard_object_nonce;
        self.next_clipboard_object_nonce = self
            .next_clipboard_object_nonce
            .checked_add(1)
            .ok_or_else(|| {
                clipboard_error(
                    generated::ErrorCode::ResourceExhausted,
                    "clipboard object namespace exhausted",
                )
            })?;
        let mut object_digest = Sha256::new();
        object_digest.update(self.client_instance_id);
        object_digest.update(nonce.to_be_bytes());
        object_digest.update(&digest);
        let object_id = hex_digest(&object_digest.finalize());
        let offer = generated::ClipboardOffer {
            object_id: object_id.clone(),
            media_type: media_type.into(),
            declared_size: bytes.len() as u64,
            sha256: digest,
            text: None,
        };
        if !self.clipboard_objects.contains_key(&object_id) {
            self.clipboard_reserved_bytes += bytes.len() as u64;
            self.clipboard_objects.insert(
                object_id,
                ClipboardObject {
                    offer: offer.clone(),
                    bytes,
                },
            );
        }
        Ok(offer)
    }

    pub fn start_clipboard_upload(
        &mut self,
        object_id: &str,
        request_id: Option<u64>,
    ) -> Result<u64, ClientRuntimeError> {
        self.require_capability(Capability::ClipboardWriteMedia)?;
        let object = self
            .clipboard_objects
            .get(object_id)
            .ok_or(ClientRuntimeError::ProtocolViolation)?;
        let stream_id = self.next_clipboard_stream_id;
        self.next_clipboard_stream_id = self
            .next_clipboard_stream_id
            .checked_add(1)
            .ok_or(ClientRuntimeError::Transport)?;
        let open = generated::StreamOpen {
            stream_id,
            direction: generated::StreamDirection::ClientToServer as i32,
            initial_credit_bytes: 0,
            purpose: Some(generated::stream_open::Purpose::ClipboardBlob(
                generated::ClipboardBlobPurpose {
                    object_id: object.offer.object_id.clone(),
                    media_type: object.offer.media_type.clone(),
                    declared_size: object.offer.declared_size,
                    sha256: object.offer.sha256.clone(),
                },
            )),
        };
        self.streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(open.clone()),
                self.next_client_message_id,
            )
            .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
        self.pending_clipboard_uploads.insert(
            stream_id,
            PendingClipboardUpload {
                object_id: object_id.into(),
                request_id,
                offset: 0,
                credit: 0,
                half_closed: false,
                finished: false,
            },
        );
        self.queue_stream(StreamMessage::Open(open));
        Ok(stream_id)
    }

    pub fn clipboard_object_matches(&self, offer: &generated::ClipboardOffer) -> bool {
        self.clipboard_objects
            .get(&offer.object_id)
            .is_some_and(|object| object.offer == *offer)
    }

    pub fn take_clipboard_object(&mut self, offer: &generated::ClipboardOffer) -> Option<Vec<u8>> {
        if !self.clipboard_object_matches(offer) {
            return None;
        }
        let object = self.clipboard_objects.remove(&offer.object_id)?;
        self.clipboard_reserved_bytes = self
            .clipboard_reserved_bytes
            .saturating_sub(object.bytes.len() as u64);
        Some(object.bytes)
    }

    pub fn discard_clipboard_object(&mut self, object_id: &str) {
        if let Some(object) = self.clipboard_objects.remove(object_id) {
            self.clipboard_reserved_bytes = self
                .clipboard_reserved_bytes
                .saturating_sub(object.bytes.len() as u64);
        }
    }

    pub fn open_port_connect(
        &mut self,
        stream_id: u64,
        purpose: generated::PortConnectPurpose,
    ) -> Result<(), ClientRuntimeError> {
        self.require_capability(Capability::PortMapLoopback)?;
        if self.requested_role != Role::FullApp {
            return Err(ClientRuntimeError::PermissionDenied);
        }
        let open = generated::StreamOpen {
            stream_id,
            direction: generated::StreamDirection::Bidirectional as i32,
            initial_credit_bytes: DEFAULT_STREAM_CREDIT,
            purpose: Some(generated::stream_open::Purpose::PortConnect(
                purpose.clone(),
            )),
        };
        stream::PurposeSpec::from_open(&open).map_err(|_| ClientRuntimeError::ProtocolViolation)?;
        let effect = self
            .streams
            .process(
                StreamPeer::Remote,
                StreamMessage::Open(open.clone()),
                self.next_client_message_id,
            )
            .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
        if !matches!(
            effect,
            StreamEffect::Opened {
                purpose: StreamPurpose::PortConnect,
                ..
            }
        ) {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        self.port_purposes.insert(stream_id, purpose);
        self.queue_stream(StreamMessage::Open(open));
        Ok(())
    }

    pub fn send_port_stream(&mut self, message: StreamMessage) -> Result<(), ClientRuntimeError> {
        let stream_id = message.stream_id();
        if !self.port_purposes.contains_key(&stream_id) {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        self.streams
            .process(
                StreamPeer::Remote,
                message.clone(),
                self.next_client_message_id,
            )
            .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
        self.queue_stream(message);
        Ok(())
    }

    pub fn close(&mut self) {
        for (abort, release) in self.streams.abort_all(generated::ErrorCode::Cancelled) {
            let stream_id = abort.stream_id;
            self.queue_stream(StreamMessage::Abort(abort.clone()));
            if self.port_purposes.remove(&stream_id).is_some()
                && self.stream_effects.len() + 2 <= MAX_CLIENT_STREAM_EFFECTS
            {
                self.stream_effects.push_back(ClientStreamEvent::Aborted {
                    stream_id,
                    error: abort.error.clone(),
                });
                self.stream_effects
                    .push_back(ClientStreamEvent::Released { stream_id });
            }
            self.release_file_stream(release.stream_id);
            self.release_graphics_stream(release.stream_id);
            self.release_artifact_upload(release.stream_id, abort.error.clone());
            self.release_clipboard_stream(release.stream_id, abort.error);
        }
        self.clear_host_effects();
        self.pending_clipboard_downloads.clear();
        self.pending_clipboard_uploads.clear();
        self.clear_artifact_uploads(generated::ErrorCode::Cancelled);
        self.clipboard_objects.clear();
        self.clipboard_reserved_bytes = 0;
        self.pending_file_objects.clear();
        self.file_objects.clear();
        self.file_reserved_bytes = 0;
        self.pending_graphics.clear();
        self.graphics_objects.clear();
        self.pending_presentation_objects.clear();
        self.graphics_reserved_bytes = 0;
    }

    fn accept_reconnect_issue(
        &mut self,
        issue: generated::ReconnectNonceIssue,
    ) -> Result<(), ClientRuntimeError> {
        if issue.nonce.len() != 32
            || issue.nonce.iter().all(|byte| *byte == 0)
            || issue.ttl_ms == 0
            || issue.client_instance_id.as_slice() != self.client_instance_id
            || issue.role != self.requested_role as i32
            || issue.session_id.is_empty()
            || issue.destination_server_lineage.len() != 16
            || issue
                .destination_server_lineage
                .iter()
                .all(|byte| *byte == 0)
            || issue.target_context_id.is_empty()
        {
            return Err(ClientRuntimeError::InvalidReconnect);
        }
        let expires = Instant::now() + Duration::from_millis(u64::from(issue.ttl_ms));
        self.reconnect_issue = Some((issue, expires));
        Ok(())
    }

    fn accept_drain(&mut self, drain: generated::Drain) -> Result<(), ClientRuntimeError> {
        self.draining = true;
        self.stream_outbound.clear();
        self.clear_graphics();
        self.clear_clipboard();
        self.clear_file_objects();
        self.clear_artifact_uploads(generated::ErrorCode::Cancelled);
        self.stream_outbound.clear();
        let ready = self.outbound(envelope::Body::DrainReady(generated::DrainReady {
            ready: true,
            active_request_ids: vec![],
            active_stream_ids: vec![],
        }));
        self.stream_outbound.push_back(ready);
        if !drain.reconnect_required {
            if !drain.destination_server_lineage.is_empty() {
                return Err(ClientRuntimeError::InvalidReconnect);
            }
            self.drain_action = Some(DrainAction::Exit);
            return Ok(());
        }
        let (issue, expires) = self
            .reconnect_issue
            .take()
            .ok_or(ClientRuntimeError::ReconnectRequired)?;
        if Instant::now() >= expires
            || drain.destination_server_lineage != issue.destination_server_lineage
        {
            return Err(ClientRuntimeError::InvalidReconnect);
        }
        let now = Instant::now();
        let drain_deadline = now + Duration::from_millis(u64::from(drain.deadline_ms).min(5_000));
        self.drain_action = Some(DrainAction::Reconnect {
            proof: generated::ReconnectProof {
                nonce: issue.nonce,
                session_id: issue.session_id,
                destination_server_lineage: issue.destination_server_lineage,
                target_context_id: issue.target_context_id,
            },
            deadline: expires.min(drain_deadline),
        });
        Ok(())
    }

    #[cfg(test)]
    fn accept_graphics_stream(
        &mut self,
        message: StreamMessage,
        now_ms: u64,
    ) -> Result<(), ClientRuntimeError> {
        self.accept_stream(message, now_ms)
    }

    fn accept_stream(
        &mut self,
        message: StreamMessage,
        now_ms: u64,
    ) -> Result<(), ClientRuntimeError> {
        let stream_id = message.stream_id();
        let result = self.accept_stream_inner(message, now_ms);
        if result.is_err() {
            if let Some((abort, _)) = self
                .streams
                .abort_local(stream_id, generated::ErrorCode::IntegrityFailed)
            {
                self.queue_stream(StreamMessage::Abort(abort));
            }
            self.release_file_stream(stream_id);
            self.release_graphics_stream(stream_id);
            self.release_artifact_upload(
                stream_id,
                Some(clipboard_error(
                    generated::ErrorCode::IntegrityFailed,
                    "artifact stream failed",
                )),
            );
            self.release_clipboard_stream(
                stream_id,
                Some(clipboard_error(
                    generated::ErrorCode::IntegrityFailed,
                    "clipboard stream failed",
                )),
            );
        }
        result
    }

    fn accept_stream_inner(
        &mut self,
        message: StreamMessage,
        now_ms: u64,
    ) -> Result<(), ClientRuntimeError> {
        let stream_id = message.stream_id();
        let purpose = match &message {
            StreamMessage::Open(open) => {
                let spec = stream::PurposeSpec::from_open(open)
                    .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
                if spec.policy.purpose == StreamPurpose::PortConnect {
                    if self.requested_role != Role::FullApp
                        || !self
                            .granted_capabilities
                            .contains(&(Capability::PortMapLoopback as i32))
                    {
                        return Err(ClientRuntimeError::PermissionDenied);
                    }
                    let Some(generated::stream_open::Purpose::PortConnect(port)) = &open.purpose
                    else {
                        unreachable!()
                    };
                    self.port_purposes.insert(stream_id, port.clone());
                } else if spec.policy.purpose == StreamPurpose::FileObject {
                    self.prepare_file_stream(stream_id, open, &spec)?;
                } else if spec.policy.purpose == StreamPurpose::GraphicsBlob {
                    self.prepare_graphics_stream(stream_id, &spec)?;
                } else if spec.policy.purpose == StreamPurpose::ClipboardBlob {
                    self.prepare_clipboard_download(stream_id, open, &spec)?;
                } else {
                    return Err(ClientRuntimeError::ProtocolViolation);
                }
                spec.policy.purpose
            }
            _ => self
                .streams
                .record(stream_id)
                .map(|record| record.purpose.policy.purpose)
                .ok_or(ClientRuntimeError::ProtocolViolation)?,
        };
        let original = message.clone();
        let effect = match self.streams.process(StreamPeer::Local, message, now_ms) {
            Ok(effect) => effect,
            Err(failure) => {
                if let StreamFailure::Abort { message, .. } = failure {
                    self.queue_stream(StreamMessage::Abort(message));
                }
                return Err(ClientRuntimeError::ProtocolViolation);
            }
        };
        if purpose == StreamPurpose::Artifact {
            match &original {
                StreamMessage::Complete(_) => self.release_artifact_upload(stream_id, None),
                StreamMessage::Abort(value) => {
                    self.release_artifact_upload(stream_id, value.error.clone())
                }
                _ => {}
            }
        }
        if purpose == StreamPurpose::ClipboardBlob {
            match &original {
                StreamMessage::Accept(value) => {
                    self.add_clipboard_upload_credit(stream_id, value.initial_credit_bytes, now_ms)?
                }
                StreamMessage::Credit(value) => {
                    self.add_clipboard_upload_credit(stream_id, value.additional_bytes, now_ms)?
                }
                StreamMessage::Abort(value) => {
                    self.release_clipboard_stream(stream_id, value.error.clone())
                }
                StreamMessage::Complete(_) => self.release_clipboard_stream(stream_id, None),
                _ => {}
            }
        }
        match effect {
            StreamEffect::Opened { .. } => {
                let accept = generated::StreamAccept {
                    stream_id,
                    initial_credit_bytes: DEFAULT_STREAM_CREDIT,
                };
                self.streams
                    .process(StreamPeer::Remote, StreamMessage::Accept(accept), now_ms)
                    .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
                self.queue_stream(StreamMessage::Accept(accept));
            }
            StreamEffect::Data { ref data, .. } if purpose == StreamPurpose::ClipboardBlob => {
                let pending = self
                    .pending_clipboard_downloads
                    .get_mut(&stream_id)
                    .ok_or(ClientRuntimeError::ProtocolViolation)?;
                if pending.bytes.len() as u64 + data.len() as u64 > pending.offer.declared_size {
                    return Err(ClientRuntimeError::ProtocolViolation);
                }
                pending.bytes.extend_from_slice(data);
                let credit = generated::StreamCredit {
                    stream_id,
                    additional_bytes: data.len() as u64,
                };
                self.streams
                    .process(StreamPeer::Remote, StreamMessage::Credit(credit), now_ms)
                    .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
                self.queue_stream(StreamMessage::Credit(credit));
            }
            StreamEffect::Data { ref data, .. } if purpose == StreamPurpose::FileObject => {
                let pending = self
                    .pending_file_objects
                    .get_mut(&stream_id)
                    .ok_or(ClientRuntimeError::ProtocolViolation)?;
                if pending.bytes.len() as u64 + data.len() as u64 > pending.declared_size {
                    return Err(ClientRuntimeError::ProtocolViolation);
                }
                pending.bytes.extend_from_slice(data);
                let credit = generated::StreamCredit {
                    stream_id,
                    additional_bytes: data.len() as u64,
                };
                self.streams
                    .process(StreamPeer::Remote, StreamMessage::Credit(credit), now_ms)
                    .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
                self.queue_stream(StreamMessage::Credit(credit));
            }
            StreamEffect::Data { ref data, .. } if purpose == StreamPurpose::GraphicsBlob => {
                let pending = self
                    .pending_graphics
                    .get_mut(&stream_id)
                    .ok_or(ClientRuntimeError::ProtocolViolation)?;
                if pending.bytes.len() as u64 + data.len() as u64 > pending.declared_size {
                    return Err(ClientRuntimeError::ProtocolViolation);
                }
                pending.bytes.extend_from_slice(data);
                let credit = generated::StreamCredit {
                    stream_id,
                    additional_bytes: data.len() as u64,
                };
                self.streams
                    .process(StreamPeer::Remote, StreamMessage::Credit(credit), now_ms)
                    .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
                self.queue_stream(StreamMessage::Credit(credit));
            }
            StreamEffect::Data { .. } => {}
            StreamEffect::Finalize { .. } if purpose == StreamPurpose::ClipboardBlob => {
                let pending = self
                    .pending_clipboard_downloads
                    .get(&stream_id)
                    .ok_or(ClientRuntimeError::ProtocolViolation)?;
                if pending.bytes.len() as u64 != pending.offer.declared_size
                    || Sha256::digest(&pending.bytes).as_slice() != pending.offer.sha256.as_slice()
                    || !valid_image_signature(&pending.offer.media_type, &pending.bytes)
                    || self
                        .clipboard_objects
                        .contains_key(&pending.offer.object_id)
                {
                    return Err(ClientRuntimeError::ProtocolViolation);
                }
                let complete = generated::StreamComplete { stream_id };
                self.streams
                    .process(
                        StreamPeer::Remote,
                        StreamMessage::Complete(complete),
                        now_ms,
                    )
                    .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
                let pending = self
                    .pending_clipboard_downloads
                    .remove(&stream_id)
                    .ok_or(ClientRuntimeError::ProtocolViolation)?;
                self.clipboard_objects.insert(
                    pending.offer.object_id.clone(),
                    ClipboardObject {
                        offer: pending.offer,
                        bytes: pending.bytes,
                    },
                );
                self.queue_stream(StreamMessage::Complete(complete));
            }
            StreamEffect::Finalize { .. } if purpose == StreamPurpose::FileObject => {
                let pending = self
                    .pending_file_objects
                    .get(&stream_id)
                    .ok_or(ClientRuntimeError::ProtocolViolation)?;
                if pending.bytes.len() as u64 != pending.declared_size
                    || Sha256::digest(&pending.bytes).as_slice() != pending.sha256
                    || self.file_objects.contains_key(&pending.object_id)
                {
                    return Err(ClientRuntimeError::ProtocolViolation);
                }
                let complete = generated::StreamComplete { stream_id };
                self.streams
                    .process(
                        StreamPeer::Remote,
                        StreamMessage::Complete(complete),
                        now_ms,
                    )
                    .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
                let pending = self
                    .pending_file_objects
                    .remove(&stream_id)
                    .ok_or(ClientRuntimeError::ProtocolViolation)?;
                self.file_objects.insert(
                    pending.object_id,
                    ReceivedFileObject {
                        media_type: pending.media_type,
                        bytes: pending.bytes,
                    },
                );
                self.queue_stream(StreamMessage::Complete(complete));
            }
            StreamEffect::Finalize { .. } => {
                let pending = self
                    .pending_graphics
                    .get(&stream_id)
                    .ok_or(ClientRuntimeError::ProtocolViolation)?;
                if pending.bytes.len() as u64 != pending.declared_size
                    || self.graphics_objects.contains_key(&pending.object_id)
                {
                    return Err(ClientRuntimeError::ProtocolViolation);
                }
                let complete = generated::StreamComplete { stream_id };
                self.streams
                    .process(
                        StreamPeer::Remote,
                        StreamMessage::Complete(complete),
                        now_ms,
                    )
                    .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
                let pending = self
                    .pending_graphics
                    .remove(&stream_id)
                    .ok_or(ClientRuntimeError::ProtocolViolation)?;
                if self.graphics_object_referenced(&pending.object_id) {
                    self.graphics_objects
                        .insert(pending.object_id.clone(), pending.bytes);
                    self.pending_presentation_objects.insert(pending.object_id);
                } else {
                    self.graphics_reserved_bytes = self
                        .graphics_reserved_bytes
                        .saturating_sub(pending.declared_size);
                }
                self.queue_stream(StreamMessage::Complete(complete));
            }
            StreamEffect::Released(_) if purpose == StreamPurpose::FileObject => {
                self.release_file_stream(stream_id)
            }
            StreamEffect::Released(_) if purpose == StreamPurpose::GraphicsBlob => {
                self.release_graphics_stream(stream_id)
            }
            StreamEffect::Released(_) if purpose == StreamPurpose::ClipboardBlob => {
                self.release_clipboard_stream(stream_id, None)
            }
            StreamEffect::Released(_) | StreamEffect::None | StreamEffect::LateIgnored => {}
        }
        if purpose == StreamPurpose::PortConnect {
            self.record_port_event(&original, &effect)?;
        }
        Ok(())
    }

    fn prepare_file_stream(
        &mut self,
        stream_id: u64,
        open: &generated::StreamOpen,
        purpose: &stream::PurposeSpec,
    ) -> Result<(), ClientRuntimeError> {
        if self.requested_role != Role::FullApp
            || !self
                .granted_capabilities
                .contains(&(Capability::ArtifactReceive as i32))
            || open.direction != generated::StreamDirection::ServerToClient as i32
        {
            return Err(ClientRuntimeError::PermissionDenied);
        }
        let Some(generated::stream_open::Purpose::FileObject(file)) = &open.purpose else {
            return Err(ClientRuntimeError::ProtocolViolation);
        };
        let sha256: [u8; 32] = file
            .sha256
            .as_slice()
            .try_into()
            .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
        if self.streams.contains_id(stream_id)
            || !valid_file_object_id(&file.object_id)
            || !valid_file_media_type(&file.media_type)
            || !(1..=MAX_FILE_BYTES).contains(&file.declared_size)
            || purpose.declared_length != Some(file.declared_size)
            || purpose.expected_sha256 != Some(sha256)
            || self.file_objects.len() + self.pending_file_objects.len() >= MAX_FILE_OBJECTS
            || self.file_objects.contains_key(&file.object_id)
            || self
                .pending_file_objects
                .values()
                .any(|pending| pending.object_id == file.object_id)
            || self
                .file_reserved_bytes
                .checked_add(file.declared_size)
                .is_none_or(|total| total > MAX_FILE_BYTES)
        {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        self.file_reserved_bytes += file.declared_size;
        self.pending_file_objects.insert(
            stream_id,
            PendingFileObject {
                object_id: file.object_id.clone(),
                media_type: file.media_type.clone(),
                declared_size: file.declared_size,
                sha256,
                bytes: Vec::new(),
            },
        );
        Ok(())
    }

    fn prepare_clipboard_download(
        &mut self,
        stream_id: u64,
        open: &generated::StreamOpen,
        purpose: &stream::PurposeSpec,
    ) -> Result<(), ClientRuntimeError> {
        if self.requested_role != Role::FullApp
            || !self
                .granted_capabilities
                .contains(&(Capability::ClipboardReadMedia as i32))
            || open.direction != generated::StreamDirection::ServerToClient as i32
        {
            return Err(ClientRuntimeError::PermissionDenied);
        }
        let Some(generated::stream_open::Purpose::ClipboardBlob(blob)) = &open.purpose else {
            return Err(ClientRuntimeError::ProtocolViolation);
        };
        let offer = generated::ClipboardOffer {
            object_id: blob.object_id.clone(),
            media_type: blob.media_type.clone(),
            declared_size: blob.declared_size,
            sha256: blob.sha256.clone(),
            text: None,
        };
        if !valid_media_offer(&offer)
            || self.clipboard_objects.len() + self.pending_clipboard_downloads.len()
                >= MAX_CLIPBOARD_OBJECTS
            || purpose.declared_length != Some(offer.declared_size)
            || self.clipboard_objects.contains_key(&offer.object_id)
            || self
                .pending_clipboard_downloads
                .values()
                .any(|p| p.offer.object_id == offer.object_id)
            || self
                .clipboard_reserved_bytes
                .checked_add(offer.declared_size)
                .is_none_or(|n| n > MAX_CLIPBOARD_CACHE_BYTES)
        {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        self.clipboard_reserved_bytes += offer.declared_size;
        self.pending_clipboard_downloads.insert(
            stream_id,
            PendingClipboardDownload {
                offer,
                bytes: Vec::new(),
            },
        );
        Ok(())
    }

    fn add_clipboard_upload_credit(
        &mut self,
        stream_id: u64,
        credit: u64,
        now_ms: u64,
    ) -> Result<(), ClientRuntimeError> {
        let pending = self
            .pending_clipboard_uploads
            .get_mut(&stream_id)
            .ok_or(ClientRuntimeError::ProtocolViolation)?;
        pending.credit = pending
            .credit
            .checked_add(credit)
            .ok_or(ClientRuntimeError::Transport)?;
        loop {
            let (object_id, offset, credit, half_closed, finished) = {
                let p = self
                    .pending_clipboard_uploads
                    .get(&stream_id)
                    .ok_or(ClientRuntimeError::ProtocolViolation)?;
                (
                    p.object_id.clone(),
                    p.offset,
                    p.credit,
                    p.half_closed,
                    p.finished,
                )
            };
            if finished
                || credit == 0
                    && offset
                        < self
                            .clipboard_objects
                            .get(&object_id)
                            .ok_or(ClientRuntimeError::ProtocolViolation)?
                            .bytes
                            .len()
            {
                break;
            }
            let object = self
                .clipboard_objects
                .get(&object_id)
                .ok_or(ClientRuntimeError::ProtocolViolation)?;
            let message = if offset < object.bytes.len() {
                let count = (object.bytes.len() - offset)
                    .min(MAX_STREAM_DATA)
                    .min(usize::try_from(credit).unwrap_or(usize::MAX));
                StreamMessage::Data(generated::StreamData {
                    stream_id,
                    offset: offset as u64,
                    data: object.bytes[offset..offset + count].to_vec(),
                })
            } else if !half_closed {
                StreamMessage::HalfClose(generated::StreamHalfClose {
                    stream_id,
                    direction: generated::HalfCloseDirection::SenderToReceiver as i32,
                })
            } else {
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id,
                    final_length: Some(object.bytes.len() as u64),
                    sha256: Some(object.offer.sha256.clone()),
                })
            };
            self.streams
                .process(StreamPeer::Remote, message.clone(), now_ms)
                .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
            let pending = self
                .pending_clipboard_uploads
                .get_mut(&stream_id)
                .ok_or(ClientRuntimeError::ProtocolViolation)?;
            match &message {
                StreamMessage::Data(data) => {
                    pending.offset += data.data.len();
                    pending.credit -= data.data.len() as u64;
                }
                StreamMessage::HalfClose(_) => pending.half_closed = true,
                StreamMessage::Finish(_) => pending.finished = true,
                _ => unreachable!(),
            }
            self.queue_stream(message);
            if self
                .pending_clipboard_uploads
                .get(&stream_id)
                .is_some_and(|p| p.finished)
            {
                break;
            }
        }
        Ok(())
    }

    fn release_artifact_upload(&mut self, stream_id: u64, error: Option<generated::Error>) {
        if let Some(pending) = self.pending_artifact_uploads.remove(&stream_id) {
            let result = if error.is_some() {
                ArtifactUploadResult::Aborted {
                    stream_id,
                    object_id: pending.object_id,
                    error,
                }
            } else {
                ArtifactUploadResult::Complete {
                    stream_id,
                    object_id: pending.object_id,
                }
            };
            self.artifact_upload_results.push_back(result);
        }
    }

    fn clear_artifact_uploads(&mut self, code: generated::ErrorCode) {
        let ids = self
            .pending_artifact_uploads
            .keys()
            .copied()
            .collect::<Vec<_>>();
        for stream_id in ids {
            let _ = self.abort_artifact_upload(stream_id, code);
        }
        self.artifact_queued_bytes = 0;
    }

    fn release_clipboard_stream(&mut self, stream_id: u64, error: Option<generated::Error>) {
        if let Some(download) = self.pending_clipboard_downloads.remove(&stream_id) {
            self.clipboard_reserved_bytes = self
                .clipboard_reserved_bytes
                .saturating_sub(download.offer.declared_size);
        }
        if let Some(upload) = self.pending_clipboard_uploads.remove(&stream_id) {
            let object = self.clipboard_objects.remove(&upload.object_id);
            if let Some(object) = object.as_ref() {
                self.clipboard_reserved_bytes = self
                    .clipboard_reserved_bytes
                    .saturating_sub(object.bytes.len() as u64);
            }
            if let Some(request_id) = upload.request_id {
                let result = match error {
                    Some(error) => Err(error),
                    None => object.map(|object| Some(object.offer)).ok_or_else(|| {
                        clipboard_error(
                            generated::ErrorCode::NotFound,
                            "clipboard object unavailable",
                        )
                    }),
                };
                self.complete_clipboard_effect(request_id, result);
            }
        }
    }

    fn prepare_graphics_stream(
        &mut self,
        stream_id: u64,
        purpose: &stream::PurposeSpec,
    ) -> Result<(), ClientRuntimeError> {
        let object_id = purpose
            .sender_object_id
            .clone()
            .ok_or(ClientRuntimeError::ProtocolViolation)?;
        let declared_size = purpose
            .declared_length
            .ok_or(ClientRuntimeError::ProtocolViolation)?;
        if self.streams.contains_id(stream_id)
            || self.requested_role != Role::FullApp
            || !self
                .granted_capabilities
                .contains(&(Capability::ArtifactReceive as i32))
            || declared_size > MAX_GRAPHICS_BLOB_BYTES
            || self.graphics_objects.contains_key(&object_id)
            || self
                .pending_graphics
                .values()
                .any(|pending| pending.object_id == object_id)
            || self
                .graphics_reserved_bytes
                .checked_add(declared_size)
                .is_none_or(|total| {
                    total > MAX_CLIENT_GRAPHICS_BYTES || total > MAX_ATTACHMENT_GRAPHICS_BYTES
                })
        {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        self.graphics_reserved_bytes += declared_size;
        self.pending_graphics.insert(
            stream_id,
            PendingGraphicsObject {
                object_id,
                declared_size,
                bytes: Vec::new(),
            },
        );
        Ok(())
    }

    fn record_port_event(
        &mut self,
        message: &StreamMessage,
        effect: &StreamEffect,
    ) -> Result<(), ClientRuntimeError> {
        let stream_id = message.stream_id();
        let event = match message {
            StreamMessage::Open(_) => ClientStreamEvent::Opened {
                stream_id,
                port: self
                    .port_purposes
                    .get(&stream_id)
                    .cloned()
                    .ok_or(ClientRuntimeError::ProtocolViolation)?,
            },
            StreamMessage::Accept(value) => ClientStreamEvent::Accepted {
                stream_id,
                initial_credit_bytes: value.initial_credit_bytes,
            },
            StreamMessage::Data(value) => ClientStreamEvent::Data {
                stream_id,
                offset: value.offset,
                data: value.data.clone(),
            },
            StreamMessage::Credit(value) => ClientStreamEvent::Credit {
                stream_id,
                additional_bytes: value.additional_bytes,
            },
            StreamMessage::HalfClose(value) => ClientStreamEvent::HalfClosed {
                stream_id,
                direction: value.direction,
            },
            StreamMessage::Abort(value) => ClientStreamEvent::Aborted {
                stream_id,
                error: value.error.clone(),
            },
            StreamMessage::Finish(_) | StreamMessage::Complete(_) => {
                if !matches!(effect, StreamEffect::Released(_)) {
                    return Ok(());
                }
                ClientStreamEvent::Released { stream_id }
            }
        };
        let released = matches!(effect, StreamEffect::Released(_));
        let needed =
            1 + usize::from(released && !matches!(event, ClientStreamEvent::Released { .. }));
        if self.stream_effects.len() + needed > MAX_CLIENT_STREAM_EFFECTS {
            return Err(ClientRuntimeError::Transport);
        }
        self.stream_effects.push_back(event);
        if released {
            if !matches!(
                self.stream_effects.back(),
                Some(ClientStreamEvent::Released { .. })
            ) {
                self.stream_effects
                    .push_back(ClientStreamEvent::Released { stream_id });
            }
            self.port_purposes.remove(&stream_id);
        }
        Ok(())
    }

    fn queue_stream(&mut self, message: StreamMessage) {
        let body = message.into_body();
        let envelope = self.outbound(body);
        self.stream_outbound.push_back(envelope);
    }

    fn release_file_stream(&mut self, stream_id: u64) {
        if let Some(pending) = self.pending_file_objects.remove(&stream_id) {
            self.file_reserved_bytes = self
                .file_reserved_bytes
                .saturating_sub(pending.declared_size);
        }
    }

    fn release_graphics_stream(&mut self, stream_id: u64) {
        if let Some(pending) = self.pending_graphics.remove(&stream_id) {
            self.graphics_reserved_bytes = self
                .graphics_reserved_bytes
                .saturating_sub(pending.declared_size);
        }
    }

    fn retain_referenced_graphics(&mut self) {
        let referenced: HashSet<_> = self
            .presentation
            .graphics()
            .iter()
            .map(|placement| placement.object_id.as_str())
            .collect();
        self.graphics_objects.retain(|object_id, bytes| {
            let keep = referenced.contains(object_id.as_str());
            if !keep {
                self.graphics_reserved_bytes = self
                    .graphics_reserved_bytes
                    .saturating_sub(bytes.len() as u64);
            }
            keep
        });
        self.pending_presentation_objects.clear();
    }

    fn clear_file_objects(&mut self) {
        for stream_id in self
            .pending_file_objects
            .keys()
            .copied()
            .collect::<Vec<_>>()
        {
            if let Some((abort, _)) = self
                .streams
                .abort_local(stream_id, generated::ErrorCode::Cancelled)
            {
                self.queue_stream(StreamMessage::Abort(abort));
            }
        }
        self.pending_file_objects.clear();
        self.file_objects.clear();
        self.file_reserved_bytes = 0;
    }

    fn clear_clipboard(&mut self) {
        let stream_ids = self
            .pending_clipboard_downloads
            .keys()
            .chain(self.pending_clipboard_uploads.keys())
            .copied()
            .collect::<Vec<_>>();
        for stream_id in stream_ids {
            if let Some((abort, _)) = self
                .streams
                .abort_local(stream_id, generated::ErrorCode::Cancelled)
            {
                self.queue_stream(StreamMessage::Abort(abort));
            }
        }
        self.pending_clipboard_downloads.clear();
        self.pending_clipboard_uploads.clear();
        self.clipboard_objects.clear();
        self.clipboard_reserved_bytes = 0;
    }

    fn clear_graphics(&mut self) {
        for stream_id in self.pending_graphics.keys().copied().collect::<Vec<_>>() {
            if let Some((abort, _)) = self
                .streams
                .abort_local(stream_id, generated::ErrorCode::Cancelled)
            {
                self.queue_stream(StreamMessage::Abort(abort));
            }
        }
        self.pending_graphics.clear();
        self.graphics_objects.clear();
        self.pending_presentation_objects.clear();
        self.graphics_reserved_bytes = 0;
    }

    fn require_capability(&self, capability: Capability) -> Result<(), ClientRuntimeError> {
        if self.draining {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        if !self.granted_capabilities.contains(&(capability as i32)) {
            return Err(ClientRuntimeError::PermissionDenied);
        }
        Ok(())
    }

    fn outbound(&mut self, body: envelope::Body) -> Envelope {
        let message_id = self.next_client_message_id;
        self.next_client_message_id = self.next_client_message_id.saturating_add(1);
        Envelope {
            protocol_major: 1,
            protocol_minor: 0,
            server_instance_id: self.server_instance_id.map(Vec::from).unwrap_or_default(),
            attachment_id: self.attachment_id.to_vec(),
            message_id,
            priority: core::body_priority(&body) as i32,
            body: Some(body),
        }
    }

    fn apply_client_effect(
        &mut self,
        effect: generated::ClientEffect,
    ) -> Result<(), ClientRuntimeError> {
        use generated::client_effect::Effect;
        if self.requested_role != Role::FullApp {
            return Err(ClientRuntimeError::PermissionDenied);
        }
        let capability = Capability::try_from(effect.required_capability)
            .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
        if effect.request_id == 0
            || effect.initiating_principal.is_none()
            || effect.workspace_id.is_empty()
            || effect.pane_id.is_empty()
            || effect.ownership_generation == 0
            || effect.target_attachment_id.as_slice() != self.attachment_id
            || !self.granted_capabilities.contains(&(capability as i32))
        {
            return Err(ClientRuntimeError::PermissionDenied);
        }
        let request_id = effect.request_id;
        let initiating_principal = effect.initiating_principal;
        let workspace_id = effect.workspace_id;
        let pane_id = effect.pane_id;
        let ownership_generation = effect.ownership_generation;
        let target_attachment_id = effect.target_attachment_id;
        if self.principal.as_ref() != initiating_principal.as_ref()
            || !self.effect_target_is_current(&workspace_id, &pane_id, ownership_generation)
        {
            return Err(ClientRuntimeError::PermissionDenied);
        }
        let value = effect.effect.ok_or(ClientRuntimeError::ProtocolViolation)?;
        let required = match &value {
            Effect::BrowserOpen(_) => Capability::BrowserOpen,
            Effect::Clipboard(_) => capability,
            Effect::WindowTitle(_) | Effect::Notification(_) => Capability::RuntimeMutate,
        };
        if capability != required {
            return Err(ClientRuntimeError::PermissionDenied);
        }
        match value {
            Effect::BrowserOpen(target) => {
                if target.workspace_id != workspace_id
                    || target.pane_id != pane_id
                    || target.ownership_generation != ownership_generation
                    || target.target_attachment_id != target_attachment_id
                {
                    return Err(ClientRuntimeError::PermissionDenied);
                }
                self.queue_host_effect(ClientHostEffect::BrowserOpen { request_id, target })?;
            }
            Effect::Notification(notification) => {
                if !valid_host_effect_text(&notification.title, false)
                    || !valid_host_effect_text(&notification.body, true)
                    || !valid_host_effect_text(&notification.level, true)
                {
                    return Err(ClientRuntimeError::ProtocolViolation);
                }
                self.queue_host_effect(ClientHostEffect::Notification {
                    request_id,
                    notification,
                })?
            }
            Effect::WindowTitle(value) => {
                if value
                    .title
                    .as_deref()
                    .is_some_and(|title| !valid_host_effect_text(title, true))
                {
                    return Err(ClientRuntimeError::ProtocolViolation);
                }
                self.presentation_state.window_title = Some(value.title);
                self.queue_client_effect_result(request_id, Ok(()));
            }
            Effect::Clipboard(request) => {
                if request.workspace_id != workspace_id
                    || request.pane_id != pane_id
                    || request.ownership_generation != ownership_generation
                    || request.target_attachment_id != target_attachment_id
                    || !valid_clipboard_effect(capability, &request)
                {
                    return Err(ClientRuntimeError::PermissionDenied);
                }
                self.queue_host_effect(ClientHostEffect::Clipboard {
                    request_id,
                    capability,
                    request,
                })?;
            }
        }
        Ok(())
    }

    fn effect_target_is_current(&self, workspace_id: &str, pane_id: &str, generation: u64) -> bool {
        let Some(generated::snapshot::Value::Session(session)) =
            self.runtime_state.value(Domain::Session)
        else {
            return false;
        };
        if session.focused_workspace_id.as_deref() != Some(workspace_id) {
            return false;
        }
        let Some(generated::snapshot::Value::Workspaces(workspaces)) =
            self.runtime_state.value(Domain::Workspaces)
        else {
            return false;
        };
        let Some(tab_id) = workspaces
            .workspaces
            .iter()
            .find(|w| w.workspace_id == workspace_id)
            .and_then(|w| w.focused_tab_id.as_deref())
        else {
            return false;
        };
        let Some(generated::snapshot::Value::Tabs(tabs)) = self.runtime_state.value(Domain::Tabs)
        else {
            return false;
        };
        if tabs
            .tabs
            .iter()
            .find(|t| t.tab_id == tab_id && t.workspace_id == workspace_id)
            .and_then(|t| t.focused_pane_id.as_deref())
            != Some(pane_id)
        {
            return false;
        }
        matches!(self.runtime_state.value(Domain::Panes), Some(generated::snapshot::Value::Panes(panes)) if panes.panes.iter().any(|p| p.pane_id == pane_id && p.workspace_id == workspace_id && p.ownership_generation == generation && p.focused))
    }

    fn queue_host_effect(&mut self, effect: ClientHostEffect) -> Result<(), ClientRuntimeError> {
        let request_id = effect.request_id();
        if self.pending_host_effects.len() >= MAX_CLIENT_HOST_EFFECTS
            || !self.pending_host_effects.insert(request_id)
        {
            return Err(ClientRuntimeError::Transport);
        }
        self.host_effects.push_back(effect);
        Ok(())
    }

    fn queue_client_effect_result(
        &mut self,
        request_id: u64,
        result: Result<(), generated::Error>,
    ) {
        let envelope = self.client_effect_result(request_id, result);
        self.stream_outbound.push_back(envelope);
    }

    fn client_effect_result(
        &mut self,
        request_id: u64,
        result: Result<(), generated::Error>,
    ) -> Envelope {
        use generated::client_effect_result::Outcome;
        let outcome = match result {
            Ok(()) => Outcome::Success(generated::EmptyResult {}),
            Err(error) => Outcome::Error(error),
        };
        self.outbound(envelope::Body::ClientEffectResult(
            generated::ClientEffectResult {
                request_id,
                outcome: Some(outcome),
            },
        ))
    }

    fn clear_host_effects(&mut self) {
        self.host_effects.clear();
        self.pending_host_effects.clear();
    }

    fn apply_presentation_control(
        &mut self,
        control: PresentationControl,
    ) -> Result<(), ClientRuntimeError> {
        if self.requested_role != Role::FullApp {
            return Err(ClientRuntimeError::PermissionDenied);
        }
        match control
            .control
            .ok_or(ClientRuntimeError::ProtocolViolation)?
        {
            presentation_control::Control::MouseCapture(value) => {
                self.set_mouse_capture(value.enabled)
            }
            presentation_control::Control::KeybindingConfig(value) => {
                self.presentation_state.keybinding_revision = value.revision
            }
            presentation_control::Control::InputSource(value) => {
                self.set_input_source(value.name)?
            }
            presentation_control::Control::SoundConfig(value) => {
                self.set_sound_config(value.revision, value.enabled)?
            }
            _ => return Err(ClientRuntimeError::ProtocolViolation),
        }
        Ok(())
    }

    fn set_mouse_capture(&mut self, enabled: bool) {
        if self.presentation_state.mouse_capture != enabled
            || self.presentation_state.mouse_capture_revision == 0
        {
            self.presentation_state.mouse_capture = enabled;
            self.presentation_state.mouse_capture_revision = self
                .presentation_state
                .mouse_capture_revision
                .saturating_add(1);
        }
    }

    fn set_input_source(&mut self, name: String) -> Result<(), ClientRuntimeError> {
        if !matches!(name.as_str(), "ascii" | "restore") {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        if self.presentation_state.input_source != name {
            self.presentation_state.input_source = name;
            self.presentation_state.input_source_revision = self
                .presentation_state
                .input_source_revision
                .saturating_add(1);
        }
        Ok(())
    }

    fn set_sound_config(
        &mut self,
        revision: String,
        enabled: bool,
    ) -> Result<(), ClientRuntimeError> {
        if revision != "reload" {
            return Err(ClientRuntimeError::ProtocolViolation);
        }
        if self.presentation_state.sound_revision != revision
            || self.presentation_state.sound_enabled != enabled
            || self.presentation_state.sound_control_revision == 0
        {
            self.presentation_state.sound_revision = revision;
            self.presentation_state.sound_enabled = enabled;
            self.presentation_state.sound_control_revision = self
                .presentation_state
                .sound_control_revision
                .saturating_add(1);
        }
        Ok(())
    }
}

fn valid_host_effect_text(value: &str, allow_empty: bool) -> bool {
    (allow_empty || !value.is_empty())
        && value.len() <= 4_096
        && !value.chars().any(char::is_control)
}

fn valid_clipboard_effect(capability: Capability, request: &generated::ClipboardRequest) -> bool {
    use generated::OperationCode::*;
    let operation = match capability {
        Capability::ClipboardReadText if request.offer.is_none() && request.object_id.is_none() => {
            OperationClipboardReadText
        }
        Capability::ClipboardReadText => OperationClipboardContentRequestText,
        Capability::ClipboardWriteText => OperationClipboardWriteText,
        Capability::ClipboardReadMedia
            if request.offer.is_none() && request.object_id.is_none() =>
        {
            OperationClipboardReadMedia
        }
        Capability::ClipboardReadMedia => OperationClipboardContentRequestMedia,
        Capability::ClipboardWriteMedia => OperationClipboardWriteMedia,
        _ => return false,
    };
    super::operation::valid_clipboard_request(operation, request)
}

fn valid_file_object_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_file_media_type(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_FILE_MEDIA_TYPE_BYTES
        && !value.chars().any(char::is_control)
}

fn valid_media_offer(offer: &generated::ClipboardOffer) -> bool {
    offer.text.is_none()
        && offer.object_id.len() == 64
        && offer
            .object_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && matches!(
            offer.media_type.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp"
        )
        && (1..=MAX_CLIPBOARD_MEDIA_BYTES).contains(&offer.declared_size)
        && offer.sha256.len() == 32
}

fn valid_image_signature(media_type: &str, bytes: &[u8]) -> bool {
    match media_type {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes[8..12] == *b"WEBP",
        "image/bmp" => bytes.starts_with(b"BM"),
        _ => false,
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(
        String::with_capacity(bytes.len() * 2),
        |mut output, byte| {
            let _ = write!(output, "{byte:02x}");
            output
        },
    )
}

fn clipboard_error(code: generated::ErrorCode, detail: &str) -> generated::Error {
    generated::Error {
        code: code as i32,
        detail: detail.chars().take(256).collect(),
    }
}

#[derive(Clone, Debug)]
pub(crate) struct InitialHandshake {
    attachment_id: [u8; 16],
    hello: ClientHello,
}

impl InitialHandshake {
    pub(crate) fn attachment_id(&self) -> [u8; 16] {
        self.attachment_id
    }

    pub(crate) fn requested_role(&self) -> Option<Role> {
        Role::try_from(self.hello.requested_role).ok()
    }

    pub(crate) fn reconnect_present(&self) -> bool {
        self.hello.reconnect.is_some()
    }
}

/// Performs only the blocking transport read and wire validation for an initial hello.
pub(crate) fn read_initial_handshake(
    connection: &mut LocalConnection,
) -> Result<InitialHandshake, ClientRuntimeError> {
    let envelope = connection
        .read_envelope()
        .map_err(|_| ClientRuntimeError::Transport)?
        .ok_or(ClientRuntimeError::InvalidHandshake)?;
    initial_handshake_from_envelope(envelope)
}

/// Applies the canonical initial ClientHello wire validation to one decoded envelope.
pub(crate) fn initial_handshake_from_envelope(
    envelope: Envelope,
) -> Result<InitialHandshake, ClientRuntimeError> {
    if envelope.protocol_major != 1
        || envelope.message_id != 1
        || envelope.attachment_id.len() != 16
        || envelope.attachment_id.iter().all(|byte| *byte == 0)
        || !envelope.server_instance_id.iter().all(|byte| *byte == 0)
        || envelope.priority != Priority::ResponseState as i32
    {
        return Err(ClientRuntimeError::InvalidHandshake);
    }
    let attachment_id = envelope
        .attachment_id
        .as_slice()
        .try_into()
        .map_err(|_| ClientRuntimeError::InvalidHandshake)?;
    let Some(envelope::Body::ClientHello(hello)) = envelope.body else {
        return Err(ClientRuntimeError::InvalidHandshake);
    };
    Ok(InitialHandshake {
        attachment_id,
        hello,
    })
}

/// Performs the canonical runtime transition and returns the response for transport delivery.
pub(crate) fn activate_initial_handshake<C: Clock + 'static>(
    runtime: &mut CanonicalRuntime<C>,
    handshake: &InitialHandshake,
    principal: &VerifiedPrincipal,
    requested_domains: &[(Domain, u64)],
    baseline: PresentationBaseline,
    limits: generated::LinkLimits,
) -> Result<Envelope, ClientRuntimeError> {
    let attachment_id = handshake.attachment_id;
    runtime
        .admit_attachment(attachment_id, principal.clone())
        .and_then(|_| {
            runtime.negotiate_attachment(attachment_id, &handshake.hello, principal, limits)
        })
        .map_err(runtime_error)?;
    let role = runtime
        .attachment_role(attachment_id)
        .map_err(runtime_error)?;
    let allowed_domains = ROLE_DOMAINS
        .iter()
        .find_map(|(candidate, domains)| (*candidate == role as i32).then_some(*domains))
        .ok_or(ClientRuntimeError::PermissionDenied)?;
    let requested_domains: Vec<_> = requested_domains
        .iter()
        .copied()
        .filter(|(domain, _)| allowed_domains.contains(&(*domain as i32)))
        .collect();
    if let Some(proof) = handshake.hello.reconnect.as_ref() {
        runtime
            .accept_reconnect_with_presentation(attachment_id, proof, &requested_domains, baseline)
            .map_err(reconnect_runtime_error)?;
    } else {
        runtime
            .activate_attachment_with_presentation(attachment_id, &requested_domains, baseline)
            .map_err(runtime_error)?;
    }
    let hello = runtime
        .server_hello(attachment_id, product_identity())
        .map_err(runtime_error)?;
    let (server_instance_id, _) = runtime
        .attachment_envelope_identity(attachment_id)
        .map_err(runtime_error)?;
    Ok(Envelope {
        protocol_major: 1,
        protocol_minor: 0,
        server_instance_id: server_instance_id.to_vec(),
        attachment_id: attachment_id.to_vec(),
        message_id: 1,
        priority: Priority::ResponseState as i32,
        body: Some(envelope::Body::ServerHello(hello)),
    })
}

pub fn serve_initial_handshake<C: Clock + 'static>(
    connection: &mut LocalConnection,
    runtime: &mut CanonicalRuntime<C>,
    requested_domains: &[(Domain, u64)],
    baseline: PresentationBaseline,
    limits: generated::LinkLimits,
) -> Result<[u8; 16], ClientRuntimeError> {
    let handshake = read_initial_handshake(connection)?;
    let attachment_id = handshake.attachment_id();
    let server_hello = activate_initial_handshake(
        runtime,
        &handshake,
        connection.verified_principal(),
        requested_domains,
        baseline,
        limits,
    )?;
    connection
        .write_envelope(&server_hello)
        .map_err(|_| ClientRuntimeError::Transport)?;
    Ok(attachment_id)
}

pub fn flush_server_outbound<C: Clock + 'static>(
    connection: &mut LocalConnection,
    runtime: &mut CanonicalRuntime<C>,
    attachment_id: [u8; 16],
) -> Result<usize, ClientRuntimeError> {
    let mut count = 0;
    while let Some(bytes) = runtime.writer_dequeue(attachment_id) {
        let envelope = generated::Envelope::decode(bytes.as_slice())
            .map_err(|_| ClientRuntimeError::ProtocolViolation)?;
        connection
            .write_envelope(&envelope)
            .map_err(|_| ClientRuntimeError::Transport)?;
        count += 1;
    }
    Ok(count)
}

fn runtime_error(error: RuntimeError) -> ClientRuntimeError {
    match error {
        RuntimeError::PermissionDenied => ClientRuntimeError::PermissionDenied,
        RuntimeError::BaselineRequired => ClientRuntimeError::BaselineRequired,
        _ => ClientRuntimeError::ProtocolViolation,
    }
}

fn reconnect_runtime_error(error: RuntimeError) -> ClientRuntimeError {
    match error {
        RuntimeError::InvalidArgument
        | RuntimeError::FailedPrecondition
        | RuntimeError::NotFound => ClientRuntimeError::InvalidReconnect,
        _ => runtime_error(error),
    }
}

fn product_identity() -> ProductIdentity {
    ProductIdentity {
        version: crate::build_info::version(),
        build_id: crate::build_info::build_id()
            .unwrap_or(crate::build_info::BASE_VERSION)
            .into(),
        target_triple: crate::build_info::TARGET_TRIPLE.into(),
        channel: crate::build_info::channel().into(),
        protocol_major_min: 1,
        protocol_major_max: 1,
        protocol_minor_max: 0,
    }
}

pub fn production_limits() -> generated::LinkLimits {
    generated::LinkLimits {
        max_frame_bytes: core::MAX_FRAME_BYTES as u32,
        max_stream_chunk_bytes: core::MAX_STREAM_CHUNK_BYTES as u32,
        max_in_flight_requests: core::MAX_REQUESTS as u32,
        max_streams: core::MAX_STREAMS as u32,
        max_mapped_ports: core::MAX_PORTS as u32,
        max_subscriptions: 64,
        max_reliable_messages: core::MAX_RELIABLE_MESSAGES as u32,
        max_reliable_bytes: core::MAX_RELIABLE_BYTES as u32,
        max_inbound_bytes: core::MAX_INBOUND_BYTES as u32,
        default_receive_credit_bytes: core::MAX_STREAM_CHUNK_BYTES as u32,
        state_delta_retention: 1024,
        idle_ping_ms: core::IDLE_PING.as_millis() as u32,
        pong_timeout_ms: core::PONG_TIMEOUT.as_millis() as u32,
        slow_consumer_ms: core::SLOW_CONSUMER_TIMEOUT.as_millis() as u32,
        stream_idle_timeout_ms: 30_000,
        artifact_absolute_timeout_ms: 300_000,
    }
}

fn valid_input_event(event: &generated::InputEvent) -> bool {
    use generated::input_event::Event;
    match event.event.as_ref() {
        Some(Event::Key(value)) => !value.key.is_empty() && value.key.len() <= 128,
        Some(Event::Mouse(value)) => value.action.len() <= 64,
        Some(Event::Paste(value)) => value.text.len() <= 1024 * 1024,
        Some(Event::Focus(_)) => true,
        Some(Event::Raw(value)) => !value.data.is_empty() && value.data.len() <= 1024 * 1024,
        Some(Event::Scroll(_)) => true,
        Some(Event::Resize(value)) => value
            .dimensions
            .as_ref()
            .is_some_and(|dimensions| dimensions.columns != 0 && dimensions.rows != 0),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::axis_link_v1::generated::{
        input_event, presentation_baseline, presentation_frame, Cell, CellRun, Dimensions,
        PresentationFrame, RawInput, SemanticGrid, SemanticPatch,
    };
    use crate::protocol::axis_link_v1::request::ManualClock;

    #[test]
    fn production_product_identity_uses_exact_build_values() {
        let product = product_identity();
        assert_eq!(product.version, crate::build_info::version());
        assert_eq!(
            product.build_id,
            crate::build_info::build_id().unwrap_or(crate::build_info::BASE_VERSION)
        );
        assert_eq!(product.target_triple, crate::build_info::TARGET_TRIPLE);
        assert_eq!(product.channel, crate::build_info::channel());
        assert_eq!(
            (product.protocol_major_min, product.protocol_major_max),
            (1, 1)
        );
        assert_eq!(product.protocol_minor_max, 0);
    }

    #[test]
    fn reconnect_runtime_error_keeps_reconnect_rejections_typed() {
        assert_eq!(
            reconnect_runtime_error(RuntimeError::InvalidArgument),
            ClientRuntimeError::InvalidReconnect
        );
        assert_eq!(
            reconnect_runtime_error(RuntimeError::PermissionDenied),
            ClientRuntimeError::PermissionDenied
        );
    }

    fn baseline(sequence: u64) -> PresentationBaseline {
        PresentationBaseline {
            sequence,
            dimensions: Some(Dimensions {
                columns: 2,
                rows: 1,
                pixel_width: 0,
                pixel_height: 0,
            }),
            encoding: PresentationEncoding::SemanticCells as i32,
            content: Some(presentation_baseline::Content::Semantic(SemanticGrid {
                cells: vec![Cell::default(); 2],
                cursor: None,
            })),
            graphics: vec![],
        }
    }

    fn hello_for(role: Role, attachment: [u8; 16]) -> ClientLinkRuntime {
        ClientLinkRuntime::new(
            attachment,
            attachment,
            role,
            vec![PresentationEncoding::SemanticCells],
        )
        .unwrap()
    }

    #[test]
    fn production_zero_key_vs_reviewed_test_key_capability_matrix_is_truthful() {
        let windows =
            platform_supported_capabilities(super::super::attachment::LinkPlatform::Windows);
        let production = super::super::attachment::available_capabilities(
            super::super::attachment::LinkPlatform::Linux,
            false,
        );
        let reviewed = super::super::attachment::available_capabilities(
            super::super::attachment::LinkPlatform::Linux,
            true,
        );
        for capability in [
            Capability::ClipboardReadMedia,
            Capability::ClipboardWriteMedia,
            Capability::ArtifactReceive,
        ] {
            assert!(!windows.contains(&(capability as i32)), "{capability:?}");
            assert!(production.contains(&(capability as i32)), "{capability:?}");
            assert!(reviewed.contains(&(capability as i32)), "{capability:?}");
        }
        for capability in [Capability::UpdateStage, Capability::UpdateActivateRequest] {
            assert!(!windows.contains(&(capability as i32)), "{capability:?}");
            assert!(!production.contains(&(capability as i32)), "{capability:?}");
            assert!(reviewed.contains(&(capability as i32)), "{capability:?}");
        }
        assert!(windows.contains(&(Capability::ClipboardReadText as i32)));
        assert!(windows.contains(&(Capability::ClipboardWriteText as i32)));
    }

    #[test]
    fn fallback_client_omits_unsupported_host_effects() {
        let fallback =
            platform_supported_capabilities(super::super::attachment::LinkPlatform::Unsupported);
        for capability in [
            Capability::ClipboardReadText,
            Capability::ClipboardReadMedia,
            Capability::ClipboardWriteText,
            Capability::ClipboardWriteMedia,
            Capability::BrowserOpen,
            Capability::ArtifactReceive,
            Capability::UpdateStage,
            Capability::UpdateActivateRequest,
        ] {
            assert!(!fallback.contains(&(capability as i32)));
        }
        assert!(fallback.contains(&(Capability::TerminalRead as i32)));
    }

    #[test]
    fn split_initial_handshake_reads_before_runtime_activation() {
        let path = std::env::temp_dir().join(format!(
            "axis-link-split-handshake-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let endpoint = super::super::carrier::LocalEndpoint::bind_at(path.clone()).unwrap();
        let server = std::thread::spawn(move || {
            let mut connection = endpoint.accept().unwrap();
            let handshake = read_initial_handshake(&mut connection).unwrap();
            let attachment = handshake.attachment_id();
            let mut runtime = CanonicalRuntime::new_for_session(
                [1; 16],
                [2; 16],
                "test".into(),
                ManualClock::default(),
            )
            .unwrap();
            let server_hello = activate_initial_handshake(
                &mut runtime,
                &handshake,
                connection.verified_principal(),
                &[(Domain::Session, 0)],
                baseline(1),
                production_limits(),
            )
            .unwrap();
            assert_eq!(server_hello.attachment_id, attachment);
            assert!(matches!(
                server_hello.body,
                Some(envelope::Body::ServerHello(_))
            ));
            connection.write_envelope(&server_hello).unwrap();
        });

        let mut connection = LocalConnection::connect_at(&path).unwrap();
        let mut client = hello_for(Role::FullApp, [9; 16]);
        connection
            .write_envelope(&client.hello_envelope(None))
            .unwrap();
        assert!(matches!(
            connection.read_envelope().unwrap().unwrap().body,
            Some(envelope::Body::ServerHello(_))
        ));
        server.join().unwrap();
    }

    #[test]
    fn real_local_handshake_installs_state_and_presentation_baseline() {
        let path = std::env::temp_dir().join(format!(
            "axis-link-handshake-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let endpoint = super::super::carrier::LocalEndpoint::bind_at(path.clone()).unwrap();
        let server = std::thread::spawn(move || {
            let mut connection = endpoint.accept().unwrap();
            let mut runtime = CanonicalRuntime::new_for_session(
                [1; 16],
                [2; 16],
                "test".into(),
                ManualClock::default(),
            )
            .unwrap();
            let attachment = serve_initial_handshake(
                &mut connection,
                &mut runtime,
                &[(Domain::Session, 0)],
                baseline(1),
                production_limits(),
            )
            .unwrap();
            assert!(flush_server_outbound(&mut connection, &mut runtime, attachment).unwrap() >= 2);
        });

        let mut connection = LocalConnection::connect_at(&path).unwrap();
        let mut client = hello_for(Role::FullApp, [9; 16]);
        connection
            .write_envelope(&client.hello_envelope(None))
            .unwrap();
        for _ in 0..3 {
            let envelope = connection.read_envelope().unwrap().unwrap();
            client.accept_server_envelope(envelope).unwrap();
        }
        assert_eq!(client.runtime_state.revision(Domain::Session), Some(1));
        assert!(!client.presentation.baseline_required());
        assert_eq!(client.presentation.frame_sequence(), 1);
        server.join().unwrap();
    }

    #[test]
    fn link_full_app_product_parity_reconnect_proof_local_carrier() {
        use super::super::attachment::{LifecycleError, RandomSource};
        use super::super::carrier::LocalEndpoint;
        use super::super::state::TargetOwnership;
        use super::super::terminal::TerminalDispatch;
        use crate::protocol::axis_link_v1::generated::{
            presentation_baseline, presentation_frame, snapshot, InputEvent, PaneCatalogState,
            PaneRectangle, PaneState, PresentationFrame, RawInput, SessionState, TabCatalogState,
            TabState, WorkspaceCatalogState, WorkspaceState,
        };

        struct Rng;
        impl RandomSource for Rng {
            fn fill(&mut self, bytes: &mut [u8]) -> Result<(), LifecycleError> {
                bytes.fill(0xa5);
                Ok(())
            }
        }

        fn install_product_state(runtime: &mut CanonicalRuntime<ManualClock>) {
            runtime
                .install_initial_snapshots(vec![
                    generated::Snapshot {
                        domain: Domain::Session as i32,
                        revision: 1,
                        complete: true,
                        value: Some(snapshot::Value::Session(SessionState {
                            session_id: "session".into(),
                            name: "product parity".into(),
                            focused_workspace_id: Some("workspace".into()),
                            ownership_generation: 7,
                        })),
                    },
                    generated::Snapshot {
                        domain: Domain::Workspaces as i32,
                        revision: 1,
                        complete: true,
                        value: Some(snapshot::Value::Workspaces(WorkspaceCatalogState {
                            workspaces: vec![WorkspaceState {
                                workspace_id: "workspace".into(),
                                name: "product parity".into(),
                                pinned: false,
                                focused_tab_id: Some("tab".into()),
                                lifecycle: "running".into(),
                                ownership_generation: 7,
                            }],
                            worktrees: vec![],
                        })),
                    },
                    generated::Snapshot {
                        domain: Domain::Tabs as i32,
                        revision: 1,
                        complete: true,
                        value: Some(snapshot::Value::Tabs(TabCatalogState {
                            tabs: vec![TabState {
                                tab_id: "tab".into(),
                                workspace_id: "workspace".into(),
                                name: "product parity".into(),
                                focused_pane_id: Some("pane".into()),
                                position: 0,
                            }],
                        })),
                    },
                    generated::Snapshot {
                        domain: Domain::Panes as i32,
                        revision: 1,
                        complete: true,
                        value: Some(snapshot::Value::Panes(PaneCatalogState {
                            panes: vec![PaneState {
                                pane_id: "pane".into(),
                                tab_id: "tab".into(),
                                workspace_id: "workspace".into(),
                                name: "product parity".into(),
                                dimensions: Some(generated::Dimensions {
                                    columns: 80,
                                    rows: 24,
                                    pixel_width: 800,
                                    pixel_height: 480,
                                }),
                                ownership_generation: 7,
                                outer_rectangle: Some(PaneRectangle {
                                    x: 0,
                                    y: 0,
                                    width: 80,
                                    height: 24,
                                }),
                                layout_order: 0,
                                focused: true,
                                layout_ownership_generation: 7,
                                content_rectangle: Some(PaneRectangle {
                                    x: 0,
                                    y: 0,
                                    width: 80,
                                    height: 24,
                                }),
                                ..Default::default()
                            }],
                        })),
                    },
                    generated::Snapshot {
                        domain: Domain::Terminals as i32,
                        revision: 1,
                        complete: true,
                        value: Some(snapshot::Value::Terminals(Default::default())),
                    },
                    generated::Snapshot {
                        domain: Domain::PortCatalog as i32,
                        revision: 1,
                        complete: true,
                        value: Some(snapshot::Value::PortCatalog(Default::default())),
                    },
                ])
                .unwrap();
        }

        fn product_baseline(sequence: u64) -> PresentationBaseline {
            PresentationBaseline {
                sequence,
                dimensions: Some(generated::Dimensions {
                    columns: 80,
                    rows: 24,
                    pixel_width: 800,
                    pixel_height: 480,
                }),
                encoding: PresentationEncoding::AnsiBytes as i32,
                content: Some(presentation_baseline::Content::Ansi(vec![b' '; 80 * 24])),
                graphics: vec![],
            }
        }

        fn socket_path(label: &str) -> std::path::PathBuf {
            std::env::temp_dir().join(format!(
                "axis-link-{label}-{}-{}.sock",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ))
        }

        let requested_domains = [
            (Domain::Session, 0),
            (Domain::Workspaces, 0),
            (Domain::Tabs, 0),
            (Domain::Panes, 0),
        ];
        let old_server = [0x11; 16];
        let old_process = [0x12; 16];
        let new_server = [0x21; 16];
        let new_process = [0x22; 16];
        let old_attachment = [0x31; 16];
        let new_attachment = [0x32; 16];
        let replay_attachment = [0x33; 16];
        let mut old_runtime = CanonicalRuntime::new_for_session(
            old_server,
            old_process,
            "session".into(),
            ManualClock::default(),
        )
        .unwrap();
        install_product_state(&mut old_runtime);

        let old_endpoint = LocalEndpoint::bind_at(socket_path("reconnect-old")).unwrap();
        let mut old_client_connection = LocalConnection::connect_at(old_endpoint.path()).unwrap();
        old_client_connection
            .set_read_timeout(Some(Duration::from_millis(25)))
            .unwrap();
        let mut old_server_connection = old_endpoint.accept().unwrap();
        let mut client = ClientLinkRuntime::new(
            old_attachment,
            old_attachment,
            Role::FullApp,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        let first_hello = client.hello_envelope(None);
        old_client_connection.write_envelope(&first_hello).unwrap();
        assert_eq!(
            serve_initial_handshake(
                &mut old_server_connection,
                &mut old_runtime,
                &requested_domains,
                product_baseline(1),
                production_limits(),
            )
            .unwrap(),
            old_attachment
        );
        assert_eq!(
            flush_server_outbound(&mut old_server_connection, &mut old_runtime, old_attachment)
                .unwrap(),
            5
        );

        let mut old_server_hellos = 0;
        let mut old_baselines = 0;
        for _ in 0..32 {
            let envelope = old_client_connection.read_envelope().unwrap().unwrap();
            old_server_hellos += usize::from(matches!(
                envelope.body,
                Some(envelope::Body::ServerHello(_))
            ));
            old_baselines += usize::from(matches!(
                envelope.body,
                Some(envelope::Body::PresentationBaseline(PresentationBaseline {
                    sequence: 1,
                    ..
                }))
            ));
            client.accept_server_envelope(envelope).unwrap();
            if !client.presentation.baseline_required()
                && client.runtime_state.value(Domain::Session).is_some()
                && client.runtime_state.value(Domain::Panes).is_some()
            {
                break;
            }
        }
        assert_eq!((old_server_hellos, old_baselines), (1, 1));
        let snapshot::Value::Panes(old_panes) = client.runtime_state.value(Domain::Panes).unwrap()
        else {
            panic!("old pane projection")
        };
        assert!(matches!(old_panes.panes.as_slice(), [pane]
            if pane.pane_id == "pane" && pane.workspace_id == "workspace"
                && pane.dimensions.as_ref().is_some_and(|size| (size.columns, size.rows) == (80, 24))));
        let principal = old_server_connection.verified_principal().clone();
        old_runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 7,
                principal: principal.clone(),
                active_attachment_id: old_attachment,
                foreground: true,
            })
            .unwrap();

        let transfer = old_runtime
            .prepare_transferable_reconnect_drain(
                old_attachment,
                new_server.to_vec(),
                "context".into(),
                1_000,
                &mut Rng,
            )
            .unwrap();
        assert_eq!(
            flush_server_outbound(&mut old_server_connection, &mut old_runtime, old_attachment)
                .unwrap(),
            2
        );
        for _ in 0..2 {
            client
                .accept_server_envelope(old_client_connection.read_envelope().unwrap().unwrap())
                .unwrap();
        }
        let Some(DrainAction::Reconnect { proof, deadline }) = client.take_drain_action() else {
            panic!("typed reconnect nonce plus Drain must request reconnect")
        };
        assert_eq!(proof.nonce, transfer.issue.as_ref().unwrap().nonce);
        assert!(deadline > Instant::now());
        assert!(matches!(
            client
                .take_stream_outbound()
                .and_then(|envelope| envelope.body),
            Some(envelope::Body::DrainReady(_))
        ));
        assert!(old_runtime.writer_dequeue(old_attachment).is_none());

        drop(old_server_connection);
        drop(old_client_connection);
        drop(old_endpoint);

        let mut replacement = CanonicalRuntime::new_for_session(
            new_server,
            new_process,
            "session".into(),
            ManualClock::default(),
        )
        .unwrap();
        install_product_state(&mut replacement);
        replacement
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 7,
                principal: principal.clone(),
                active_attachment_id: old_attachment,
                foreground: true,
            })
            .unwrap();
        // Restored identity is ownership metadata only; no old carrier runtime is installed.
        replacement
            .install_transferable_reconnect_nonces(&[transfer], &new_server, "context")
            .unwrap();

        let replacement_endpoint = LocalEndpoint::bind_at(socket_path("reconnect-new")).unwrap();
        let mut reconnect_connection =
            LocalConnection::connect_at(replacement_endpoint.path()).unwrap();
        reconnect_connection
            .set_read_timeout(Some(Duration::from_millis(25)))
            .unwrap();
        let mut replacement_connection = replacement_endpoint.accept().unwrap();
        let mut reconnect_client = client.reconnect_runtime(new_attachment).unwrap();
        assert_ne!(reconnect_client.client_instance_id(), new_attachment);
        reconnect_connection
            .write_envelope(&reconnect_client.hello_envelope(Some(proof.clone())))
            .unwrap();
        assert_eq!(
            serve_initial_handshake(
                &mut replacement_connection,
                &mut replacement,
                &requested_domains,
                product_baseline(1),
                production_limits(),
            )
            .unwrap(),
            new_attachment
        );
        assert_eq!(
            flush_server_outbound(
                &mut replacement_connection,
                &mut replacement,
                new_attachment
            )
            .unwrap(),
            5
        );

        let mut new_server_hellos = 0;
        let mut new_baselines = 0;
        for _ in 0..32 {
            let envelope = reconnect_connection.read_envelope().unwrap().unwrap();
            new_server_hellos += usize::from(matches!(
                &envelope.body,
                Some(envelope::Body::ServerHello(hello))
                    if hello.process_epoch == new_process && hello.session_id == "session"
            ));
            new_baselines += usize::from(matches!(
                envelope.body,
                Some(envelope::Body::PresentationBaseline(PresentationBaseline {
                    sequence: 1,
                    ..
                }))
            ));
            reconnect_client.accept_server_envelope(envelope).unwrap();
            if !reconnect_client.presentation.baseline_required()
                && reconnect_client
                    .runtime_state
                    .value(Domain::Session)
                    .is_some()
                && reconnect_client
                    .runtime_state
                    .value(Domain::Panes)
                    .is_some()
            {
                break;
            }
        }
        assert_eq!((new_server_hellos, new_baselines), (1, 1));
        let ownership = replacement
            .target_ownership_for_test("workspace", "pane")
            .unwrap()
            .unwrap();
        assert_eq!(ownership.active_attachment_id, new_attachment);
        assert_eq!(ownership.generation, 8);
        assert!(ownership.foreground);
        assert!(!replacement.attachment_is_open(old_attachment));
        assert_eq!(replacement.aggregate_usage(), (0, 0, 0));
        assert!(replacement.writer_dequeue(old_attachment).is_none());
        assert!(reconnect_client.take_stream_outbound().is_none());
        assert!(reconnect_client.take_host_effect().is_none());

        let marker = b"reconnect-product-parity".to_vec();
        reconnect_connection
            .write_envelope(
                &reconnect_client
                    .input_batch(
                        "pane".into(),
                        ownership.generation,
                        vec![InputEvent {
                            event: Some(input_event::Event::Raw(RawInput {
                                data: marker.clone(),
                            })),
                        }],
                    )
                    .unwrap(),
            )
            .unwrap();
        let input_envelope = replacement_connection.read_envelope().unwrap().unwrap();
        replacement
            .validate_client_envelope(new_attachment, &input_envelope)
            .unwrap();
        let Some(envelope::Body::InputBatch(batch)) = input_envelope.body else {
            panic!("typed marker input batch")
        };
        assert_eq!(
            replacement
                .dispatch_input_batch(new_attachment, batch)
                .unwrap(),
            TerminalDispatch::Input {
                pane_id: "pane".into(),
                ownership_generation: 8,
                events: vec![InputEvent {
                    event: Some(input_event::Event::Raw(RawInput { data: marker })),
                }],
            }
        );
        replacement
            .publish_presentation_frame(
                new_attachment,
                PresentationFrame {
                    sequence: 2,
                    baseline_sequence: 1,
                    dimensions: product_baseline(1).dimensions,
                    encoding: PresentationEncoding::AnsiBytes as i32,
                    content: Some(presentation_frame::Content::Ansi(vec![b'R'; 80 * 24])),
                    graphics: vec![],
                },
            )
            .unwrap();
        assert_eq!(
            flush_server_outbound(
                &mut replacement_connection,
                &mut replacement,
                new_attachment
            )
            .unwrap(),
            1
        );
        let frame = reconnect_connection.read_envelope().unwrap().unwrap();
        assert!(matches!(
            frame.body,
            Some(envelope::Body::PresentationFrame(_))
        ));
        reconnect_client.accept_server_envelope(frame).unwrap();
        assert_eq!(reconnect_client.presentation.frame_sequence(), 2);

        let mut replay_connection =
            LocalConnection::connect_at(replacement_endpoint.path()).unwrap();
        replay_connection
            .set_read_timeout(Some(Duration::from_millis(25)))
            .unwrap();
        let mut replay_server_connection = replacement_endpoint.accept().unwrap();
        let mut replay_client = client.reconnect_runtime(replay_attachment).unwrap();
        replay_connection
            .write_envelope(&replay_client.hello_envelope(Some(proof)))
            .unwrap();
        assert_eq!(
            serve_initial_handshake(
                &mut replay_server_connection,
                &mut replacement,
                &requested_domains,
                product_baseline(1),
                production_limits(),
            ),
            Err(ClientRuntimeError::InvalidReconnect)
        );
        assert!(replacement.writer_dequeue(replay_attachment).is_none());
        assert_eq!(
            replacement
                .target_ownership_for_test("workspace", "pane")
                .unwrap()
                .unwrap()
                .active_attachment_id,
            new_attachment
        );
        assert_ne!(
            (old_server, old_process, old_attachment),
            (new_server, new_process, new_attachment)
        );
    }

    fn control_envelope(attachment: [u8; 16], message_id: u64, body: envelope::Body) -> Envelope {
        Envelope {
            protocol_major: 1,
            protocol_minor: 0,
            server_instance_id: vec![1; 16],
            attachment_id: attachment.to_vec(),
            message_id,
            priority: core::body_priority(&body) as i32,
            body: Some(body),
        }
    }

    fn reconnect_issue(client: [u8; 16], destination: [u8; 16]) -> generated::ReconnectNonceIssue {
        generated::ReconnectNonceIssue {
            nonce: vec![7; 32],
            ttl_ms: 1_000,
            client_instance_id: client.to_vec(),
            role: Role::FullApp as i32,
            session_id: "session".into(),
            destination_server_lineage: destination.to_vec(),
            target_context_id: "context".into(),
        }
    }

    #[test]
    fn drain_without_reconnect_queues_ready_and_exits() {
        let mut client = hello_for(Role::FullApp, [9; 16]);
        client
            .accept_server_envelope(control_envelope(
                [9; 16],
                1,
                envelope::Body::Drain(generated::Drain {
                    reason: "stop".into(),
                    deadline_ms: 100,
                    reconnect_required: false,
                    destination_server_lineage: vec![],
                }),
            ))
            .unwrap();
        assert_eq!(client.take_drain_action(), Some(DrainAction::Exit));
        assert!(matches!(
            client.take_stream_outbound().and_then(|value| value.body),
            Some(envelope::Body::DrainReady(generated::DrainReady {
                ready: true,
                ..
            }))
        ));
    }

    #[test]
    fn nonce_and_drain_preserve_client_identity_and_build_bound_proof() {
        let mut client = hello_for(Role::FullApp, [9; 16]);
        let issue = reconnect_issue([9; 16], [8; 16]);
        client
            .accept_server_envelope(control_envelope(
                [9; 16],
                1,
                envelope::Body::ReconnectNonceIssue(issue.clone()),
            ))
            .unwrap();
        client
            .accept_server_envelope(control_envelope(
                [9; 16],
                2,
                envelope::Body::Drain(generated::Drain {
                    reason: "replace".into(),
                    deadline_ms: 1_000,
                    reconnect_required: true,
                    destination_server_lineage: vec![8; 16],
                }),
            ))
            .unwrap();
        let Some(DrainAction::Reconnect { proof, .. }) = client.take_drain_action() else {
            panic!("expected reconnect")
        };
        assert_eq!(proof.nonce, issue.nonce);
        assert_eq!(proof.destination_server_lineage, vec![8; 16]);
        let mut replacement = client.reconnect_runtime([10; 16]).unwrap();
        assert_eq!(replacement.client_instance_id(), [9; 16]);
        let Some(envelope::Body::ClientHello(hello)) = replacement.hello_envelope(Some(proof)).body
        else {
            panic!("expected hello")
        };
        assert_eq!(hello.client_instance_id, vec![9; 16]);
        assert!(hello.reconnect.is_some());
    }

    #[test]
    fn reconnect_drain_rejects_missing_or_mismatched_proof_without_fallback() {
        let drain = || generated::Drain {
            reason: "replace".into(),
            deadline_ms: 1_000,
            reconnect_required: true,
            destination_server_lineage: vec![8; 16],
        };
        let mut missing = hello_for(Role::FullApp, [9; 16]);
        assert_eq!(
            missing.accept_server_envelope(control_envelope(
                [9; 16],
                1,
                envelope::Body::Drain(drain()),
            )),
            Err(ClientRuntimeError::ReconnectRequired)
        );

        let mut mismatch = hello_for(Role::FullApp, [9; 16]);
        mismatch
            .accept_server_envelope(control_envelope(
                [9; 16],
                1,
                envelope::Body::ReconnectNonceIssue(reconnect_issue([9; 16], [7; 16])),
            ))
            .unwrap();
        assert_eq!(
            mismatch.accept_server_envelope(control_envelope(
                [9; 16],
                2,
                envelope::Body::Drain(drain()),
            )),
            Err(ClientRuntimeError::InvalidReconnect)
        );
        assert!(mismatch.take_drain_action().is_none());
    }

    #[test]
    fn expired_or_rejected_reconnect_is_terminal() {
        let mut expired = hello_for(Role::FullApp, [9; 16]);
        let mut issue = reconnect_issue([9; 16], [8; 16]);
        issue.ttl_ms = 1;
        expired
            .accept_server_envelope(control_envelope(
                [9; 16],
                1,
                envelope::Body::ReconnectNonceIssue(issue),
            ))
            .unwrap();
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(
            expired.accept_server_envelope(control_envelope(
                [9; 16],
                2,
                envelope::Body::Drain(generated::Drain {
                    reason: "replace".into(),
                    deadline_ms: 100,
                    reconnect_required: true,
                    destination_server_lineage: vec![8; 16],
                }),
            )),
            Err(ClientRuntimeError::InvalidReconnect)
        );

        let mut rejected = hello_for(Role::FullApp, [9; 16]);
        assert_eq!(
            rejected.accept_server_envelope(control_envelope(
                [9; 16],
                1,
                envelope::Body::ReconnectResult(generated::ReconnectResult {
                    accepted: false,
                    error: None,
                }),
            )),
            Err(ClientRuntimeError::InvalidReconnect)
        );
    }

    fn client_effect_envelope(
        attachment: [u8; 16],
        message_id: u64,
        capability: Capability,
        effect: generated::client_effect::Effect,
    ) -> Envelope {
        Envelope {
            protocol_major: 1,
            protocol_minor: 0,
            server_instance_id: vec![1; 16],
            attachment_id: attachment.to_vec(),
            message_id,
            priority: Priority::ResponseState as i32,
            body: Some(envelope::Body::ClientEffect(generated::ClientEffect {
                request_id: message_id,
                initiating_principal: Some(generated::TransportPrincipal {
                    kind: generated::PrincipalKind::UnixUid as i32,
                    server_evidence: Some(generated::transport_principal::ServerEvidence::UnixUid(
                        1,
                    )),
                }),
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                ownership_generation: 1,
                target_attachment_id: attachment.to_vec(),
                required_capability: capability as i32,
                effect: Some(effect),
            })),
        }
    }

    fn install_effect_target(client: &mut ClientLinkRuntime) {
        client.principal = Some(generated::TransportPrincipal {
            kind: generated::PrincipalKind::UnixUid as i32,
            server_evidence: Some(generated::transport_principal::ServerEvidence::UnixUid(1)),
        });
        let values = [
            (
                Domain::Session,
                generated::snapshot::Value::Session(generated::SessionState {
                    session_id: "session".into(),
                    name: "session".into(),
                    focused_workspace_id: Some("workspace".into()),
                    ownership_generation: 1,
                }),
            ),
            (
                Domain::Workspaces,
                generated::snapshot::Value::Workspaces(generated::WorkspaceCatalogState {
                    workspaces: vec![generated::WorkspaceState {
                        workspace_id: "workspace".into(),
                        name: "workspace".into(),
                        pinned: false,
                        focused_tab_id: Some("tab".into()),
                        lifecycle: "running".into(),
                        ownership_generation: 1,
                    }],
                    worktrees: Vec::new(),
                }),
            ),
            (
                Domain::Tabs,
                generated::snapshot::Value::Tabs(generated::TabCatalogState {
                    tabs: vec![generated::TabState {
                        tab_id: "tab".into(),
                        workspace_id: "workspace".into(),
                        name: "tab".into(),
                        focused_pane_id: Some("pane".into()),
                        position: 0,
                    }],
                }),
            ),
            (
                Domain::Panes,
                generated::snapshot::Value::Panes(generated::PaneCatalogState {
                    panes: vec![generated::PaneState {
                        pane_id: "pane".into(),
                        tab_id: "tab".into(),
                        name: "pane".into(),
                        dimensions: Some(generated::Dimensions {
                            columns: 80,
                            rows: 24,
                            pixel_width: 0,
                            pixel_height: 0,
                        }),
                        status: "running".into(),
                        ownership_generation: 1,
                        outer_rectangle: Some(generated::PaneRectangle {
                            x: 0,
                            y: 0,
                            width: 80,
                            height: 24,
                        }),
                        layout_order: 0,
                        focused: true,
                        workspace_id: "workspace".into(),
                        layout_ownership_generation: 1,
                        content_rectangle: Some(generated::PaneRectangle {
                            x: 0,
                            y: 0,
                            width: 80,
                            height: 24,
                        }),
                        ..Default::default()
                    }],
                }),
            ),
        ];
        for (domain, value) in values {
            client
                .runtime_state
                .apply_snapshot(
                    [1; 16],
                    generated::Snapshot {
                        domain: domain as i32,
                        revision: 1,
                        complete: true,
                        value: Some(value),
                    },
                )
                .unwrap();
        }
    }

    #[test]
    fn oversized_control_plane_catalog_becomes_a_correlated_error() {
        let mut client = hello_for(Role::FullApp, [29; 16]);
        client
            .granted_capabilities
            .insert(Capability::ClientControlPlane as i32);
        let connection = generated::ClientConnectionView {
            id: "x".repeat(4096),
            freshness: generated::ClientCatalogFreshness::Fresh as i32,
            actions: Some(generated::ClientControlActions::default()),
        };
        let envelope = client
            .control_plane_result(generated::ClientControlPlaneResult {
                client_id: 1,
                epoch: 2,
                request_id: 3,
                catalog: Some(generated::ClientSessionCatalog {
                    connections: vec![connection; 300],
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        assert!(envelope.encoded_len() <= core::MAX_FRAME_BYTES);
        let Some(envelope::Body::ClientControlPlaneResult(result)) = envelope.body else {
            panic!("control-plane result")
        };
        assert_eq!(
            (result.client_id, result.epoch, result.request_id),
            (1, 2, 3)
        );
        assert!(result.catalog.is_none());
        assert!(result.error.unwrap().contains("frame limit"));
    }

    #[test]
    fn full_host_effect_matrix_is_authorized_and_completed_exactly_once() {
        let attachment = [30; 16];
        let mut client = hello_for(Role::FullApp, attachment);
        install_effect_target(&mut client);
        client.granted_capabilities.extend([
            Capability::RuntimeMutate as i32,
            Capability::BrowserOpen as i32,
            Capability::ClipboardWriteText as i32,
        ]);

        client
            .accept_server_envelope(client_effect_envelope(
                attachment,
                1,
                Capability::RuntimeMutate,
                generated::client_effect::Effect::WindowTitle(generated::WindowTitle {
                    title: Some("Axis".into()),
                }),
            ))
            .unwrap();
        assert_eq!(
            client.presentation_state.window_title.take(),
            Some(Some("Axis".into()))
        );
        assert!(matches!(
            client.take_stream_outbound().and_then(|value| value.body),
            Some(envelope::Body::ClientEffectResult(
                generated::ClientEffectResult { request_id: 1, .. }
            ))
        ));

        client
            .accept_server_envelope(client_effect_envelope(
                attachment,
                2,
                Capability::RuntimeMutate,
                generated::client_effect::Effect::WindowTitle(generated::WindowTitle {
                    title: None,
                }),
            ))
            .unwrap();
        assert_eq!(client.presentation_state.window_title.take(), Some(None));
        assert!(matches!(
            client.take_stream_outbound().and_then(|value| value.body),
            Some(envelope::Body::ClientEffectResult(
                generated::ClientEffectResult { request_id: 2, .. }
            ))
        ));

        client
            .accept_server_envelope(client_effect_envelope(
                attachment,
                3,
                Capability::RuntimeMutate,
                generated::client_effect::Effect::Notification(generated::Notification {
                    title: "Ready".into(),
                    body: "pane ready".into(),
                    level: "info".into(),
                }),
            ))
            .unwrap();
        assert!(matches!(
            client.take_host_effect(),
            Some(ClientHostEffect::Notification { request_id: 3, .. })
        ));
        assert!(client.complete_host_effect(3, Ok(())));
        assert!(!client.complete_host_effect(3, Ok(())));
        assert!(matches!(
            client.take_stream_outbound().and_then(|value| value.body),
            Some(envelope::Body::ClientEffectResult(
                generated::ClientEffectResult { request_id: 3, .. }
            ))
        ));

        client
            .accept_server_envelope(client_effect_envelope(
                attachment,
                4,
                Capability::BrowserOpen,
                generated::client_effect::Effect::BrowserOpen(generated::BrowserTarget {
                    url: "https://example.invalid".into(),
                    workspace_id: "workspace".into(),
                    pane_id: "pane".into(),
                    ownership_generation: 1,
                    target_attachment_id: attachment.to_vec(),
                }),
            ))
            .unwrap();
        assert!(matches!(
            client.take_host_effect(),
            Some(ClientHostEffect::BrowserOpen { request_id: 4, .. })
        ));
        assert!(client.complete_host_effect(4, Ok(())));
        assert!(!client.complete_host_effect(4, Ok(())));

        client
            .accept_server_envelope(client_effect_envelope(
                attachment,
                5,
                Capability::ClipboardWriteText,
                generated::client_effect::Effect::Clipboard(generated::ClipboardRequest {
                    media_class: generated::ClipboardMediaClass::Text as i32,
                    offer: Some(generated::ClipboardOffer {
                        text: Some("copied".into()),
                        ..Default::default()
                    }),
                    workspace_id: "workspace".into(),
                    pane_id: "pane".into(),
                    ownership_generation: 1,
                    target_attachment_id: attachment.to_vec(),
                    ..Default::default()
                }),
            ))
            .unwrap();
        assert!(matches!(
            client.take_host_effect(),
            Some(ClientHostEffect::Clipboard { request_id: 5, .. })
        ));
        assert!(client.complete_clipboard_effect(5, Ok(None)));
        assert!(!client.complete_clipboard_effect(5, Ok(None)));
        assert!(!client.complete_host_effect(999, Ok(())));

        let completed = std::iter::from_fn(|| client.take_stream_outbound())
            .filter_map(|value| match value.body {
                Some(envelope::Body::ClientEffectResult(result)) => Some(result.request_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(completed, vec![4, 5]);

        for request_id in 10..10 + MAX_CLIENT_HOST_EFFECTS as u64 {
            client
                .queue_host_effect(ClientHostEffect::Notification {
                    request_id,
                    notification: generated::Notification::default(),
                })
                .unwrap();
        }
        assert_eq!(
            client.queue_host_effect(ClientHostEffect::Notification {
                request_id: 10 + MAX_CLIENT_HOST_EFFECTS as u64,
                notification: generated::Notification::default(),
            }),
            Err(ClientRuntimeError::Transport)
        );
    }

    #[test]
    fn host_effects_reject_wrong_principal_stale_generation_and_control_text() {
        let attachment = [32; 16];
        let make_client = || {
            let mut client = hello_for(Role::FullApp, attachment);
            install_effect_target(&mut client);
            client
                .granted_capabilities
                .insert(Capability::RuntimeMutate as i32);
            client
        };
        let notification = || {
            generated::client_effect::Effect::Notification(generated::Notification {
                title: "ready".into(),
                body: String::new(),
                level: "system".into(),
            })
        };

        let mut wrong_principal = make_client();
        let mut envelope =
            client_effect_envelope(attachment, 1, Capability::RuntimeMutate, notification());
        let Some(envelope::Body::ClientEffect(effect)) = envelope.body.as_mut() else {
            unreachable!()
        };
        effect.initiating_principal = Some(generated::TransportPrincipal {
            kind: generated::PrincipalKind::UnixUid as i32,
            server_evidence: Some(generated::transport_principal::ServerEvidence::UnixUid(2)),
        });
        assert_eq!(
            wrong_principal.accept_server_envelope(envelope),
            Err(ClientRuntimeError::PermissionDenied)
        );

        let mut stale = make_client();
        let mut envelope =
            client_effect_envelope(attachment, 1, Capability::RuntimeMutate, notification());
        let Some(envelope::Body::ClientEffect(effect)) = envelope.body.as_mut() else {
            unreachable!()
        };
        effect.ownership_generation = 2;
        assert_eq!(
            stale.accept_server_envelope(envelope),
            Err(ClientRuntimeError::PermissionDenied)
        );

        let mut unsafe_text = make_client();
        assert_eq!(
            unsafe_text.accept_server_envelope(client_effect_envelope(
                attachment,
                1,
                Capability::RuntimeMutate,
                generated::client_effect::Effect::Notification(generated::Notification {
                    title: "escape\u{1b}]52".into(),
                    body: String::new(),
                    level: "system".into(),
                }),
            )),
            Err(ClientRuntimeError::ProtocolViolation)
        );
    }

    #[test]
    fn browser_authority_must_match_and_clipboard_never_succeeds_silently() {
        let attachment = [31; 16];
        let mut client = hello_for(Role::FullApp, attachment);
        install_effect_target(&mut client);
        client.granted_capabilities.extend([
            Capability::BrowserOpen as i32,
            Capability::ClipboardWriteText as i32,
        ]);
        let mut target = generated::BrowserTarget {
            url: "https://example.com".into(),
            workspace_id: "workspace".into(),
            pane_id: "other-pane".into(),
            ownership_generation: 1,
            target_attachment_id: attachment.to_vec(),
        };
        assert_eq!(
            client.accept_server_envelope(client_effect_envelope(
                attachment,
                1,
                Capability::BrowserOpen,
                generated::client_effect::Effect::BrowserOpen(target.clone()),
            )),
            Err(ClientRuntimeError::PermissionDenied)
        );
        target.pane_id = "pane".into();
        client
            .accept_server_envelope(client_effect_envelope(
                attachment,
                2,
                Capability::BrowserOpen,
                generated::client_effect::Effect::BrowserOpen(target),
            ))
            .unwrap();
        assert!(matches!(
            client.take_host_effect(),
            Some(ClientHostEffect::BrowserOpen { request_id: 2, .. })
        ));

        assert_eq!(
            client.accept_server_envelope(client_effect_envelope(
                attachment,
                3,
                Capability::ClipboardWriteText,
                generated::client_effect::Effect::Clipboard(generated::ClipboardRequest {
                    media_class: generated::ClipboardMediaClass::Text as i32,
                    object_id: None,
                    offer: None,
                    workspace_id: "workspace".into(),
                    pane_id: "pane".into(),
                    ownership_generation: 1,
                    target_attachment_id: attachment.to_vec(),
                }),
            )),
            Err(ClientRuntimeError::PermissionDenied)
        );
        assert!(client.take_stream_outbound().is_none());
        client.close();
        assert!(!client.complete_host_effect(2, Ok(())));
    }

    #[test]
    fn clipboard_shapes_media_metadata_and_cache_are_strict() {
        let text = generated::ClipboardRequest {
            media_class: generated::ClipboardMediaClass::Text as i32,
            offer: Some(generated::ClipboardOffer {
                text: Some(String::new()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(valid_clipboard_effect(
            Capability::ClipboardWriteText,
            &text
        ));
        let mut mixed = text.clone();
        mixed.offer.as_mut().unwrap().object_id = "a".repeat(64);
        assert!(!valid_clipboard_effect(
            Capability::ClipboardWriteText,
            &mixed
        ));
        let mut oversized = text;
        oversized.offer.as_mut().unwrap().text = Some("x".repeat(4097));
        assert!(!valid_clipboard_effect(
            Capability::ClipboardWriteText,
            &oversized
        ));

        let bytes = b"\x89PNG\r\n\x1a\nimage".to_vec();
        let mut client = hello_for(Role::FullApp, [41; 16]);
        client
            .granted_capabilities
            .insert(Capability::ClipboardWriteMedia as i32);
        let offer = client.cache_clipboard_image(bytes.clone(), "png").unwrap();
        assert!(valid_media_offer(&offer));
        assert_eq!(offer.object_id.len(), 64);
        assert!(client.clipboard_object_matches(&offer));
        let mut bad = offer.clone();
        bad.media_type = "image/svg+xml".into();
        assert!(!valid_media_offer(&bad));
        bad = offer.clone();
        bad.sha256[0] ^= 1;
        assert!(!client.clipboard_object_matches(&bad));
    }

    #[test]
    fn clipboard_upload_waits_for_accept_and_peer_complete() {
        let mut client = hello_for(Role::FullApp, [42; 16]);
        client
            .granted_capabilities
            .insert(Capability::ClipboardWriteMedia as i32);
        let offer = client
            .cache_clipboard_image(b"\x89PNG\r\n\x1a\nimage".to_vec(), "png")
            .unwrap();
        let stream_id = client
            .start_clipboard_upload(&offer.object_id, None)
            .unwrap();
        assert!(matches!(
            client.take_stream_outbound().and_then(|e| e.body),
            Some(envelope::Body::StreamOpen(_))
        ));
        assert!(client.take_stream_outbound().is_none());
        client
            .accept_stream(
                StreamMessage::Accept(generated::StreamAccept {
                    stream_id,
                    initial_credit_bytes: DEFAULT_STREAM_CREDIT,
                }),
                2,
            )
            .unwrap();
        let bodies = std::iter::from_fn(|| client.take_stream_outbound().and_then(|e| e.body))
            .collect::<Vec<_>>();
        assert!(bodies
            .iter()
            .any(|body| matches!(body, envelope::Body::StreamData(_))));
        assert!(bodies
            .iter()
            .any(|body| matches!(body, envelope::Body::StreamFinish(_))));
        assert!(client.pending_clipboard_uploads.contains_key(&stream_id));
        client
            .accept_stream(
                StreamMessage::Complete(generated::StreamComplete { stream_id }),
                3,
            )
            .unwrap();
        assert!(!client.pending_clipboard_uploads.contains_key(&stream_id));
        client.close();
        assert!(client.clipboard_objects.is_empty());
    }

    #[test]
    fn clipboard_download_verifies_digest_signature_and_cleans_corruption() {
        let attachment = [43; 16];
        let bytes = b"\x89PNG\r\n\x1a\nimage".to_vec();
        let offer = generated::ClipboardOffer {
            object_id: "a".repeat(64),
            media_type: "image/png".into(),
            declared_size: bytes.len() as u64,
            sha256: Sha256::digest(&bytes).to_vec(),
            text: None,
        };
        let open = |stream_id| generated::StreamOpen {
            stream_id,
            direction: generated::StreamDirection::ServerToClient as i32,
            initial_credit_bytes: 0,
            purpose: Some(generated::stream_open::Purpose::ClipboardBlob(
                generated::ClipboardBlobPurpose {
                    object_id: offer.object_id.clone(),
                    media_type: offer.media_type.clone(),
                    declared_size: offer.declared_size,
                    sha256: offer.sha256.clone(),
                },
            )),
        };

        let mut client = hello_for(Role::FullApp, attachment);
        client
            .granted_capabilities
            .insert(Capability::ClipboardReadMedia as i32);
        client
            .accept_stream(StreamMessage::Open(open(7)), 1)
            .unwrap();
        assert!(matches!(
            client
                .take_stream_outbound()
                .and_then(|envelope| envelope.body),
            Some(envelope::Body::StreamAccept(_))
        ));
        client
            .accept_stream(
                StreamMessage::Data(generated::StreamData {
                    stream_id: 7,
                    offset: 0,
                    data: bytes.clone(),
                }),
                2,
            )
            .unwrap();
        client
            .accept_stream(
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id: 7,
                    final_length: Some(bytes.len() as u64),
                    sha256: Some(offer.sha256.clone()),
                }),
                3,
            )
            .unwrap();
        assert!(client.clipboard_object_matches(&offer));
        assert!(client.take_clipboard_object(&offer).is_some());
        assert_eq!(client.clipboard_reserved_bytes, 0);

        let mut corrupt = hello_for(Role::FullApp, attachment);
        corrupt
            .granted_capabilities
            .insert(Capability::ClipboardReadMedia as i32);
        corrupt
            .accept_stream(StreamMessage::Open(open(8)), 1)
            .unwrap();
        corrupt
            .accept_stream(
                StreamMessage::Data(generated::StreamData {
                    stream_id: 8,
                    offset: 0,
                    data: vec![0; bytes.len()],
                }),
                2,
            )
            .unwrap();
        assert_eq!(
            corrupt.accept_stream(
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id: 8,
                    final_length: Some(bytes.len() as u64),
                    sha256: Some(offer.sha256),
                }),
                3,
            ),
            Err(ClientRuntimeError::ProtocolViolation)
        );
        assert!(corrupt.pending_clipboard_downloads.is_empty());
        assert!(corrupt.clipboard_objects.is_empty());
        assert_eq!(corrupt.clipboard_reserved_bytes, 0);
    }

    #[test]
    fn link_client_effect_owner_correlation_sound_control_is_direct() {
        let mut client = hello_for(Role::FullApp, [31; 16]);
        client
            .apply_presentation_control(PresentationControl {
                control: Some(presentation_control::Control::MouseCapture(
                    generated::MouseCapture { enabled: true },
                )),
            })
            .unwrap();
        assert_eq!(client.presentation_state.mouse_capture_revision, 1);
        client
            .apply_presentation_control(PresentationControl {
                control: Some(presentation_control::Control::MouseCapture(
                    generated::MouseCapture { enabled: true },
                )),
            })
            .unwrap();
        assert_eq!(client.presentation_state.mouse_capture_revision, 1);

        for name in ["ascii", "restore"] {
            client
                .apply_presentation_control(PresentationControl {
                    control: Some(presentation_control::Control::InputSource(
                        generated::InputSource { name: name.into() },
                    )),
                })
                .unwrap();
        }
        assert_eq!(client.presentation_state.input_source_revision, 2);
        assert_eq!(client.presentation_state.input_source, "restore");
        assert_eq!(
            client.apply_presentation_control(PresentationControl {
                control: Some(presentation_control::Control::InputSource(
                    generated::InputSource {
                        name: "/tmp/run".into()
                    },
                )),
            }),
            Err(ClientRuntimeError::ProtocolViolation)
        );
        assert_eq!(
            client.apply_presentation_control(PresentationControl {
                control: Some(presentation_control::Control::SoundConfig(
                    generated::SoundConfig {
                        revision: "command:play".into(),
                        enabled: true,
                    },
                )),
            }),
            Err(ClientRuntimeError::ProtocolViolation)
        );
        client
            .apply_presentation_control(PresentationControl {
                control: Some(presentation_control::Control::SoundConfig(
                    generated::SoundConfig {
                        revision: "reload".into(),
                        enabled: true,
                    },
                )),
            })
            .unwrap();
        assert_eq!(client.presentation_state.sound_control_revision, 1);
    }

    #[test]
    fn non_full_app_roles_reject_client_local_presentation_controls() {
        for role in [Role::TerminalObserve, Role::TerminalControl] {
            let mut client = hello_for(role, [32; 16]);
            assert_eq!(
                client.apply_presentation_control(PresentationControl {
                    control: Some(presentation_control::Control::MouseCapture(
                        generated::MouseCapture { enabled: true },
                    )),
                }),
                Err(ClientRuntimeError::PermissionDenied)
            );
        }
    }

    #[test]
    fn reconnect_runtime_requires_host_controls_to_reapply_authoritative_state() {
        let client = hello_for(Role::FullApp, [33; 16]);
        let mut replacement = client.reconnect_runtime([34; 16]).unwrap();
        replacement
            .apply_presentation_control(PresentationControl {
                control: Some(presentation_control::Control::MouseCapture(
                    generated::MouseCapture { enabled: false },
                )),
            })
            .unwrap();
        assert_eq!(replacement.presentation_state.mouse_capture_revision, 1);
    }

    #[test]
    fn terminal_observer_cannot_send_input_or_takeover() {
        let mut client = hello_for(Role::TerminalObserve, [4; 16]);
        client
            .granted_capabilities
            .insert(Capability::TerminalRead as i32);
        let event = generated::InputEvent {
            event: Some(input_event::Event::Raw(RawInput {
                data: b"x".to_vec(),
            })),
        };
        assert_eq!(
            client.input_batch("pane".into(), 1, vec![event]),
            Err(ClientRuntimeError::PermissionDenied)
        );
        assert_eq!(
            client.presentation_control(PresentationControl {
                control: Some(presentation_control::Control::TerminalTakeover(
                    generated::TerminalTakeover {
                        pane_id: "pane".into(),
                        expected_ownership_generation: 1,
                    },
                )),
            }),
            Err(ClientRuntimeError::PermissionDenied)
        );
    }

    struct Cleanup;
    impl super::super::runtime::RuntimeCleanupService for Cleanup {
        fn abort_stream(
            &self,
            _: [u8; 16],
            _: u64,
        ) -> Result<(), super::super::attachment::LifecycleError> {
            Ok(())
        }
        fn unsubscribe(
            &self,
            _: [u8; 16],
            _: i32,
        ) -> Result<(), super::super::attachment::LifecycleError> {
            Ok(())
        }
        fn unmap_port(
            &self,
            _: [u8; 16],
            _: u64,
        ) -> Result<(), super::super::attachment::LifecycleError> {
            Ok(())
        }
        fn cancel_job(
            &self,
            _: [u8; 16],
            _: u64,
        ) -> Result<(), super::super::attachment::LifecycleError> {
            Ok(())
        }
    }

    fn activate_runtime_client(
        runtime: &mut CanonicalRuntime<ManualClock>,
        id: [u8; 16],
        role: Role,
        baseline_sequence: u64,
    ) {
        let verified = super::super::attachment::VerifiedPrincipal::test_unix(1000);
        runtime.admit_attachment(id, verified.clone()).unwrap();
        let mut client = hello_for(role, id);
        let Some(envelope::Body::ClientHello(hello)) = client.hello_envelope(None).body else {
            unreachable!()
        };
        runtime
            .negotiate_attachment(id, &hello, &verified, production_limits())
            .unwrap();
        runtime
            .activate_attachment_with_presentation(id, &[], baseline(baseline_sequence))
            .unwrap();
    }

    #[test]
    fn takeover_increments_generation_and_rejects_stale_queued_input() {
        use super::super::state::TargetOwnership;
        use super::super::terminal::TerminalDispatch;

        let mut runtime = CanonicalRuntime::new([1; 16], [2; 16], ManualClock::default());
        runtime.register_cleanup_service(std::sync::Arc::new(Cleanup));
        let first = [10; 16];
        let second = [11; 16];
        activate_runtime_client(&mut runtime, first, Role::TerminalControl, 1);
        activate_runtime_client(&mut runtime, second, Role::TerminalControl, 2);
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 1,
                principal: super::super::attachment::VerifiedPrincipal::test_unix(1000),
                active_attachment_id: first,
                foreground: true,
            })
            .unwrap();

        let takeover = runtime
            .dispatch_presentation_control(
                second,
                PresentationControl {
                    control: Some(presentation_control::Control::TerminalTakeover(
                        generated::TerminalTakeover {
                            pane_id: "pane".into(),
                            expected_ownership_generation: 1,
                        },
                    )),
                },
            )
            .unwrap();
        assert_eq!(
            takeover,
            TerminalDispatch::Takeover {
                pane_id: "pane".into(),
                ownership_generation: 2,
            }
        );

        let stale = generated::InputBatch {
            pane_id: "pane".into(),
            ownership_generation: 1,
            events: vec![generated::InputEvent {
                event: Some(input_event::Event::Raw(RawInput {
                    data: b"x".to_vec(),
                })),
            }],
        };
        assert_eq!(
            runtime.dispatch_input_batch(first, stale),
            Err(RuntimeError::PermissionDenied)
        );
        assert!(runtime.runtime_audit().iter().any(|event| matches!(
            event,
            super::super::runtime::RuntimeAudit::TerminalInputRejected {
                pane_id,
                ownership_generation: 1,
            } if pane_id == "pane"
        )));

        runtime.disconnect(second);
        assert_eq!(
            runtime
                .dispatch_presentation_control(
                    first,
                    PresentationControl {
                        control: Some(presentation_control::Control::TerminalAttach(
                            generated::TerminalAttach {
                                pane_id: "pane".into()
                            },
                        )),
                    },
                )
                .unwrap(),
            TerminalDispatch::Attach {
                pane_id: "pane".into(),
                ownership_generation: 4,
            }
        );
        runtime.disconnect(first);
    }

    struct Rng(u8);
    impl super::super::attachment::RandomSource for Rng {
        fn fill(
            &mut self,
            bytes: &mut [u8],
        ) -> Result<(), super::super::attachment::LifecycleError> {
            self.0 = self.0.wrapping_add(1);
            bytes.fill(self.0);
            Ok(())
        }
    }

    #[test]
    fn reconnect_nonce_restores_complete_domains_and_baseline_once() {
        let mut runtime = CanonicalRuntime::new([1; 16], [2; 16], ManualClock::default());
        runtime.register_cleanup_service(std::sync::Arc::new(Cleanup));
        let original = [20; 16];
        activate_runtime_client(&mut runtime, original, Role::FullApp, 1);
        let issue = runtime
            .issue_reconnect_nonce(original, vec![1; 16], "ctx".into(), &mut Rng(0))
            .unwrap();
        let proof = generated::ReconnectProof {
            nonce: issue.nonce,
            session_id: issue.session_id,
            destination_server_lineage: issue.destination_server_lineage,
            target_context_id: issue.target_context_id,
        };
        let verified = super::super::attachment::VerifiedPrincipal::test_unix(1000);
        let target = [21; 16];
        runtime.admit_attachment(target, verified.clone()).unwrap();
        let mut reconnect = ClientLinkRuntime::new(
            original,
            target,
            Role::FullApp,
            vec![PresentationEncoding::SemanticCells],
        )
        .unwrap();
        let Some(envelope::Body::ClientHello(hello)) =
            reconnect.hello_envelope(Some(proof.clone())).body
        else {
            unreachable!()
        };
        runtime
            .negotiate_attachment(target, &hello, &verified, production_limits())
            .unwrap();
        runtime
            .accept_reconnect_with_presentation(target, &proof, &[], baseline(2))
            .unwrap();
        let mut bodies = Vec::new();
        while let Some(bytes) = runtime.writer_dequeue(target) {
            bodies.push(Envelope::decode(bytes.as_slice()).unwrap().body.unwrap());
        }
        assert!(bodies
            .iter()
            .any(|body| matches!(body, envelope::Body::Snapshot(_))));
        assert!(bodies.iter().any(|body| matches!(
            body,
            envelope::Body::PresentationBaseline(PresentationBaseline { sequence: 2, .. })
        )));

        let replay = [22; 16];
        runtime.admit_attachment(replay, verified.clone()).unwrap();
        let mut replay_client = ClientLinkRuntime::new(
            original,
            replay,
            Role::FullApp,
            vec![PresentationEncoding::SemanticCells],
        )
        .unwrap();
        let Some(envelope::Body::ClientHello(replay_hello)) =
            replay_client.hello_envelope(Some(proof.clone())).body
        else {
            unreachable!()
        };
        runtime
            .negotiate_attachment(replay, &replay_hello, &verified, production_limits())
            .unwrap();
        assert_eq!(
            runtime.accept_reconnect_with_presentation(replay, &proof, &[], baseline(3)),
            Err(RuntimeError::InvalidArgument)
        );
        runtime.disconnect(original);
        runtime.disconnect(target);
    }

    #[test]
    fn slow_presentation_coalescing_forces_fresh_baseline_without_blocking_state() {
        let mut runtime = CanonicalRuntime::new([1; 16], [2; 16], ManualClock::default());
        let attachment = [14; 16];
        activate_runtime_client(&mut runtime, attachment, Role::FullApp, 1);
        while runtime.writer_dequeue(attachment).is_some() {}

        let frame = |sequence| PresentationFrame {
            sequence,
            baseline_sequence: 1,
            dimensions: baseline(1).dimensions,
            encoding: PresentationEncoding::SemanticCells as i32,
            content: Some(presentation_frame::Content::Semantic(SemanticPatch {
                runs: vec![CellRun {
                    start_index: 0,
                    cells: vec![Cell {
                        text: sequence.to_string(),
                        ..Default::default()
                    }],
                }],
                cursor: None,
            })),
            graphics: vec![],
        };
        runtime
            .publish_presentation_frame(attachment, frame(2))
            .unwrap();
        assert_eq!(
            runtime.publish_presentation_frame(attachment, frame(3)),
            Err(RuntimeError::BaselineRequired)
        );
        runtime
            .publish_presentation_baseline(attachment, baseline(4))
            .unwrap();
        let bytes = runtime.writer_dequeue(attachment).unwrap();
        let envelope = Envelope::decode(bytes.as_slice()).unwrap();
        assert!(matches!(
            envelope.body,
            Some(envelope::Body::PresentationBaseline(PresentationBaseline {
                sequence: 4,
                ..
            }))
        ));
        assert!(runtime.writer_dequeue(attachment).is_none());
    }

    #[test]
    fn observe_role_can_observe_but_cannot_dispatch_input() {
        use super::super::state::TargetOwnership;
        use super::super::terminal::TerminalDispatch;

        let mut runtime = CanonicalRuntime::new([1; 16], [2; 16], ManualClock::default());
        let observer = [12; 16];
        activate_runtime_client(&mut runtime, observer, Role::TerminalObserve, 1);
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 1,
                principal: super::super::attachment::VerifiedPrincipal::test_unix(1000),
                active_attachment_id: [13; 16],
                foreground: true,
            })
            .unwrap();
        assert_eq!(
            runtime
                .dispatch_presentation_control(
                    observer,
                    PresentationControl {
                        control: Some(presentation_control::Control::TerminalObserve(
                            generated::TerminalObserve {
                                pane_id: "pane".into(),
                                dimensions: Some(generated::Dimensions {
                                    columns: 80,
                                    rows: 24,
                                    pixel_width: 0,
                                    pixel_height: 0,
                                }),
                            },
                        )),
                    },
                )
                .unwrap(),
            TerminalDispatch::Observe {
                pane_id: "pane".into(),
                dimensions: generated::Dimensions {
                    columns: 80,
                    rows: 24,
                    pixel_width: 0,
                    pixel_height: 0,
                },
            }
        );
        assert_eq!(
            runtime.dispatch_input_batch(
                observer,
                generated::InputBatch {
                    pane_id: "pane".into(),
                    ownership_generation: 1,
                    events: vec![generated::InputEvent {
                        event: Some(input_event::Event::Raw(RawInput {
                            data: b"x".to_vec()
                        })),
                    }],
                },
            ),
            Err(RuntimeError::PermissionDenied)
        );
    }

    fn graphics_open(stream_id: u64, object_id: &str, bytes: &[u8]) -> generated::StreamOpen {
        use sha2::{Digest, Sha256};
        generated::StreamOpen {
            stream_id,
            direction: generated::StreamDirection::ServerToClient as i32,
            initial_credit_bytes: 0,
            purpose: Some(generated::stream_open::Purpose::GraphicsBlob(
                generated::GraphicsBlobPurpose {
                    object_id: object_id.into(),
                    declared_size: bytes.len() as u64,
                    sha256: Sha256::digest(bytes).to_vec(),
                },
            )),
        }
    }

    fn enable_graphics(client: &mut ClientLinkRuntime) {
        client
            .granted_capabilities
            .insert(Capability::ArtifactReceive as i32);
    }

    #[test]
    fn link_port_relay_backpressure_removal_credit_and_dual_half_close() {
        let mut client = hello_for(Role::FullApp, [39; 16]);
        client
            .granted_capabilities
            .insert(Capability::PortMapLoopback as i32);
        let purpose = generated::PortConnectPurpose {
            listener_id: vec![7; 32],
            catalog_revision: 9,
        };
        client.open_port_connect(11, purpose).unwrap();
        assert!(matches!(
            client.take_stream_outbound().and_then(|value| value.body),
            Some(envelope::Body::StreamOpen(generated::StreamOpen {
                stream_id: 11,
                ..
            }))
        ));
        client
            .accept_stream(
                StreamMessage::Accept(generated::StreamAccept {
                    stream_id: 11,
                    initial_credit_bytes: DEFAULT_STREAM_CREDIT,
                }),
                2,
            )
            .unwrap();
        assert!(matches!(
            client.take_stream_event(),
            Some(ClientStreamEvent::Accepted { stream_id: 11, .. })
        ));
        for offset in (0..DEFAULT_STREAM_CREDIT).step_by(stream::MAX_STREAM_DATA) {
            client
                .send_port_stream(StreamMessage::Data(generated::StreamData {
                    stream_id: 11,
                    offset,
                    data: vec![b'a'; stream::MAX_STREAM_DATA],
                }))
                .unwrap();
        }
        assert!(
            client.take_stream_event().is_none(),
            "locally sent port data must not be reflected as an inbound event"
        );
        client
            .accept_stream(
                StreamMessage::Data(generated::StreamData {
                    stream_id: 11,
                    offset: 0,
                    data: b"response".to_vec(),
                }),
                3,
            )
            .unwrap();
        assert!(matches!(
            client.take_stream_event(),
            Some(ClientStreamEvent::Data {
                stream_id: 11,
                offset: 0,
                ref data,
            }) if data == b"response"
        ));
        assert_eq!(
            client.send_port_stream(StreamMessage::Data(generated::StreamData {
                stream_id: 11,
                offset: DEFAULT_STREAM_CREDIT,
                data: b"c".to_vec(),
            })),
            Err(ClientRuntimeError::ProtocolViolation)
        );

        let mut clean = hello_for(Role::FullApp, [38; 16]);
        clean
            .granted_capabilities
            .insert(Capability::PortMapLoopback as i32);
        clean
            .open_port_connect(
                12,
                generated::PortConnectPurpose {
                    listener_id: vec![8; 32],
                    catalog_revision: 10,
                },
            )
            .unwrap();
        clean
            .accept_stream(
                StreamMessage::Accept(generated::StreamAccept {
                    stream_id: 12,
                    initial_credit_bytes: DEFAULT_STREAM_CREDIT,
                }),
                2,
            )
            .unwrap();
        clean
            .send_port_stream(StreamMessage::HalfClose(generated::StreamHalfClose {
                stream_id: 12,
                direction: generated::HalfCloseDirection::SenderToReceiver as i32,
            }))
            .unwrap();
        clean
            .accept_stream(
                StreamMessage::HalfClose(generated::StreamHalfClose {
                    stream_id: 12,
                    direction: generated::HalfCloseDirection::ReceiverToSender as i32,
                }),
                3,
            )
            .unwrap();
        assert!(std::iter::from_fn(|| clean.take_stream_event())
            .any(|event| matches!(event, ClientStreamEvent::Released { stream_id: 12 })));

        let mut invalid = hello_for(Role::Automation, [37; 16]);
        invalid
            .granted_capabilities
            .insert(Capability::PortMapLoopback as i32);
        assert_eq!(
            invalid.open_port_connect(
                1,
                generated::PortConnectPurpose {
                    listener_id: vec![1; 32],
                    catalog_revision: 1,
                },
            ),
            Err(ClientRuntimeError::PermissionDenied)
        );
    }

    fn file_open(
        stream_id: u64,
        object_id: &str,
        media_type: &str,
        bytes: &[u8],
    ) -> generated::StreamOpen {
        generated::StreamOpen {
            stream_id,
            direction: generated::StreamDirection::ServerToClient as i32,
            initial_credit_bytes: 0,
            purpose: Some(generated::stream_open::Purpose::FileObject(
                generated::FileObjectPurpose {
                    object_id: object_id.into(),
                    media_type: media_type.into(),
                    declared_size: bytes.len() as u64,
                    sha256: Sha256::digest(bytes).to_vec(),
                },
            )),
        }
    }

    fn enable_file_receive(client: &mut ClientLinkRuntime) {
        client
            .granted_capabilities
            .insert(Capability::ArtifactReceive as i32);
    }

    fn finish_file(
        client: &mut ClientLinkRuntime,
        stream_id: u64,
        bytes: &[u8],
    ) -> Result<(), ClientRuntimeError> {
        client.accept_stream(
            StreamMessage::HalfClose(generated::StreamHalfClose {
                stream_id,
                direction: generated::HalfCloseDirection::SenderToReceiver as i32,
            }),
            3,
        )?;
        client.accept_stream(
            StreamMessage::Finish(generated::StreamFinish {
                stream_id,
                final_length: Some(bytes.len() as u64),
                sha256: Some(Sha256::digest(bytes).to_vec()),
            }),
            4,
        )
    }

    #[test]
    fn file_object_receive_is_chunked_verified_and_take_is_the_only_boundary() {
        let mut client = hello_for(Role::FullApp, [50; 16]);
        enable_file_receive(&mut client);
        let bytes = b"opaque file bytes";
        let object_id = "a".repeat(64);
        client
            .accept_stream(
                StreamMessage::Open(file_open(1, &object_id, "application/octet-stream", bytes)),
                1,
            )
            .unwrap();
        for (offset, chunk) in [(0, &bytes[..6]), (6, &bytes[6..])] {
            client
                .accept_stream(
                    StreamMessage::Data(generated::StreamData {
                        stream_id: 1,
                        offset: offset as u64,
                        data: chunk.to_vec(),
                    }),
                    2,
                )
                .unwrap();
        }
        finish_file(&mut client, 1, bytes).unwrap();
        assert!(client.take_stream_event().is_none());
        assert!(client.stream_outbound.iter().any(|envelope| matches!(
            envelope.body,
            Some(envelope::Body::StreamComplete(generated::StreamComplete {
                stream_id: 1
            }))
        )));
        assert_eq!(client.file_reserved_bytes, bytes.len() as u64);
        assert!(client
            .accept_stream(
                StreamMessage::Open(file_open(2, &object_id, "application/octet-stream", bytes)),
                5
            )
            .is_err());
        assert_eq!(client.file_reserved_bytes, bytes.len() as u64);
        assert_eq!(
            client.take_file_object(&object_id),
            Some(ReceivedFileObject {
                media_type: "application/octet-stream".into(),
                bytes: bytes.to_vec(),
            })
        );
        assert_eq!(client.file_reserved_bytes, 0);
        assert!(client.take_file_object(&object_id).is_none());
    }

    #[test]
    fn file_object_open_requires_role_capability_and_strict_metadata() {
        let bytes = b"x";
        let object_id = "b".repeat(64);
        let open = file_open(1, &object_id, "text/plain", bytes);
        let mut wrong_role = hello_for(Role::Automation, [51; 16]);
        enable_file_receive(&mut wrong_role);
        assert_eq!(
            wrong_role.accept_stream(StreamMessage::Open(open.clone()), 1),
            Err(ClientRuntimeError::PermissionDenied)
        );
        let mut denied = hello_for(Role::FullApp, [52; 16]);
        assert_eq!(
            denied.accept_stream(StreamMessage::Open(open), 1),
            Err(ClientRuntimeError::PermissionDenied)
        );

        for (id, media_type, size, hash) in [
            ("B".repeat(64), String::from("text/plain"), 1, vec![1; 32]),
            (object_id.clone(), String::new(), 1, vec![1; 32]),
            (
                object_id.clone(),
                String::from("text/\nplain"),
                1,
                vec![1; 32],
            ),
            (
                object_id.clone(),
                "x".repeat(MAX_FILE_MEDIA_TYPE_BYTES + 1),
                1,
                vec![1; 32],
            ),
            (
                object_id.clone(),
                String::from("text/plain"),
                0,
                vec![1; 32],
            ),
            (
                object_id.clone(),
                String::from("text/plain"),
                MAX_FILE_BYTES + 1,
                vec![1; 32],
            ),
            (
                object_id.clone(),
                String::from("text/plain"),
                1,
                vec![1; 31],
            ),
        ] {
            let mut client = hello_for(Role::FullApp, [53; 16]);
            enable_file_receive(&mut client);
            let mut invalid = file_open(2, &id, &media_type, bytes);
            let Some(generated::stream_open::Purpose::FileObject(file)) = &mut invalid.purpose
            else {
                unreachable!()
            };
            file.declared_size = size;
            file.sha256 = hash;
            assert!(client
                .accept_stream(StreamMessage::Open(invalid), 1)
                .is_err());
            assert_eq!(client.file_reserved_bytes, 0);
        }
    }

    #[test]
    fn file_object_corruption_duplicate_and_aggregate_fail_closed() {
        let mut client = hello_for(Role::FullApp, [54; 16]);
        enable_file_receive(&mut client);
        let bytes = b"payload";
        let object_id = "c".repeat(64);
        client
            .accept_stream(
                StreamMessage::Open(file_open(1, &object_id, "text/plain", bytes)),
                1,
            )
            .unwrap();
        assert!(client
            .accept_stream(
                StreamMessage::Open(file_open(2, &object_id, "text/plain", bytes)),
                1
            )
            .is_err());
        client
            .accept_stream(
                StreamMessage::Data(generated::StreamData {
                    stream_id: 1,
                    offset: 0,
                    data: bytes[..3].to_vec(),
                }),
                2,
            )
            .unwrap();
        assert!(finish_file(&mut client, 1, bytes).is_err());
        assert!(client.pending_file_objects.is_empty());
        assert_eq!(client.file_reserved_bytes, 0);

        client
            .accept_stream(
                StreamMessage::Open(file_open(2, &object_id, "text/plain", bytes)),
                5,
            )
            .unwrap();
        client
            .accept_stream(
                StreamMessage::Data(generated::StreamData {
                    stream_id: 2,
                    offset: 0,
                    data: bytes.to_vec(),
                }),
                6,
            )
            .unwrap();
        client
            .accept_stream(
                StreamMessage::HalfClose(generated::StreamHalfClose {
                    stream_id: 2,
                    direction: generated::HalfCloseDirection::SenderToReceiver as i32,
                }),
                7,
            )
            .unwrap();
        assert!(client
            .accept_stream(
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id: 2,
                    final_length: Some(bytes.len() as u64),
                    sha256: Some(vec![0; 32]),
                }),
                8
            )
            .is_err());
        assert!(client.pending_file_objects.is_empty());
        assert_eq!(client.file_reserved_bytes, 0);

        let mut full = file_open(3, &"d".repeat(64), "application/octet-stream", bytes);
        let Some(generated::stream_open::Purpose::FileObject(file)) = &mut full.purpose else {
            unreachable!()
        };
        file.declared_size = MAX_FILE_BYTES;
        client.accept_stream(StreamMessage::Open(full), 5).unwrap();
        assert!(client
            .accept_stream(
                StreamMessage::Open(file_open(
                    4,
                    &"e".repeat(64),
                    "application/octet-stream",
                    bytes
                )),
                6
            )
            .is_err());
        client
            .accept_stream(
                StreamMessage::Abort(stream::abort(3, generated::ErrorCode::Cancelled)),
                7,
            )
            .unwrap();
        assert_eq!(client.file_reserved_bytes, 0);
    }

    #[test]
    fn file_object_close_releases_ready_and_pending_accounting() {
        let mut client = hello_for(Role::FullApp, [55; 16]);
        enable_file_receive(&mut client);
        let bytes = b"done";
        let ready_id = "f".repeat(64);
        client
            .accept_stream(
                StreamMessage::Open(file_open(1, &ready_id, "text/plain", bytes)),
                1,
            )
            .unwrap();
        client
            .accept_stream(
                StreamMessage::Data(generated::StreamData {
                    stream_id: 1,
                    offset: 0,
                    data: bytes.to_vec(),
                }),
                2,
            )
            .unwrap();
        finish_file(&mut client, 1, bytes).unwrap();
        client
            .accept_stream(
                StreamMessage::Open(file_open(
                    2,
                    &"0".repeat(64),
                    "application/octet-stream",
                    b"pending",
                )),
                5,
            )
            .unwrap();
        client.close();
        assert!(client.file_objects.is_empty());
        assert!(client.pending_file_objects.is_empty());
        assert_eq!(client.file_reserved_bytes, 0);
    }

    #[test]
    fn graphics_blob_completes_chunked_and_is_exposed_by_object_id() {
        use sha2::{Digest, Sha256};
        let mut client = hello_for(Role::FullApp, [40; 16]);
        enable_graphics(&mut client);
        let bytes = b"chunked graphics";
        let mut projected = baseline(1);
        projected.graphics.push(generated::GraphicPlacement {
            object_id: "image".into(),
            width_cells: 1,
            height_cells: 1,
            ..Default::default()
        });
        client.presentation.apply_baseline(projected).unwrap();
        client
            .accept_graphics_stream(StreamMessage::Open(graphics_open(1, "image", bytes)), 1)
            .unwrap();
        for (offset, chunk) in [(0, &bytes[..7]), (7, &bytes[7..])] {
            client
                .accept_graphics_stream(
                    StreamMessage::Data(generated::StreamData {
                        stream_id: 1,
                        offset: offset as u64,
                        data: chunk.to_vec(),
                    }),
                    2 + offset as u64,
                )
                .unwrap();
        }
        client
            .accept_graphics_stream(
                StreamMessage::HalfClose(generated::StreamHalfClose {
                    stream_id: 1,
                    direction: generated::HalfCloseDirection::SenderToReceiver as i32,
                }),
                19,
            )
            .unwrap();
        client
            .accept_graphics_stream(
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id: 1,
                    final_length: Some(bytes.len() as u64),
                    sha256: Some(Sha256::digest(bytes).to_vec()),
                }),
                20,
            )
            .unwrap();
        assert_eq!(client.graphics_blob("image"), Some(bytes.as_slice()));
        assert!(matches!(
            client.take_stream_outbound().unwrap().body,
            Some(envelope::Body::StreamAccept(_))
        ));
        assert!(client
            .stream_outbound
            .iter()
            .any(|message| matches!(message.body, Some(envelope::Body::StreamComplete(_)))));
    }

    #[test]
    fn graphics_removed_before_completion_is_not_retained_and_recovers_aggregate_bound() {
        use sha2::{Digest, Sha256};
        let mut client = hello_for(Role::FullApp, [43; 16]);
        enable_graphics(&mut client);
        let bytes = b"removed graphics";
        let mut projected = baseline(1);
        projected.graphics.push(generated::GraphicPlacement {
            object_id: "image".into(),
            width_cells: 1,
            height_cells: 1,
            ..Default::default()
        });
        client.presentation.apply_baseline(projected).unwrap();
        client
            .accept_graphics_stream(StreamMessage::Open(graphics_open(1, "image", bytes)), 1)
            .unwrap();
        client.presentation.apply_baseline(baseline(2)).unwrap();
        client.retain_referenced_graphics();
        client
            .accept_graphics_stream(
                StreamMessage::Data(generated::StreamData {
                    stream_id: 1,
                    offset: 0,
                    data: bytes.to_vec(),
                }),
                2,
            )
            .unwrap();
        client
            .accept_graphics_stream(
                StreamMessage::HalfClose(generated::StreamHalfClose {
                    stream_id: 1,
                    direction: generated::HalfCloseDirection::SenderToReceiver as i32,
                }),
                3,
            )
            .unwrap();
        client
            .accept_graphics_stream(
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id: 1,
                    final_length: Some(bytes.len() as u64),
                    sha256: Some(Sha256::digest(bytes).to_vec()),
                }),
                4,
            )
            .unwrap();

        assert!(client.graphics_blob("image").is_none());
        assert_eq!(client.graphics_reserved_bytes, 0);
        assert!(client.stream_outbound.iter().any(|message| matches!(
            message.body,
            Some(envelope::Body::StreamComplete(generated::StreamComplete {
                stream_id: 1
            }))
        )));

        for index in 0..MAX_ATTACHMENT_GRAPHICS_BYTES / MAX_GRAPHICS_BLOB_BYTES {
            let mut aggregate = graphics_open(3 + index * 2, &format!("aggregate-{index}"), b"");
            let Some(generated::stream_open::Purpose::GraphicsBlob(purpose)) =
                aggregate.purpose.as_mut()
            else {
                unreachable!()
            };
            purpose.declared_size = MAX_GRAPHICS_BLOB_BYTES;
            client
                .accept_graphics_stream(StreamMessage::Open(aggregate), 5 + index)
                .unwrap();
        }
        assert_eq!(
            client.graphics_reserved_bytes,
            MAX_ATTACHMENT_GRAPHICS_BYTES
        );
    }

    #[test]
    fn graphics_failures_release_reservations_and_leave_no_object() {
        use sha2::{Digest, Sha256};
        let mut client = hello_for(Role::FullApp, [41; 16]);
        enable_graphics(&mut client);
        let bytes = b"payload";
        client
            .accept_graphics_stream(StreamMessage::Open(graphics_open(1, "image", bytes)), 1)
            .unwrap();
        assert_eq!(
            client.accept_graphics_stream(
                StreamMessage::Open(graphics_open(1, "duplicate", bytes)),
                2,
            ),
            Err(ClientRuntimeError::ProtocolViolation)
        );
        assert_eq!(client.graphics_reserved_bytes, 0);

        client
            .accept_graphics_stream(StreamMessage::Open(graphics_open(2, "reserved", bytes)), 3)
            .unwrap();
        assert_eq!(client.graphics_reserved_bytes, bytes.len() as u64);
        assert_eq!(
            client.accept_graphics_stream(
                StreamMessage::Open(graphics_open(4, "reserved", bytes)),
                4,
            ),
            Err(ClientRuntimeError::ProtocolViolation)
        );
        assert_eq!(client.graphics_reserved_bytes, bytes.len() as u64);
        assert!(client.pending_graphics.contains_key(&2));
        client
            .granted_capabilities
            .remove(&(Capability::ArtifactReceive as i32));
        assert_eq!(
            client
                .accept_graphics_stream(StreamMessage::Open(graphics_open(6, "denied", bytes)), 5,),
            Err(ClientRuntimeError::ProtocolViolation)
        );
        assert_eq!(client.graphics_reserved_bytes, bytes.len() as u64);
        client
            .granted_capabilities
            .insert(Capability::ArtifactReceive as i32);
        client
            .accept_graphics_stream(
                StreamMessage::Abort(stream::abort(2, generated::ErrorCode::Cancelled)),
                6,
            )
            .unwrap();
        assert_eq!(client.graphics_reserved_bytes, 0);
        assert!(!client.pending_graphics.contains_key(&2));
        assert!(client.graphics_blob("reserved").is_none());
        client.release_graphics_stream(2);
        assert_eq!(client.graphics_reserved_bytes, 0);

        client
            .accept_graphics_stream(StreamMessage::Open(graphics_open(3, "image", bytes)), 7)
            .unwrap();
        assert_eq!(
            client.accept_graphics_stream(
                StreamMessage::Data(generated::StreamData {
                    stream_id: 3,
                    offset: 1,
                    data: bytes.to_vec(),
                }),
                2,
            ),
            Err(ClientRuntimeError::ProtocolViolation)
        );
        assert_eq!(client.graphics_reserved_bytes, 0);
        assert!(client.graphics_blob("image").is_none());

        client
            .accept_graphics_stream(StreamMessage::Open(graphics_open(5, "digest", bytes)), 3)
            .unwrap();
        client
            .accept_graphics_stream(
                StreamMessage::Data(generated::StreamData {
                    stream_id: 5,
                    offset: 0,
                    data: bytes.to_vec(),
                }),
                4,
            )
            .unwrap();
        assert_eq!(
            client.accept_graphics_stream(
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id: 5,
                    final_length: Some(bytes.len() as u64),
                    sha256: Some(Sha256::digest(b"wrong").to_vec()),
                }),
                5,
            ),
            Err(ClientRuntimeError::ProtocolViolation)
        );
        assert_eq!(client.graphics_reserved_bytes, 0);
        assert_eq!(
            client.accept_graphics_stream(
                StreamMessage::Data(generated::StreamData {
                    stream_id: 999,
                    offset: 0,
                    data: vec![1],
                }),
                6,
            ),
            Err(ClientRuntimeError::ProtocolViolation)
        );
    }

    #[test]
    fn graphics_bounds_references_lineage_and_close_release_memory() {
        let mut client = hello_for(Role::FullApp, [42; 16]);
        enable_graphics(&mut client);
        let oversized = vec![0; MAX_GRAPHICS_BLOB_BYTES as usize + 1];
        assert_eq!(
            client.accept_graphics_stream(
                StreamMessage::Open(graphics_open(1, "oversized", &oversized)),
                1,
            ),
            Err(ClientRuntimeError::ProtocolViolation)
        );

        client.graphics_objects.insert("stale".into(), vec![1, 2]);
        client.graphics_reserved_bytes = 2;
        let mut projected = baseline(1);
        projected.graphics.push(generated::GraphicPlacement {
            object_id: "missing".into(),
            ..Default::default()
        });
        projected.graphics[0].width_cells = 1;
        projected.graphics[0].height_cells = 1;
        client.presentation.apply_baseline(projected).unwrap();
        client.retain_referenced_graphics();
        assert!(client.graphics_blob("stale").is_none());
        assert!(client.presentation.semantic().is_some());
        assert!(client.graphics_object_referenced("missing"));

        client.pending_graphics.insert(
            9,
            PendingGraphicsObject {
                object_id: "partial".into(),
                declared_size: 3,
                bytes: vec![1],
            },
        );
        client.graphics_reserved_bytes = 3;
        client.close();
        assert_eq!(client.graphics_reserved_bytes, 0);
        assert!(client.pending_graphics.is_empty());
    }

    fn artifact_manifest(bytes: &[u8]) -> generated::SignedUpdateManifest {
        let manifest = generated::UpdateManifest {
            format_version: 1,
            key_id: "release".into(),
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
        };
        generated::SignedUpdateManifest {
            manifest_protobuf: manifest.encode_to_vec(),
            signatures: vec![generated::UpdateSignature {
                key_id: "release".into(),
                signature: vec![1; 64],
            }],
        }
    }

    fn enable_artifact_upload(client: &mut ClientLinkRuntime) {
        client
            .granted_capabilities
            .insert(Capability::UpdateStage as i32);
    }

    #[test]
    fn artifact_upload_open_credit_data_finish_complete_is_bounded_and_opaque() {
        let bytes = b"artifact bytes";
        let mut client = hello_for(Role::Automation, [55; 16]);
        enable_artifact_upload(&mut client);
        let (stream_id, object_id) = client
            .start_artifact_upload(artifact_manifest(bytes))
            .unwrap();
        assert_eq!(object_id.len(), 64);
        assert!(object_id.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(!object_id.contains("artifact"));
        assert!(matches!(
            client.take_stream_outbound().unwrap().body,
            Some(envelope::Body::StreamOpen(_))
        ));

        client
            .accept_stream(
                StreamMessage::Accept(generated::StreamAccept {
                    stream_id,
                    initial_credit_bytes: DEFAULT_STREAM_CREDIT,
                }),
                2,
            )
            .unwrap();
        assert_eq!(
            client.artifact_upload_credit(stream_id),
            Some(DEFAULT_STREAM_CREDIT)
        );
        client
            .queue_artifact_data(stream_id, 0, bytes.to_vec())
            .unwrap();
        assert_eq!(client.artifact_queued_bytes, bytes.len());
        assert!(matches!(
            client.take_stream_outbound().unwrap().body,
            Some(envelope::Body::StreamData(generated::StreamData {
                offset: 0,
                ..
            }))
        ));
        assert_eq!(client.artifact_queued_bytes, 0);
        client.finish_artifact_upload(stream_id).unwrap();
        assert!(matches!(
            client.take_stream_outbound().unwrap().body,
            Some(envelope::Body::StreamHalfClose(_))
        ));
        assert!(matches!(
            client.take_stream_outbound().unwrap().body,
            Some(envelope::Body::StreamFinish(_))
        ));
        client
            .accept_stream(
                StreamMessage::Complete(generated::StreamComplete { stream_id }),
                3,
            )
            .unwrap();
        assert_eq!(
            client.take_artifact_upload_result(),
            Some(ArtifactUploadResult::Complete {
                stream_id,
                object_id
            })
        );
        assert!(client.artifact_upload_manifest(stream_id).is_none());
    }

    #[test]
    fn artifact_upload_length_and_digest_failures_abort_and_release() {
        for sent in [b"short".as_slice(), b"wrong digest!!".as_slice()] {
            let expected = b"artifact bytes";
            let mut client = hello_for(Role::Automation, [54; 16]);
            enable_artifact_upload(&mut client);
            let (stream_id, _) = client
                .start_artifact_upload(artifact_manifest(expected))
                .unwrap();
            client.take_stream_outbound();
            client
                .accept_stream(
                    StreamMessage::Accept(generated::StreamAccept {
                        stream_id,
                        initial_credit_bytes: DEFAULT_STREAM_CREDIT,
                    }),
                    1,
                )
                .unwrap();
            client
                .queue_artifact_data(stream_id, 0, sent.to_vec())
                .unwrap();
            client.take_stream_outbound();
            assert_eq!(
                client.finish_artifact_upload(stream_id),
                Err(ClientRuntimeError::ProtocolViolation)
            );
            assert!(client.artifact_upload_manifest(stream_id).is_none());
            assert!(
                matches!(client.take_artifact_upload_result(), Some(ArtifactUploadResult::Aborted { stream_id: id, .. }) if id == stream_id)
            );
            assert!(client
                .stream_outbound
                .iter()
                .any(|envelope| matches!(envelope.body, Some(envelope::Body::StreamAbort(_)))));
        }
    }

    #[test]
    fn artifact_upload_rejects_permissions_concurrency_and_cleans_abort_drain_close() {
        let bytes = b"x";
        let mut denied = hello_for(Role::Automation, [56; 16]);
        assert_eq!(
            denied.start_artifact_upload(artifact_manifest(bytes)),
            Err(ClientRuntimeError::PermissionDenied)
        );
        let mut wrong_role = hello_for(Role::TerminalObserve, [57; 16]);
        enable_artifact_upload(&mut wrong_role);
        assert_eq!(
            wrong_role.start_artifact_upload(artifact_manifest(bytes)),
            Err(ClientRuntimeError::PermissionDenied)
        );

        let mut client = hello_for(Role::Automation, [58; 16]);
        enable_artifact_upload(&mut client);
        let mut ids = Vec::new();
        for _ in 0..MAX_ARTIFACT_UPLOADS {
            ids.push(
                client
                    .start_artifact_upload(artifact_manifest(bytes))
                    .unwrap()
                    .0,
            );
        }
        assert_eq!(
            client.start_artifact_upload(artifact_manifest(bytes)),
            Err(ClientRuntimeError::Transport)
        );
        assert!(client.abort_artifact_upload(ids[0], generated::ErrorCode::Cancelled));
        assert!(
            matches!(client.take_artifact_upload_result(), Some(ArtifactUploadResult::Aborted { stream_id, .. }) if stream_id == ids[0])
        );
        client.close();
        assert!(client.pending_artifact_uploads.is_empty());
        assert_eq!(client.artifact_queued_bytes, 0);

        let mut draining = hello_for(Role::Automation, [59; 16]);
        enable_artifact_upload(&mut draining);
        draining
            .start_artifact_upload(artifact_manifest(bytes))
            .unwrap();
        draining
            .accept_drain(generated::Drain {
                reason: "handoff".into(),
                deadline_ms: 1,
                reconnect_required: false,
                destination_server_lineage: vec![],
            })
            .unwrap();
        assert!(draining.pending_artifact_uploads.is_empty());
        assert!(matches!(
            draining.take_stream_outbound().and_then(|e| e.body),
            Some(envelope::Body::DrainReady(_))
        ));
    }

    #[test]
    fn new_server_instance_discards_projection_and_requires_baseline() {
        let mut client = hello_for(Role::FullApp, [4; 16]);
        client.server_instance_id = Some([1; 16]);
        client.last_server_message_id = 9;
        client.presentation.apply_baseline(baseline(1)).unwrap();
        client
            .graphics_objects
            .insert("old-lineage".into(), vec![1]);
        client.graphics_reserved_bytes = 1;
        let envelope = Envelope {
            protocol_major: 1,
            protocol_minor: 0,
            server_instance_id: vec![2; 16],
            attachment_id: vec![4; 16],
            message_id: 1,
            priority: Priority::ResponseState as i32,
            body: Some(envelope::Body::ServerHello(ServerHello {
                product: Some(product_identity()),
                process_epoch: vec![3; 16],
                session_id: "test".into(),
                principal: Some(generated::TransportPrincipal {
                    kind: generated::PrincipalKind::UnixUid as i32,
                    server_evidence: Some(generated::transport_principal::ServerEvidence::UnixUid(
                        1,
                    )),
                }),
                role: Role::FullApp as i32,
                granted_capabilities: vec![Capability::TerminalRead as i32],
                presentation_encoding: PresentationEncoding::SemanticCells as i32,
                limits: Some(production_limits()),
                state: generated::AttachmentState::Active as i32,
            })),
        };
        client.accept_server_envelope(envelope).unwrap();
        assert!(client.presentation.baseline_required());
        assert_eq!(client.runtime_state.revision(Domain::Session), None);
        assert!(client.graphics_blob("old-lineage").is_none());
        assert_eq!(client.graphics_reserved_bytes, 0);
    }
}
