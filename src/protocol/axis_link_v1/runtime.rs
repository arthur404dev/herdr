//! Canonical server-owned typed runtime boundary. This is intentionally not wired to AppState.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Condvar, Mutex, MutexGuard,
};
use std::time::Instant;

use prost::Message;
use sha2::{Digest, Sha256};

use super::attachment::{
    AttachmentManager, ForcedCleanup, LifecycleError, PrincipalVerifier, RandomSource,
    ReconnectBinding, ResourceOwner, StateProvider, TransportPrincipal, VerifiedPrincipal,
    MAX_RECONNECT_NONCES, RECONNECT_TTL,
};
use super::contract::StreamPurpose;
#[cfg(test)]
use super::core::{decode_envelope, EnqueueError};
use super::core::{
    CoalesceKey, Outbound, OutboundScheduler, QueueClass, MAX_CLIENTS, MAX_FRAME_BYTES,
    MAX_INBOUND_BYTES, MAX_RELIABLE_BYTES, MAX_RELIABLE_MESSAGES,
};
use super::generated::{
    self, delta, snapshot, Capability, Delta, Domain, Envelope, OperationCode,
    PresentationEncoding, Request, Response, Role, Snapshot,
};
use super::operation::{
    metadata, validate_arguments, validate_result, CommitSemantics, HandoffPolicy, MutationPolicy,
    OperationMetadata, ResultKind, OPERATION_COUNT,
};
use super::presentation::{PresentationError, PresentationPublisher};
use super::request::{
    error_response, BeginOutcome, CancelOutcome, Clock, Delivery, RequestEngine, SystemClock,
    MAX_ACTIVE_REQUESTS, MAX_IDEMPOTENCY_KEY_BYTES, MAX_REQUEST_DEADLINE_MS,
};
#[cfg(test)]
use super::staging::MemoryStreamStorage;
#[cfg(not(test))]
use super::staging::UnavailableStreamStorage;
use super::staging::{FinalizedObject, StreamStorage};
use super::state::{
    delta_matches, snapshot_matches, PublishOutcome, Resume, RuntimeState, StateError,
    TargetOwnership, DOMAINS,
};
use super::stream::{
    PurposeSpec, StagingPolicy, StreamEffect, StreamFailure, StreamMessage, StreamPeer,
    StreamRelease, MAX_STREAMS_PER_ATTACHMENT, MAX_STREAM_DATA,
};
use super::update_manifest_verifier::{
    production_update_manifest_verifier, UpdateManifestPolicy, UpdateManifestVerifier,
};

pub const MAX_SERVER_INBOUND_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_STAGED_BYTES_PER_ATTACHMENT: u64 = 256 * 1024 * 1024;
pub const MAX_STAGED_BYTES_SERVER: u64 = 1024 * 1024 * 1024;
pub const MAX_STAGED_OBJECTS_PER_ATTACHMENT: usize = 64;
pub const MAX_STAGED_OBJECTS_SERVER: usize = 256;
pub const MAX_BASELINE_BYTES: usize = 1024 * 1024;
pub const MAX_SUBSCRIPTIONS: usize = 64;
pub const MAX_RUNTIME_AUDIT: usize = 1024;
const MAX_RUNTIME_CLEANUP_ATTEMPTS: u8 = 3;
const MAX_PENDING_STREAM_TERMINALS_PER_ATTACHMENT: usize = 128;
const MAX_CLIENT_EFFECT_ERROR_DETAIL_BYTES: usize = 4096;
const SERVER_EFFECT_REQUEST_ID_START: u64 = 1 << 63;
const MAX_FINALIZED_CLIPBOARD_OBJECTS: usize = 256;
const MAX_FINALIZED_ARTIFACTS: usize = 256;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CodecState {
    pub protocol_major: u32,
    pub protocol_minor: u32,
    pub buffered_inbound_bytes: usize,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SequenceState {
    pub last_inbound: u64,
    pub next_outbound: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StagedUsage {
    pub bytes: u64,
    pub objects: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StateDelivery {
    Snapshot(Snapshot),
    Delta(Delta),
    Resync(generated::ResyncRequired),
}

const MAX_EVENT_WAIT_UPDATES: usize = 64;

#[derive(Default)]
struct EventWaitQueueState {
    updates: VecDeque<Delta>,
    terminal: Option<generated::ErrorCode>,
}

#[derive(Default)]
struct EventWaitQueue {
    state: Mutex<EventWaitQueueState>,
    ready: Condvar,
}

impl EventWaitQueue {
    fn push(&self, delta: Delta) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.terminal.is_some() {
            return;
        }
        if state.updates.len() == MAX_EVENT_WAIT_UPDATES {
            state.terminal = Some(generated::ErrorCode::ResourceExhausted);
        } else {
            state.updates.push_back(delta);
        }
        self.ready.notify_one();
    }

    fn close(&self, error: generated::ErrorCode) {
        if let Ok(mut state) = self.state.lock() {
            state.terminal.get_or_insert(error);
            self.ready.notify_one();
        }
    }
}

pub(crate) struct EventWaitReceiver(Arc<EventWaitQueue>);

impl EventWaitReceiver {
    pub(crate) fn recv_until(&self, deadline: Instant) -> Result<Delta, generated::ErrorCode> {
        let mut state = self
            .0
            .state
            .lock()
            .map_err(|_| generated::ErrorCode::Unavailable)?;
        loop {
            if let Some(update) = state.updates.pop_front() {
                return Ok(update);
            }
            if let Some(error) = state.terminal {
                return Err(error);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(generated::ErrorCode::DeadlineExceeded);
            }
            let (next, timed_out) = self
                .0
                .ready
                .wait_timeout(state, remaining)
                .map_err(|_| generated::ErrorCode::Unavailable)?;
            state = next;
            if timed_out.timed_out() && state.updates.is_empty() && state.terminal.is_none() {
                return Err(generated::ErrorCode::DeadlineExceeded);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn test_new() -> Self {
        Self(Arc::new(EventWaitQueue::default()))
    }

    #[cfg(test)]
    pub(crate) fn test_push(&self, delta: Delta) {
        self.0.push(delta);
    }
}

struct PendingEventWait {
    domain: Domain,
    after_revision: u64,
    queue: Arc<EventWaitQueue>,
}

#[derive(Clone, Debug)]
struct PendingStreamTerminal {
    body: generated::envelope::Body,
    release: Option<StreamRelease>,
}

#[derive(Clone, Debug)]
pub struct GraphicsBlob {
    pub purpose: generated::GraphicsBlobPurpose,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServerClipboardTextCompletion {
    pub attachment_id: [u8; 16],
    pub text: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FinalizedClipboardPaste {
    pub attachment_id: [u8; 16],
    pub receiver_object_id: String,
    pub media_type: String,
    pub declared_size: u64,
    pub sha256: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ClipboardBlobMetadata {
    sender_object_id: String,
    media_type: String,
    declared_size: u64,
    sha256: Vec<u8>,
    prefix: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FinalizedClipboardObject {
    receiver_object_id: String,
    media_type: String,
    declared_size: u64,
    sha256: Vec<u8>,
    correlated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FinalizedArtifact {
    pub receiver_object_id: String,
    pub sender_object_id: String,
    pub identity: generated::UpdateArtifactIdentity,
    pub signed_manifest: generated::SignedUpdateManifest,
    pub declared_size: u64,
    pub sha256: Vec<u8>,
    pub export_path: PathBuf,
}

#[derive(Clone, Debug)]
struct ArtifactMetadata {
    attachment_id: [u8; 16],
    sender_object_id: String,
    signed_manifest: generated::SignedUpdateManifest,
    channel: generated::UpdateChannel,
    anti_rollback_sequence: u64,
    declared_size: u64,
    sha256: Vec<u8>,
}

#[derive(Clone, Debug)]
struct FinalizedArtifactEntry {
    metadata: ArtifactMetadata,
    identity: generated::UpdateArtifactIdentity,
    receiver_object_id: String,
    claimed: bool,
}

#[derive(Clone, Debug)]
pub enum GraphicsPresentation {
    Baseline(generated::PresentationBaseline),
    Frame(generated::PresentationFrame),
}

#[derive(Clone, Debug)]
struct PendingGraphicsBlob {
    bytes: Vec<u8>,
    offset: usize,
    credit: u64,
    ready: bool,
    half_closed: bool,
    finished: bool,
    sha256: Vec<u8>,
}

/// Non-owning codec/scheduler/accounting indexes for one authoritative AttachmentManager record.
pub struct AttachmentRuntime {
    server_instance_id: [u8; 16],
    attachment_id: [u8; 16],
    codec: CodecState,
    scheduler: OutboundScheduler,
    sequences: SequenceState,
    /// Derived delivery cursor index; AttachmentManager owns subscription lifecycle.
    subscription_cursors: BTreeMap<Domain, u64>,
    pending_resync: BTreeSet<Domain>,
    baseline: Option<Vec<u8>>,
    presentation: PresentationPublisher,
    inbound_bytes: usize,
    staged_bytes: u64,
    staged_objects: BTreeMap<String, u64>,
    #[cfg(test)]
    dequeued_state: VecDeque<StateDelivery>,
    #[cfg(test)]
    dequeued_deliveries: VecDeque<Delivery>,
    stream_bytes_in_flight: usize,
}

impl AttachmentRuntime {
    fn enqueue_state(&mut self, event: StateDelivery, now_ms: u64) {
        let (domain, current_revision) = match &event {
            StateDelivery::Snapshot(snapshot) => (snapshot.domain, snapshot.revision),
            StateDelivery::Delta(delta) => (delta.domain, delta.revision),
            StateDelivery::Resync(resync) => (resync.domain, resync.current_revision),
        };
        let key = CoalesceKey::State(domain);
        let event = if self.scheduler.contains_coalesce(&key) {
            self.pending_resync
                .insert(Domain::try_from(domain).unwrap_or(Domain::Unspecified));
            StateDelivery::Resync(generated::ResyncRequired {
                domain,
                oldest_available_revision: current_revision,
                current_revision,
            })
        } else {
            event
        };
        let body = match event {
            StateDelivery::Snapshot(value) => generated::envelope::Body::Snapshot(value),
            StateDelivery::Delta(value) => generated::envelope::Body::Delta(value),
            StateDelivery::Resync(value) => generated::envelope::Body::ResyncRequired(value),
        };
        let envelope = Envelope {
            protocol_major: self.codec.protocol_major,
            protocol_minor: self.codec.protocol_minor,
            server_instance_id: self.server_instance_id.to_vec(),
            attachment_id: self.attachment_id.to_vec(),
            message_id: self.sequences.next_outbound,
            priority: generated::Priority::ResponseState as i32,
            body: Some(body),
        };
        self.sequences.next_outbound = self.sequences.next_outbound.saturating_add(1);
        let queued = self.scheduler.enqueue(
            Outbound {
                bytes: envelope.encode_to_vec(),
                class: QueueClass::ResponseState,
                reserved: false,
                coalesce: Some(key.clone()),
            },
            now_ms,
        );
        if queued.is_err() {
            self.pending_resync
                .insert(Domain::try_from(domain).unwrap_or(Domain::Unspecified));
            let resync = Envelope {
                protocol_major: self.codec.protocol_major,
                protocol_minor: self.codec.protocol_minor,
                server_instance_id: self.server_instance_id.to_vec(),
                attachment_id: self.attachment_id.to_vec(),
                message_id: envelope.message_id,
                priority: generated::Priority::ResponseState as i32,
                body: Some(generated::envelope::Body::ResyncRequired(
                    generated::ResyncRequired {
                        domain,
                        oldest_available_revision: current_revision,
                        current_revision,
                    },
                )),
            };
            if self
                .scheduler
                .enqueue(
                    Outbound {
                        bytes: resync.encode_to_vec(),
                        class: QueueClass::ResponseState,
                        reserved: true,
                        coalesce: Some(key),
                    },
                    now_ms,
                )
                .is_err()
            {
                self.pending_resync
                    .insert(Domain::try_from(domain).unwrap_or(Domain::Unspecified));
            }
        }
    }

    #[cfg(test)]
    pub fn drain_state(&mut self) -> Vec<StateDelivery> {
        let mut state = self.dequeued_state.drain(..).collect::<Vec<_>>();
        while let Some(item) = self.scheduler.pop() {
            self.record_dequeued(item, &mut state);
        }
        state
    }

    #[cfg(test)]
    fn record_dequeued(&mut self, item: Outbound, state: &mut Vec<StateDelivery>) {
        let Ok(envelope) = decode_envelope(item.bytes.as_slice()) else {
            return;
        };
        match envelope.body {
            Some(generated::envelope::Body::Snapshot(value)) => {
                state.push(StateDelivery::Snapshot(value));
            }
            Some(generated::envelope::Body::Delta(value)) => {
                state.push(StateDelivery::Delta(value));
            }
            Some(generated::envelope::Body::ResyncRequired(value)) => {
                if let Ok(domain) = Domain::try_from(value.domain) {
                    self.pending_resync.remove(&domain);
                }
                state.push(StateDelivery::Resync(value));
            }
            Some(generated::envelope::Body::Response(response)) => {
                self.dequeued_deliveries.push_back(Delivery {
                    attachment_id: self.attachment_id,
                    response,
                });
            }
            _ => {}
        }
    }

    fn enqueue_terminal(
        &mut self,
        response: Response,
        reserved: bool,
        now_ms: u64,
    ) -> Result<(), RuntimeError> {
        if response.encoded_len() > MAX_RELIABLE_BYTES {
            return Err(RuntimeError::ResourceExhausted);
        }
        let envelope = Envelope {
            protocol_major: self.codec.protocol_major,
            protocol_minor: self.codec.protocol_minor,
            server_instance_id: self.server_instance_id.to_vec(),
            attachment_id: self.attachment_id.to_vec(),
            message_id: self.sequences.next_outbound,
            priority: generated::Priority::ResponseState as i32,
            body: Some(generated::envelope::Body::Response(response)),
        };
        let bytes = envelope.encode_to_vec();
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(RuntimeError::ResourceExhausted);
        }
        self.sequences.next_outbound = self.sequences.next_outbound.saturating_add(1);
        self.scheduler
            .enqueue(
                Outbound {
                    bytes,
                    class: QueueClass::ResponseState,
                    reserved,
                    coalesce: None,
                },
                now_ms,
            )
            .map_err(|_| RuntimeError::ResourceExhausted)
    }

    fn enqueue_response_body(
        &mut self,
        body: generated::envelope::Body,
        now_ms: u64,
    ) -> Result<(), RuntimeError> {
        if super::core::body_priority(&body) != generated::Priority::ResponseState {
            return Err(RuntimeError::InvalidArgument);
        }
        let envelope = self.outbound_envelope(body)?;
        let bytes = envelope.encode_to_vec();
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(RuntimeError::ResourceExhausted);
        }
        self.scheduler
            .enqueue(
                Outbound {
                    bytes,
                    class: QueueClass::ResponseState,
                    reserved: false,
                    coalesce: None,
                },
                now_ms,
            )
            .map_err(|_| RuntimeError::ResourceExhausted)?;
        self.sequences.next_outbound = self.sequences.next_outbound.saturating_add(1);
        Ok(())
    }

    fn enqueue_stream_body(
        &mut self,
        body: generated::envelope::Body,
        now_ms: u64,
    ) -> Result<(), RuntimeError> {
        let class = match super::core::body_priority(&body) {
            generated::Priority::Control => QueueClass::Control,
            generated::Priority::Stream => QueueClass::Stream,
            _ => return Err(RuntimeError::InvalidArgument),
        };
        let message_id = self.sequences.next_outbound;
        let next_message_id = message_id
            .checked_add(1)
            .ok_or(RuntimeError::ResourceExhausted)?;
        let envelope = Envelope {
            protocol_major: self.codec.protocol_major,
            protocol_minor: self.codec.protocol_minor,
            server_instance_id: self.server_instance_id.to_vec(),
            attachment_id: self.attachment_id.to_vec(),
            message_id,
            priority: match class {
                QueueClass::Control => generated::Priority::Control as i32,
                QueueClass::Stream => generated::Priority::Stream as i32,
                _ => unreachable!(),
            },
            body: Some(body),
        };
        let bytes = envelope.encode_to_vec();
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(RuntimeError::ResourceExhausted);
        }
        self.scheduler
            .enqueue(
                Outbound {
                    bytes,
                    class,
                    reserved: class == QueueClass::Control,
                    coalesce: None,
                },
                now_ms,
            )
            .map_err(|_| RuntimeError::ResourceExhausted)?;
        self.sequences.next_outbound = next_message_id;
        Ok(())
    }

    fn writer_dequeue(&mut self) -> Option<Vec<u8>> {
        let item = self.scheduler.pop()?;
        let mut envelope = Envelope::decode(item.bytes.as_slice()).ok()?;
        // Priority scheduling reorders queued classes, so wire sequence belongs to delivery order.
        envelope.message_id = self.sequences.next_outbound;
        self.sequences.next_outbound = self.sequences.next_outbound.saturating_add(1);
        Some(envelope.encode_to_vec())
    }

    #[cfg(test)]
    fn drain_terminal(&mut self) -> Vec<Delivery> {
        let mut state = Vec::new();
        while let Some(bytes) = self.writer_dequeue() {
            self.record_dequeued(
                Outbound {
                    bytes,
                    class: QueueClass::ResponseState,
                    reserved: false,
                    coalesce: None,
                },
                &mut state,
            );
        }
        self.dequeued_state.extend(state);
        self.dequeued_deliveries.drain(..).collect()
    }

    #[cfg(test)]
    pub fn enqueue_reliable(
        &mut self,
        envelope: Envelope,
        now_ms: u64,
    ) -> Result<(), RuntimeError> {
        self.scheduler
            .enqueue(
                Outbound {
                    bytes: envelope.encode_to_vec(),
                    class: QueueClass::ResponseState,
                    reserved: false,
                    coalesce: None,
                },
                now_ms,
            )
            .map_err(|error| match error {
                EnqueueError::Full | EnqueueError::HardClose => RuntimeError::ResourceExhausted,
            })
    }

    pub fn set_baseline(&mut self, baseline: Vec<u8>) -> Result<(), RuntimeError> {
        if baseline.len() > MAX_BASELINE_BYTES {
            return Err(RuntimeError::ResourceExhausted);
        }
        self.baseline = Some(baseline);
        Ok(())
    }

    fn enqueue_presentation_baseline(
        &mut self,
        baseline: generated::PresentationBaseline,
        now_ms: u64,
    ) -> Result<(), RuntimeError> {
        let mut next = self.presentation.clone();
        next.install_baseline(&baseline)
            .map_err(RuntimeError::from_presentation)?;
        self.scheduler.remove_coalesce(&CoalesceKey::Presentation);
        let envelope = self.outbound_envelope(generated::envelope::Body::PresentationBaseline(
            baseline.clone(),
        ))?;
        let bytes = envelope.encode_to_vec();
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(RuntimeError::ResourceExhausted);
        }
        self.scheduler
            .enqueue(
                Outbound {
                    bytes,
                    class: QueueClass::Presentation,
                    reserved: false,
                    coalesce: None,
                },
                now_ms,
            )
            .map_err(|_| RuntimeError::ResourceExhausted)?;
        self.sequences.next_outbound = self.sequences.next_outbound.saturating_add(1);
        self.baseline = Some(baseline.encode_to_vec());
        self.presentation = next;
        Ok(())
    }

    fn enqueue_presentation_frame(
        &mut self,
        frame: generated::PresentationFrame,
        now_ms: u64,
    ) -> Result<(), RuntimeError> {
        let key = CoalesceKey::Presentation;
        if self.scheduler.contains_coalesce(&key) {
            self.presentation.require_baseline();
            return Err(RuntimeError::BaselineRequired);
        }
        let mut next = self.presentation.clone();
        next.accept_frame(&frame)
            .map_err(RuntimeError::from_presentation)?;
        let envelope =
            self.outbound_envelope(generated::envelope::Body::PresentationFrame(frame))?;
        let bytes = envelope.encode_to_vec();
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(RuntimeError::ResourceExhausted);
        }
        self.scheduler
            .enqueue(
                Outbound {
                    bytes,
                    class: QueueClass::Presentation,
                    reserved: false,
                    coalesce: Some(key),
                },
                now_ms,
            )
            .map_err(|_| RuntimeError::ResourceExhausted)?;
        self.sequences.next_outbound = self.sequences.next_outbound.saturating_add(1);
        self.presentation = next;
        Ok(())
    }

    fn outbound_envelope(&self, body: generated::envelope::Body) -> Result<Envelope, RuntimeError> {
        if self.sequences.next_outbound == u64::MAX {
            return Err(RuntimeError::ResourceExhausted);
        }
        Ok(Envelope {
            protocol_major: self.codec.protocol_major,
            protocol_minor: self.codec.protocol_minor,
            server_instance_id: self.server_instance_id.to_vec(),
            attachment_id: self.attachment_id.to_vec(),
            message_id: self.sequences.next_outbound,
            priority: super::core::body_priority(&body) as i32,
            body: Some(body),
        })
    }
}

#[derive(Clone)]
struct RuntimeStateHandle(Arc<Mutex<RuntimeState>>);
impl RuntimeStateHandle {
    fn new(state: RuntimeState) -> Self {
        Self(Arc::new(Mutex::new(state)))
    }
    fn lock(&self) -> Result<MutexGuard<'_, RuntimeState>, RuntimeError> {
        self.0.lock().map_err(|_| RuntimeError::Unavailable)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SensitiveAuditOutcome {
    Succeeded,
    Denied(generated::ErrorCode),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SensitiveAuditContext {
    pub principal_ref: [u8; 32],
    pub workspace_id: String,
    pub pane_id: String,
    pub ownership_generation: u64,
    pub target_attachment_id: [u8; 16],
    pub capability: Capability,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeAudit {
    RequestCancelled(u64),
    SensitiveEffect {
        request_id: u64,
        operation: OperationCode,
        context: SensitiveAuditContext,
        outcome: SensitiveAuditOutcome,
    },
    ClientEffectResultIgnored {
        attachment_id: [u8; 16],
        request_id: u64,
    },
    ServerClientEffect {
        attachment_id: [u8; 16],
        request_id: u64,
        capability: Capability,
        completed: bool,
    },
    CleanupFailed {
        request_id: u64,
    },
    StreamAborted(u64),
    TerminalInputRejected {
        pane_id: String,
        ownership_generation: u64,
    },
    TerminalTakeover {
        pane_id: String,
        ownership_generation: u64,
    },
    Unsubscribed(i32),
    PortUnmapped(u64),
    Forced(ForcedCleanup),
}

#[derive(Clone)]
struct RecordedAudit {
    timestamp_unix_millis: u64,
    attachment_id: Option<[u8; 16]>,
    event: RuntimeAudit,
}

#[derive(Clone)]
struct RuntimeProvider<C: Clock> {
    state: RuntimeStateHandle,
    requests: Arc<Mutex<RequestEngine>>,
    clock: Arc<C>,
    audit: Arc<Mutex<VecDeque<RecordedAudit>>>,
    operation_services: Arc<Mutex<RegisteredOperationServices>>,
}
impl<C: Clock> RuntimeProvider<C> {
    fn audit(&self, attachment_id: Option<[u8; 16]>, event: RuntimeAudit) {
        if let Ok(mut audit) = self.audit.lock() {
            if audit.len() == MAX_RUNTIME_AUDIT {
                audit.pop_front();
            }
            audit.push_back(RecordedAudit {
                timestamp_unix_millis: self.clock.now_ms(),
                attachment_id,
                event,
            });
        }
    }
}
impl<C: Clock> ResourceOwner for RuntimeProvider<C> {
    fn cancel_request(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
    ) -> Result<(), LifecycleError> {
        self.operation_services
            .lock()
            .map_err(|_| LifecycleError::Unavailable)?
            .cleanup
            .cancel_job(attachment_id, request_id)?;
        self.requests
            .lock()
            .map_err(|_| LifecycleError::Unavailable)?
            .cancel(attachment_id, request_id);
        self.audit(
            Some(attachment_id),
            RuntimeAudit::RequestCancelled(request_id),
        );
        Ok(())
    }
    fn abort_stream(
        &mut self,
        attachment_id: [u8; 16],
        stream_id: u64,
    ) -> Result<(), LifecycleError> {
        self.operation_services
            .lock()
            .map_err(|_| LifecycleError::Unavailable)?
            .cleanup
            .abort_stream(attachment_id, stream_id)?;
        self.audit(Some(attachment_id), RuntimeAudit::StreamAborted(stream_id));
        Ok(())
    }
    fn unsubscribe(&mut self, attachment_id: [u8; 16], domain: i32) -> Result<(), LifecycleError> {
        self.operation_services
            .lock()
            .map_err(|_| LifecycleError::Unavailable)?
            .cleanup
            .unsubscribe(attachment_id, domain)?;
        self.audit(Some(attachment_id), RuntimeAudit::Unsubscribed(domain));
        Ok(())
    }
    fn unmap_port(
        &mut self,
        attachment_id: [u8; 16],
        mapping_id: u64,
    ) -> Result<(), LifecycleError> {
        self.operation_services
            .lock()
            .map_err(|_| LifecycleError::Unavailable)?
            .cleanup
            .unmap_port(attachment_id, mapping_id)?;
        self.audit(Some(attachment_id), RuntimeAudit::PortUnmapped(mapping_id));
        Ok(())
    }
    fn force_cleanup(&mut self, attachment_id: [u8; 16], resource: ForcedCleanup) {
        let result = self
            .operation_services
            .lock()
            .map_err(|_| LifecycleError::Unavailable)
            .and_then(|services| match &resource {
                ForcedCleanup::Request(request_id) => {
                    services.cleanup.cancel_job(attachment_id, *request_id)
                }
                ForcedCleanup::Stream(stream_id) => {
                    services.cleanup.abort_stream(attachment_id, *stream_id)
                }
                ForcedCleanup::Subscription(domain) => {
                    services.cleanup.unsubscribe(attachment_id, *domain)
                }
                ForcedCleanup::Mapping(mapping_id) => {
                    services.cleanup.unmap_port(attachment_id, *mapping_id)
                }
            });
        if result.is_ok() {
            if let ForcedCleanup::Request(request_id) = &resource {
                if let Ok(mut requests) = self.requests.lock() {
                    requests.cancel(attachment_id, *request_id);
                }
            }
            self.audit(Some(attachment_id), RuntimeAudit::Forced(resource));
        }
    }
}
impl<C: Clock> StateProvider for RuntimeProvider<C> {
    fn subscribe_snapshot(
        &mut self,
        domain: Domain,
        _after_revision: u64,
    ) -> Result<Snapshot, LifecycleError> {
        self.state
            .lock()
            .and_then(|state| state.snapshot(domain).map_err(RuntimeError::from))
            .map_err(|_| LifecycleError::SnapshotIncomplete)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StreamDispatch {
    pub effect: StreamEffect,
    pub outbound_queued: usize,
    pub finalized: Option<FinalizedObject>,
    /// Canonical, registry-validated port event. Non-port streams never populate this.
    pub port: Option<PortStreamDispatch>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PortStreamDispatch {
    pub stream_id: u64,
    pub event: PortStreamEvent,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PortStreamEvent {
    Opened {
        purpose: generated::PortConnectPurpose,
        direction: generated::StreamDirection,
        initial_credit_bytes: u64,
    },
    Accepted {
        initial_credit_bytes: u64,
    },
    Data {
        peer: StreamPeer,
        offset: u64,
        bytes: Vec<u8>,
    },
    Credit {
        peer: StreamPeer,
        additional_bytes: u64,
        available_bytes: u64,
    },
    HalfClosed {
        peer: StreamPeer,
        direction: generated::HalfCloseDirection,
    },
    Released {
        release: StreamRelease,
    },
    Aborted {
        error: Option<generated::Error>,
        release: Option<StreamRelease>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeError {
    InvalidArgument,
    PermissionDenied,
    ResourceExhausted,
    BaselineRequired,
    FailedPrecondition,
    Unavailable,
    NotFound,
    State(StateError),
}
impl From<StateError> for RuntimeError {
    fn from(error: StateError) -> Self {
        Self::State(error)
    }
}
impl RuntimeError {
    fn from_presentation(error: PresentationError) -> Self {
        match error {
            PresentationError::BaselineRequired
            | PresentationError::InvalidSequence
            | PresentationError::StaleFrame => Self::BaselineRequired,
            PresentationError::InvalidDimensions
            | PresentationError::InvalidEncoding
            | PresentationError::InvalidContent => Self::InvalidArgument,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ServiceHandles {
    pub pty_process_observer_installed: bool,
    pub timer_leases: usize,
    pub storage_root_open: bool,
}

pub trait RuntimeCleanupService: Send + Sync {
    fn abort_stream(&self, attachment_id: [u8; 16], stream_id: u64) -> Result<(), LifecycleError>;
    fn unsubscribe(&self, attachment_id: [u8; 16], domain: i32) -> Result<(), LifecycleError>;
    fn unmap_port(&self, attachment_id: [u8; 16], mapping_id: u64) -> Result<(), LifecycleError>;
    fn cancel_job(&self, attachment_id: [u8; 16], request_id: u64) -> Result<(), LifecycleError>;
}

struct UnavailableCleanupService;
impl RuntimeCleanupService for UnavailableCleanupService {
    fn abort_stream(&self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
        Err(LifecycleError::Unavailable)
    }
    fn unsubscribe(&self, _: [u8; 16], _: i32) -> Result<(), LifecycleError> {
        Err(LifecycleError::Unavailable)
    }
    fn unmap_port(&self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
        Err(LifecycleError::Unavailable)
    }
    fn cancel_job(&self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
        Err(LifecycleError::Unavailable)
    }
}

struct RegisteredOperationServices {
    operations: Arc<dyn OperationService>,
    cleanup: Arc<dyn RuntimeCleanupService>,
}
impl Default for RegisteredOperationServices {
    fn default() -> Self {
        Self {
            operations: Arc::new(UnavailableOperationService),
            cleanup: Arc::new(UnavailableCleanupService),
        }
    }
}

/// Impure server services: attachment dispatch, request/stream leases, timers and handles.
struct RuntimeServices<C: Clock> {
    attachments: AttachmentManager,
    attachment_runtime: BTreeMap<[u8; 16], AttachmentRuntime>,
    requests: Arc<Mutex<RequestEngine>>,
    clock: Arc<C>,
    state: RuntimeStateHandle,
    audit: Arc<Mutex<VecDeque<RecordedAudit>>>,
    operation_services: Arc<Mutex<RegisteredOperationServices>>,
    handlers: OperationHandlers,
    pending_requests: BTreeMap<([u8; 16], u64), PendingRequest>,
    scheduled_operations: BTreeMap<OperationKey, ScheduledRequest>,
    pending_event_waits: BTreeMap<OperationKey, PendingEventWait>,
    pending_client_effects: BTreeMap<OperationKey, PendingClientEffect>,
    client_effect_correlations: BTreeMap<([u8; 16], u64), OperationKey>,
    pending_server_client_effects: BTreeMap<OperationKey, PendingServerClientEffect>,
    completed_server_clipboard_text: VecDeque<ServerClipboardTextCompletion>,
    deferred_server_client_effects: BTreeMap<
        ([u8; 16], ServerClientEffectKind),
        (generated::client_effect::Effect, Capability),
    >,
    next_server_effect_request_id: u64,
    cleanup_deliveries: BTreeMap<([u8; 16], u64), Delivery>,
    cleanup_attempts: BTreeMap<([u8; 16], u64), u8>,
    aggregate_inbound_bytes: usize,
    aggregate_staged_bytes: u64,
    aggregate_staged_objects: usize,
    quarantined_staged: BTreeMap<String, u64>,
    pending_stream_terminals: BTreeMap<[u8; 16], VecDeque<PendingStreamTerminal>>,
    pending_graphics: BTreeMap<([u8; 16], u64), PendingGraphicsBlob>,
    ready_graphics: VecDeque<([u8; 16], u64)>,
    next_graphics_stream_id: u64,
    pending_clipboard_blobs: BTreeMap<([u8; 16], u64), ClipboardBlobMetadata>,
    finalized_clipboard_objects: BTreeMap<([u8; 16], String), FinalizedClipboardObject>,
    finalized_clipboard_pastes: VecDeque<FinalizedClipboardPaste>,
    pending_artifacts: BTreeMap<([u8; 16], u64), ArtifactMetadata>,
    finalized_artifacts: BTreeMap<String, FinalizedArtifactEntry>,
    update_manifest_verifier: UpdateManifestVerifier,
    stream_storage: Box<dyn StreamStorage>,
}

#[cfg(test)]
fn default_stream_storage() -> Box<dyn StreamStorage> {
    Box::new(MemoryStreamStorage::default())
}
#[cfg(not(test))]
fn default_stream_storage() -> Box<dyn StreamStorage> {
    Box::new(UnavailableStreamStorage)
}

/// Explicit canonical model. AppState is intentionally absent and cannot be swapped into handlers.
pub struct CanonicalRuntime<C: Clock> {
    state: RuntimeStateHandle,
    services: RuntimeServices<C>,
}

impl<C: Clock + 'static> CanonicalRuntime<C> {
    #[cfg(test)]
    pub fn new(server_instance_id: [u8; 16], process_epoch: [u8; 16], clock: C) -> Self {
        Self::new_for_session(
            server_instance_id,
            process_epoch,
            format!("test-{:02x}", server_instance_id[0]),
            clock,
        )
        .expect("valid test session")
    }

    pub(crate) fn now_ms(&self) -> u64 {
        self.services.clock.now_ms()
    }

    pub fn new_for_session(
        server_instance_id: [u8; 16],
        process_epoch: [u8; 16],
        logical_session_id: String,
        clock: C,
    ) -> Result<Self, RuntimeError> {
        let state =
            RuntimeStateHandle::new(RuntimeState::empty(server_instance_id, &logical_session_id));
        let audit = Arc::new(Mutex::new(VecDeque::new()));
        let clock = Arc::new(clock);
        let requests = Arc::new(Mutex::new(RequestEngine::new(
            server_instance_id,
            clock.clone(),
        )));
        let operation_services = Arc::new(Mutex::new(RegisteredOperationServices::default()));
        let provider = RuntimeProvider {
            state: state.clone(),
            requests: requests.clone(),
            clock: clock.clone(),
            audit: audit.clone(),
            operation_services: operation_services.clone(),
        };
        let update_manifest_verifier = production_update_manifest_verifier();
        let mut attachments = AttachmentManager::new_for_session(
            server_instance_id,
            process_epoch,
            logical_session_id,
            provider,
        )
        .map_err(RuntimeError::from_lifecycle)?;
        attachments
            .set_update_operations_enabled(update_manifest_verifier.has_configured_keys())
            .map_err(RuntimeError::from_lifecycle)?;
        Ok(Self {
            state: state.clone(),
            services: RuntimeServices {
                attachments,
                attachment_runtime: BTreeMap::new(),
                requests,
                clock,
                state,
                audit,
                operation_services,
                handlers: OperationHandlers,
                pending_requests: BTreeMap::new(),
                scheduled_operations: BTreeMap::new(),
                pending_event_waits: BTreeMap::new(),
                pending_client_effects: BTreeMap::new(),
                client_effect_correlations: BTreeMap::new(),
                pending_server_client_effects: BTreeMap::new(),
                completed_server_clipboard_text: VecDeque::new(),
                deferred_server_client_effects: BTreeMap::new(),
                next_server_effect_request_id: SERVER_EFFECT_REQUEST_ID_START,
                cleanup_deliveries: BTreeMap::new(),
                cleanup_attempts: BTreeMap::new(),
                aggregate_inbound_bytes: 0,
                aggregate_staged_bytes: 0,
                aggregate_staged_objects: 0,
                quarantined_staged: BTreeMap::new(),
                pending_stream_terminals: BTreeMap::new(),
                pending_graphics: BTreeMap::new(),
                ready_graphics: VecDeque::new(),
                next_graphics_stream_id: 1,
                pending_clipboard_blobs: BTreeMap::new(),
                finalized_clipboard_objects: BTreeMap::new(),
                finalized_clipboard_pastes: VecDeque::new(),
                pending_artifacts: BTreeMap::new(),
                finalized_artifacts: BTreeMap::new(),
                update_manifest_verifier,
                stream_storage: default_stream_storage(),
            },
        })
    }

    pub fn admit_attachment(
        &mut self,
        attachment_id: [u8; 16],
        principal: VerifiedPrincipal,
    ) -> Result<TransportPrincipal, RuntimeError> {
        self.services
            .attachments
            .admit(attachment_id, principal)
            .map_err(RuntimeError::from_lifecycle)
    }

    #[cfg(unix)]
    pub fn admit_unix_peer_attachment(
        &mut self,
        attachment_id: [u8; 16],
        fd: std::os::fd::RawFd,
    ) -> Result<TransportPrincipal, RuntimeError> {
        let verifier = crate::platform::axis_link_unix_peer_credentials(fd)
            .map_err(|_| RuntimeError::Unavailable)?;
        let principal = verifier
            .verify_peer()
            .map_err(RuntimeError::from_lifecycle)?;
        self.admit_attachment(attachment_id, principal)
    }

    #[cfg(windows)]
    pub fn admit_windows_peer_attachment(
        &mut self,
        attachment_id: [u8; 16],
        token: windows_sys::Win32::Foundation::HANDLE,
    ) -> Result<TransportPrincipal, RuntimeError> {
        let verifier = crate::platform::axis_link_windows_peer_sid_from_token(token)
            .map_err(|_| RuntimeError::Unavailable)?;
        let principal = verifier
            .verify_peer()
            .map_err(RuntimeError::from_lifecycle)?;
        self.admit_attachment(attachment_id, principal)
    }

    pub fn negotiate_attachment(
        &mut self,
        attachment_id: [u8; 16],
        hello: &generated::ClientHello,
        principal: &VerifiedPrincipal,
        limits: generated::LinkLimits,
    ) -> Result<(), RuntimeError> {
        self.services
            .attachments
            .client_hello(attachment_id, hello, principal, limits)
            .map(|_| ())
            .map_err(RuntimeError::from_lifecycle)
    }

    pub fn issue_reconnect_nonce(
        &self,
        attachment_id: [u8; 16],
        destination_server_lineage: Vec<u8>,
        target_context_id: String,
        rng: &mut impl RandomSource,
    ) -> Result<generated::ReconnectNonceIssue, RuntimeError> {
        if destination_server_lineage.is_empty()
            || destination_server_lineage.len() > 4096
            || target_context_id.is_empty()
            || target_context_id.len() > 4096
        {
            return Err(RuntimeError::InvalidArgument);
        }
        let attachment = self
            .services
            .attachments
            .attachment(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        let negotiated = attachment
            .negotiated()
            .ok_or(RuntimeError::FailedPrecondition)?;
        let binding = ReconnectBinding {
            issuer_attachment_id: attachment_id,
            principal: negotiated.principal.clone(),
            client_instance_id: negotiated.client_instance_id,
            role: negotiated.role,
            session_id: self.services.attachments.logical_session_id().to_owned(),
            destination_server_lineage: destination_server_lineage.clone(),
            target_context_id: target_context_id.clone(),
        };
        let nonce = self
            .services
            .attachments
            .issue_nonce(attachment_id, rng, self.services.clock.now_ms(), binding)
            .map_err(RuntimeError::from_lifecycle)?
            .expose_for_encrypted_control();
        Ok(generated::ReconnectNonceIssue {
            nonce: nonce.to_vec(),
            ttl_ms: RECONNECT_TTL.as_millis() as u32,
            client_instance_id: negotiated.client_instance_id.to_vec(),
            role: negotiated.role,
            session_id: self.services.attachments.logical_session_id().to_owned(),
            destination_server_lineage,
            target_context_id,
        })
    }

    pub fn prepare_reconnect_drain(
        &mut self,
        attachment_id: [u8; 16],
        destination_server_lineage: Vec<u8>,
        target_context_id: String,
        deadline_ms: u32,
        rng: &mut impl RandomSource,
    ) -> Result<generated::ReconnectNonceIssue, RuntimeError> {
        if self.attachment_role(attachment_id)? != generated::Role::FullApp {
            return Err(RuntimeError::PermissionDenied);
        }
        let issue = self.issue_reconnect_nonce(
            attachment_id,
            destination_server_lineage.clone(),
            target_context_id,
            rng,
        )?;
        self.services
            .attachments
            .begin_drain(attachment_id)
            .map_err(RuntimeError::from_lifecycle)?;
        self.services.reconcile_peer_catalog()?;
        self.services.quiesce_for_reconnect_drain(attachment_id)?;
        let now_ms = self.services.clock.now_ms();
        let attachment = self
            .services
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        attachment.enqueue_stream_body(
            generated::envelope::Body::ReconnectNonceIssue(issue.clone()),
            now_ms,
        )?;
        attachment.enqueue_stream_body(
            generated::envelope::Body::Drain(generated::Drain {
                reason: "server handoff".into(),
                deadline_ms,
                reconnect_required: true,
                destination_server_lineage,
            }),
            now_ms,
        )?;
        Ok(issue)
    }

    pub fn prepare_transferable_reconnect_drain(
        &mut self,
        attachment_id: [u8; 16],
        destination_server_lineage: Vec<u8>,
        target_context_id: String,
        deadline_ms: u32,
        rng: &mut impl RandomSource,
    ) -> Result<generated::TransferableReconnectNonce, RuntimeError> {
        let issue = self.prepare_reconnect_drain(
            attachment_id,
            destination_server_lineage,
            target_context_id,
            deadline_ms,
            rng,
        )?;
        let principal = self
            .services
            .attachments
            .verified_principal(&attachment_id)
            .ok_or(RuntimeError::PermissionDenied)?
            .proto();
        Ok(generated::TransferableReconnectNonce {
            issue: Some(issue),
            issuer_attachment_id: attachment_id.to_vec(),
            principal: Some(principal),
        })
    }

    pub fn install_transferable_reconnect_nonces(
        &mut self,
        transfers: &[generated::TransferableReconnectNonce],
        expected_lineage: &[u8],
        expected_context: &str,
    ) -> Result<(), RuntimeError> {
        if expected_lineage != self.state.lock()?.server_instance_id()
            || expected_context.is_empty()
        {
            return Err(RuntimeError::InvalidArgument);
        }
        let now_ms = self.services.clock.now_ms();
        for transfer in transfers {
            let issue = transfer
                .issue
                .as_ref()
                .ok_or(RuntimeError::InvalidArgument)?;
            let principal = transfer
                .principal
                .as_ref()
                .ok_or(RuntimeError::InvalidArgument)
                .and_then(|value| {
                    TransportPrincipal::from_proto(value).map_err(RuntimeError::from_lifecycle)
                })?;
            let client_instance_id = issue
                .client_instance_id
                .as_slice()
                .try_into()
                .map_err(|_| RuntimeError::InvalidArgument)?;
            let issuer_attachment_id = transfer
                .issuer_attachment_id
                .as_slice()
                .try_into()
                .map_err(|_| RuntimeError::InvalidArgument)?;
            if issuer_attachment_id == [0; 16]
                || issue.role != generated::Role::FullApp as i32
                || issue.session_id != self.services.attachments.logical_session_id()
                || issue.destination_server_lineage != expected_lineage
                || issue.target_context_id != expected_context
            {
                return Err(RuntimeError::InvalidArgument);
            }
            self.services
                .attachments
                .install_reconnect_binding(
                    &issue.nonce,
                    issue.ttl_ms,
                    now_ms,
                    ReconnectBinding {
                        issuer_attachment_id,
                        principal,
                        client_instance_id,
                        role: issue.role,
                        session_id: issue.session_id.clone(),
                        destination_server_lineage: issue.destination_server_lineage.clone(),
                        target_context_id: issue.target_context_id.clone(),
                    },
                )
                .map_err(RuntimeError::from_lifecycle)?;
        }
        tracing::info!(
            transfer_count = transfers.len(),
            "Axis Link handoff reconnect transfers installed"
        );
        Ok(())
    }

    pub fn server_instance_id(&self) -> Result<[u8; 16], RuntimeError> {
        Ok(self.state.lock()?.server_instance_id())
    }

    pub fn accept_reconnect_with_presentation(
        &mut self,
        attachment_id: [u8; 16],
        proof: &generated::ReconnectProof,
        requested: &[(Domain, u64)],
        baseline: generated::PresentationBaseline,
    ) -> Result<(), RuntimeError> {
        super::presentation::validate_baseline(&baseline)
            .map_err(RuntimeError::from_presentation)?;
        let principal = self
            .services
            .attachments
            .verified_principal(&attachment_id)
            .ok_or(RuntimeError::PermissionDenied)?;
        let binding = self
            .services
            .attachments
            .accept_registered_reconnect(
                attachment_id,
                proof,
                self.services.clock.now_ms(),
                requested,
            )
            .map_err(RuntimeError::from_lifecycle)?;
        let predecessors = self
            .services
            .attachments
            .identity_peers(&attachment_id)
            .into_iter()
            .chain(std::iter::once(binding.issuer_attachment_id))
            .filter(|predecessor| *predecessor != attachment_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        self.state
            .lock()?
            .transfer_attachment_ownership(&predecessors, attachment_id, principal);
        let live_predecessors = predecessors
            .into_iter()
            .filter(|predecessor| self.services.attachment_runtime.contains_key(predecessor))
            .collect::<Vec<_>>();
        for predecessor in live_predecessors {
            self.services.disconnect(predecessor);
        }
        if let Err(error) = self
            .services
            .install_attachment_runtime(attachment_id)
            .and_then(|()| self.publish_presentation_baseline(attachment_id, baseline))
        {
            self.services.disconnect(attachment_id);
            return Err(error);
        }
        Ok(())
    }

    pub fn activate_attachment(
        &mut self,
        attachment_id: [u8; 16],
        requested: &[(Domain, u64)],
    ) -> Result<(), RuntimeError> {
        self.services.activate_attachment(attachment_id, requested)
    }

    pub fn activate_attachment_with_presentation(
        &mut self,
        attachment_id: [u8; 16],
        requested: &[(Domain, u64)],
        baseline: generated::PresentationBaseline,
    ) -> Result<(), RuntimeError> {
        super::presentation::validate_baseline(&baseline)
            .map_err(RuntimeError::from_presentation)?;
        let negotiated = self
            .services
            .attachments
            .attachment(&attachment_id)
            .and_then(|attachment| attachment.negotiated())
            .ok_or(RuntimeError::FailedPrecondition)?;
        if negotiated.presentation_encoding != baseline.encoding {
            return Err(RuntimeError::InvalidArgument);
        }
        self.services
            .activate_attachment(attachment_id, requested)?;
        if let Err(error) = self.publish_presentation_baseline(attachment_id, baseline) {
            self.services.disconnect(attachment_id);
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn attachment_is_open(&self, attachment_id: [u8; 16]) -> bool {
        self.services
            .attachment_runtime
            .contains_key(&attachment_id)
            && self
                .services
                .attachments
                .attachment(&attachment_id)
                .is_some_and(|attachment| attachment.state != generated::AttachmentState::Closed)
    }

    pub fn attachment_envelope_identity(
        &self,
        attachment_id: [u8; 16],
    ) -> Result<([u8; 16], [u8; 16]), RuntimeError> {
        let attachment = self
            .services
            .attachments
            .attachment(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        Ok((attachment.server_instance_id, attachment.attachment_id))
    }

    pub fn server_hello(
        &self,
        attachment_id: [u8; 16],
        product: generated::ProductIdentity,
    ) -> Result<generated::ServerHello, RuntimeError> {
        let attachment = self
            .services
            .attachments
            .attachment(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        let negotiated = attachment
            .negotiated()
            .ok_or(RuntimeError::FailedPrecondition)?;
        let mut capabilities = negotiated.capabilities.iter().copied().collect::<Vec<_>>();
        capabilities.sort_unstable();
        Ok(generated::ServerHello {
            product: Some(product),
            process_epoch: attachment.process_epoch.to_vec(),
            session_id: self.services.attachments.logical_session_id().to_owned(),
            principal: Some(negotiated.principal.proto()),
            role: negotiated.role,
            granted_capabilities: capabilities,
            presentation_encoding: negotiated.presentation_encoding,
            limits: Some(negotiated.limits),
            state: attachment.state as i32,
        })
    }

    pub fn publish_presentation_baseline(
        &mut self,
        attachment_id: [u8; 16],
        baseline: generated::PresentationBaseline,
    ) -> Result<(), RuntimeError> {
        let now_ms = self.services.clock.now_ms();
        self.services
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::FailedPrecondition)?
            .enqueue_presentation_baseline(baseline, now_ms)
    }

    pub fn publish_presentation_frame(
        &mut self,
        attachment_id: [u8; 16],
        frame: generated::PresentationFrame,
    ) -> Result<(), RuntimeError> {
        let now_ms = self.services.clock.now_ms();
        self.services
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::FailedPrecondition)?
            .enqueue_presentation_frame(frame, now_ms)
    }

    /// Admits graphics streams before publishing their referencing presentation.
    /// Success means callers may commit their source cache; transfer remains credit-driven.
    pub fn publish_graphics(
        &mut self,
        attachment_id: [u8; 16],
        blobs: Vec<GraphicsBlob>,
        presentation: GraphicsPresentation,
    ) -> Result<Vec<u64>, RuntimeError> {
        self.services
            .publish_graphics(attachment_id, blobs, presentation)
    }

    pub fn handle_request(&mut self, attachment_id: [u8; 16], request: Request) -> RequestDispatch {
        self.services.handle_request(attachment_id, request)
    }

    pub fn cancel_request(&mut self, attachment_id: [u8; 16], request_id: u64) -> usize {
        self.services.cancel_request(attachment_id, request_id)
    }

    pub fn abort_attachment_streams(
        &mut self,
        attachment_id: [u8; 16],
    ) -> Result<Vec<StreamDispatch>, RuntimeError> {
        self.services
            .abort_attachment_streams_with_effects(attachment_id)
    }

    pub fn disconnect(&mut self, attachment_id: [u8; 16]) -> usize {
        self.services.disconnect(attachment_id)
    }

    pub fn snapshot(&self, domain: Domain) -> Result<Snapshot, RuntimeError> {
        self.state.lock()?.snapshot(domain).map_err(Into::into)
    }

    pub(crate) fn initial_ownership_generations(&self) -> Result<[u64; 4], RuntimeError> {
        let state = self.state.lock()?;
        Ok([
            state.revision(Domain::Session)?,
            state.revision(Domain::Workspaces)?,
            state.revision(Domain::Panes)?,
            state.revision(Domain::Panes)?,
        ])
    }

    pub(crate) fn install_initial_snapshots(
        &mut self,
        snapshots: Vec<Snapshot>,
    ) -> Result<(), RuntimeError> {
        const INITIAL_DOMAINS: [Domain; 6] = [
            Domain::Session,
            Domain::Workspaces,
            Domain::Tabs,
            Domain::Panes,
            Domain::Terminals,
            Domain::PortCatalog,
        ];
        if snapshots.len() != INITIAL_DOMAINS.len()
            || snapshots
                .iter()
                .zip(INITIAL_DOMAINS)
                .any(|(snapshot, domain)| {
                    snapshot.revision != 1 || Domain::try_from(snapshot.domain).ok() != Some(domain)
                })
        {
            return Err(RuntimeError::InvalidArgument);
        }
        let mut state = self.state.lock()?;
        let server_instance_id = state.server_instance_id();
        *state = RuntimeState::from_snapshots(server_instance_id, snapshots)?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn target_ownership_for_test(
        &self,
        workspace_id: &str,
        pane_id: &str,
    ) -> Result<Option<TargetOwnership>, RuntimeError> {
        Ok(self
            .state
            .lock()?
            .target_ownership(workspace_id, pane_id)
            .cloned())
    }

    pub(crate) fn release_attachment_ownership(
        &mut self,
        attachment_id: [u8; 16],
    ) -> Result<bool, RuntimeError> {
        Ok(self
            .state
            .lock()?
            .release_attachment_ownership(attachment_id)
            != 0)
    }

    pub(crate) fn claim_focused_target_if_available(
        &mut self,
        attachment_id: [u8; 16],
    ) -> Result<bool, RuntimeError> {
        let Some(attachment) = self.services.attachments.attachment(&attachment_id) else {
            return Ok(false);
        };
        let Some(negotiated) = attachment.negotiated() else {
            return Ok(false);
        };
        if attachment.state != generated::AttachmentState::Active
            || !matches!(
                generated::Role::try_from(negotiated.role),
                Ok(generated::Role::FullApp | generated::Role::Automation)
            )
        {
            return Ok(false);
        }
        let Some((_, pane_id, _)) = self.focused_input_target()? else {
            return Ok(false);
        };
        match self.claim_or_owned_target(attachment_id, &pane_id) {
            Ok(_) => Ok(true),
            Err(RuntimeError::PermissionDenied) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn client_effect_target(
        &self,
        attachment_id: [u8; 16],
    ) -> Result<Option<(String, String, u64)>, RuntimeError> {
        if self.attachment_role(attachment_id)? != Role::FullApp {
            return Ok(None);
        }
        let Some((workspace_id, pane_id, projected_generation)) = self.focused_input_target()?
        else {
            return Ok(None);
        };
        let state = self.state.lock()?;
        Ok(state
            .target_ownership(&workspace_id, &pane_id)
            .filter(|ownership| {
                ownership.foreground && ownership.active_attachment_id == attachment_id
            })
            .map(|_| (workspace_id, pane_id, projected_generation)))
    }

    pub(crate) fn workspace_owner_attachment(
        &self,
        workspace_id: &str,
    ) -> Result<Option<[u8; 16]>, RuntimeError> {
        let state = self.state.lock()?;
        let panes = state.snapshot(Domain::Panes)?;
        let Some(snapshot::Value::Panes(panes)) = panes.value else {
            return Err(RuntimeError::InvalidArgument);
        };
        let Some(pane_id) = panes
            .panes
            .into_iter()
            .find(|pane| pane.workspace_id == workspace_id && pane.focused)
            .map(|pane| pane.pane_id)
        else {
            return Ok(None);
        };
        Ok(state
            .target_ownership(workspace_id, &pane_id)
            .filter(|ownership| ownership.foreground)
            .map(|ownership| ownership.active_attachment_id))
    }

    pub(crate) fn focused_input_target(
        &self,
    ) -> Result<Option<(String, String, u64)>, RuntimeError> {
        let state = self.state.lock()?;
        let session = state.snapshot(Domain::Session)?;
        let panes = state.snapshot(Domain::Panes)?;
        let Some(snapshot::Value::Session(session)) = session.value else {
            return Err(RuntimeError::InvalidArgument);
        };
        let Some(workspace_id) = session.focused_workspace_id else {
            return Ok(None);
        };
        let Some(snapshot::Value::Panes(panes)) = panes.value else {
            return Err(RuntimeError::InvalidArgument);
        };
        Ok(panes
            .panes
            .into_iter()
            .find(|pane| pane.workspace_id == workspace_id && pane.focused)
            .map(|pane| (pane.workspace_id, pane.pane_id, pane.ownership_generation)))
    }

    pub fn subscribe_state(
        &mut self,
        attachment_id: [u8; 16],
        domain: Domain,
    ) -> Result<Snapshot, RuntimeError> {
        self.services.subscribe(attachment_id, domain)
    }

    pub fn resume_state(
        &mut self,
        attachment_id: [u8; 16],
        domain: Domain,
        after_revision: u64,
    ) -> Result<Resume, RuntimeError> {
        self.services.resume(attachment_id, domain, after_revision)
    }

    pub fn unsubscribe_state(&mut self, attachment_id: [u8; 16], domain: Domain) -> bool {
        self.services.unsubscribe(attachment_id, domain)
    }

    /// One generic stream API used by port, clipboard, update, terminal, and event consumers.
    pub fn stream_message(
        &mut self,
        attachment_id: [u8; 16],
        peer: StreamPeer,
        message: StreamMessage,
    ) -> Result<StreamDispatch, RuntimeError> {
        self.services.stream_message(attachment_id, peer, message)
    }

    pub(crate) fn install_update_manifest_verifier(
        &mut self,
        verifier: UpdateManifestVerifier,
    ) -> Result<(), RuntimeError> {
        if !self.services.pending_artifacts.is_empty()
            || !self.services.finalized_artifacts.is_empty()
        {
            return Err(RuntimeError::FailedPrecondition);
        }
        self.services
            .attachments
            .set_update_operations_enabled(verifier.has_configured_keys())
            .map_err(RuntimeError::from_lifecycle)?;
        self.services.update_manifest_verifier = verifier;
        Ok(())
    }

    pub fn install_stream_storage(
        &mut self,
        storage: Box<dyn StreamStorage>,
    ) -> Result<(), RuntimeError> {
        if self.services.aggregate_staged_objects != 0 {
            return Err(RuntimeError::FailedPrecondition);
        }
        self.services.stream_storage = storage;
        Ok(())
    }

    pub fn take_server_clipboard_text(&mut self) -> Option<ServerClipboardTextCompletion> {
        self.services.completed_server_clipboard_text.pop_front()
    }

    pub fn take_finalized_clipboard_paste(&mut self) -> Option<FinalizedClipboardPaste> {
        let paste = self.services.finalized_clipboard_pastes.pop_front()?;
        self.services
            .finalized_clipboard_objects
            .retain(|_, object| object.receiver_object_id != paste.receiver_object_id);
        Some(paste)
    }

    pub(crate) fn claim_finalized_artifact(
        &mut self,
        attachment_id: [u8; 16],
        channel: generated::UpdateChannel,
    ) -> Result<FinalizedArtifact, RuntimeError> {
        let matches = self
            .services
            .finalized_artifacts
            .iter()
            .filter(|(_, entry)| {
                !entry.claimed
                    && entry.metadata.attachment_id == attachment_id
                    && entry.metadata.channel == channel
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        if matches.len() != 1 {
            return Err(RuntimeError::FailedPrecondition);
        }
        let receiver_object_id = &matches[0];
        let export_path = self
            .services
            .stream_storage
            .export_path(receiver_object_id)
            .map_err(|_| RuntimeError::Unavailable)?;
        let entry = self
            .services
            .finalized_artifacts
            .get_mut(receiver_object_id)
            .ok_or(RuntimeError::NotFound)?;
        entry.claimed = true;
        Ok(FinalizedArtifact {
            receiver_object_id: entry.receiver_object_id.clone(),
            sender_object_id: entry.metadata.sender_object_id.clone(),
            identity: entry.identity.clone(),
            signed_manifest: entry.metadata.signed_manifest.clone(),
            declared_size: entry.metadata.declared_size,
            sha256: entry.metadata.sha256.clone(),
            export_path,
        })
    }

    pub(crate) fn release_finalized_artifact(
        &mut self,
        attachment_id: [u8; 16],
        receiver_object_id: &str,
    ) -> Result<(), RuntimeError> {
        let entry = self
            .services
            .finalized_artifacts
            .get(receiver_object_id)
            .filter(|entry| entry.metadata.attachment_id == attachment_id && entry.claimed)
            .ok_or(RuntimeError::NotFound)?;
        self.services
            .stream_storage
            .delete_finalized(&entry.receiver_object_id)
            .map_err(|_| RuntimeError::Unavailable)?;
        self.services.finalized_artifacts.remove(receiver_object_id);
        Ok(())
    }

    pub fn staged_object_export_path(
        &mut self,
        receiver_object_id: &str,
    ) -> Result<std::path::PathBuf, RuntimeError> {
        self.services
            .stream_storage
            .export_path(receiver_object_id)
            .map_err(|_| RuntimeError::InvalidArgument)
    }

    pub fn delete_staged_object(&mut self, receiver_object_id: &str) {
        let _ = self
            .services
            .stream_storage
            .delete_finalized(receiver_object_id);
    }

    pub fn revoke_stream_capability(
        &mut self,
        attachment_id: [u8; 16],
        capability: Capability,
    ) -> Result<usize, RuntimeError> {
        self.services
            .revoke_stream_capability(attachment_id, capability)
    }

    /// Completes a terminal/event/other undeclared-length stream after its
    /// application has observed both already-scheduled half-closes.
    pub fn complete_streaming(
        &mut self,
        attachment_id: [u8; 16],
        stream_id: u64,
    ) -> Result<StreamDispatch, RuntimeError> {
        self.services.complete_streaming(attachment_id, stream_id)
    }

    pub fn reserve_stream_bytes(
        &mut self,
        attachment_id: [u8; 16],
        bytes: usize,
    ) -> Result<(), RuntimeError> {
        self.services.reserve_stream_bytes(attachment_id, bytes)
    }

    pub fn release_stream_bytes(
        &mut self,
        attachment_id: [u8; 16],
        bytes: usize,
    ) -> Result<(), RuntimeError> {
        self.services.release_stream_bytes(attachment_id, bytes)
    }

    pub fn aggregate_usage(&self) -> (usize, u64, usize) {
        self.services.aggregate_usage()
    }

    pub fn publish_state(
        &mut self,
        domain: Domain,
        value: generated::snapshot::Value,
        change: delta::Change,
        fresh_server_instance_id: [u8; 16],
    ) -> Result<PublishOutcome, RuntimeError> {
        self.services
            .publish_state(domain, value, change, fresh_server_instance_id)
    }

    pub fn register_operation_service(&mut self, service: Arc<dyn OperationService>) {
        self.services.register_operation_service(service);
    }

    /// The sole mutation path for server-owned effect-target authority.
    pub fn set_target_ownership(&mut self, ownership: TargetOwnership) -> Result<(), RuntimeError> {
        self.state.lock()?.set_target_ownership(ownership)?;
        self.services.retain_valid_client_effects();
        self.services.retain_valid_server_client_effects();
        Ok(())
    }

    pub fn validate_client_envelope(
        &mut self,
        attachment_id: [u8; 16],
        envelope: &generated::Envelope,
    ) -> Result<(), RuntimeError> {
        let attachment = self
            .services
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        if envelope.protocol_major != 1
            || envelope.protocol_minor != attachment.codec.protocol_minor
            || envelope.server_instance_id.as_slice() != attachment.server_instance_id
            || envelope.attachment_id.as_slice() != attachment.attachment_id
            || envelope.message_id != attachment.sequences.last_inbound.saturating_add(1)
            || envelope
                .body
                .as_ref()
                .is_none_or(|body| super::core::body_priority(body) as i32 != envelope.priority)
        {
            return Err(RuntimeError::InvalidArgument);
        }
        attachment.sequences.last_inbound = envelope.message_id;
        Ok(())
    }

    pub fn attachment_role(&self, attachment_id: [u8; 16]) -> Result<Role, RuntimeError> {
        let role = self
            .services
            .attachments
            .attachment(&attachment_id)
            .and_then(|attachment| attachment.negotiated())
            .ok_or(RuntimeError::FailedPrecondition)?
            .role;
        Role::try_from(role).map_err(|_| RuntimeError::InvalidArgument)
    }

    pub fn attachment_has_capability(
        &self,
        attachment_id: [u8; 16],
        capability: Capability,
    ) -> Result<bool, RuntimeError> {
        Ok(self
            .services
            .attachments
            .attachment(&attachment_id)
            .and_then(|attachment| attachment.negotiated())
            .ok_or(RuntimeError::FailedPrecondition)?
            .capabilities
            .contains(&(capability as i32)))
    }

    pub fn attachment_presentation_encoding(
        &self,
        attachment_id: [u8; 16],
    ) -> Result<generated::PresentationEncoding, RuntimeError> {
        let encoding = self
            .services
            .attachments
            .attachment(&attachment_id)
            .and_then(|attachment| attachment.negotiated())
            .ok_or(RuntimeError::FailedPrecondition)?
            .presentation_encoding;
        generated::PresentationEncoding::try_from(encoding)
            .map_err(|_| RuntimeError::InvalidArgument)
    }

    pub fn publish_outbound_body(
        &mut self,
        attachment_id: [u8; 16],
        body: generated::envelope::Body,
    ) -> Result<(), RuntimeError> {
        use generated::envelope::Body;
        if matches!(&body, Body::ClientControlPlaneRequest(_)) {
            self.require_active_capability(attachment_id, Capability::ClientControlPlane)?;
            if self.attachment_role(attachment_id)? != Role::FullApp {
                return Err(RuntimeError::PermissionDenied);
            }
        }
        if !matches!(
            &body,
            Body::PresentationControl(_)
                | Body::ClientEffect(_)
                | Body::ClientControlPlaneRequest(_)
                | Body::Drain(_)
                | Body::Close(_)
                | Body::ProtocolError(_)
                | Body::Ping(_)
                | Body::Pong(_)
        ) {
            return Err(RuntimeError::InvalidArgument);
        }
        let now_ms = self.services.clock.now_ms();
        let attachment = self
            .services
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        match super::core::body_priority(&body) {
            generated::Priority::ResponseState => attachment.enqueue_response_body(body, now_ms),
            generated::Priority::Control => attachment.enqueue_stream_body(body, now_ms),
            _ => Err(RuntimeError::InvalidArgument),
        }
    }

    pub fn dispatch_input_batch(
        &mut self,
        attachment_id: [u8; 16],
        batch: generated::InputBatch,
    ) -> Result<super::terminal::TerminalDispatch, RuntimeError> {
        if batch.pane_id == super::terminal::app_input_target(&attachment_id) {
            if batch.ownership_generation != 1
                || !super::terminal::valid_input_events(&batch.events)
            {
                return Err(RuntimeError::InvalidArgument);
            }
            self.require_active_capability(attachment_id, Capability::TerminalInput)?;
            if self.attachment_role(attachment_id)? != Role::FullApp {
                return Err(RuntimeError::PermissionDenied);
            }
            return Ok(super::terminal::TerminalDispatch::Input {
                pane_id: batch.pane_id,
                ownership_generation: 1,
                events: batch.events,
            });
        }
        if !super::terminal::valid_pane_id(&batch.pane_id)
            || batch.ownership_generation == 0
            || !super::terminal::valid_input_events(&batch.events)
        {
            return Err(RuntimeError::InvalidArgument);
        }
        self.require_active_capability(attachment_id, Capability::TerminalInput)?;
        let (ownership, projected_generation) = {
            let state = self.state.lock()?;
            let ownership = state
                .target_ownership_for_pane(&batch.pane_id)
                .cloned()
                .ok_or(RuntimeError::NotFound)?;
            let projected_generation = state
                .pane_state(&batch.pane_id)
                .map(|pane| pane.ownership_generation);
            (ownership, projected_generation)
        };
        if ownership.active_attachment_id != attachment_id
            || (ownership.generation != batch.ownership_generation
                && projected_generation != Some(batch.ownership_generation))
        {
            self.services.audit_for(
                Some(attachment_id),
                RuntimeAudit::TerminalInputRejected {
                    pane_id: batch.pane_id,
                    ownership_generation: batch.ownership_generation,
                },
            );
            return Err(RuntimeError::PermissionDenied);
        }
        Ok(super::terminal::TerminalDispatch::Input {
            pane_id: batch.pane_id,
            ownership_generation: ownership.generation,
            events: batch.events,
        })
    }

    pub fn dispatch_presentation_control(
        &mut self,
        attachment_id: [u8; 16],
        control: generated::PresentationControl,
    ) -> Result<super::terminal::TerminalDispatch, RuntimeError> {
        use generated::presentation_control::Control;
        match control.control.ok_or(RuntimeError::InvalidArgument)? {
            Control::TerminalObserve(value) => {
                self.require_active_capability(attachment_id, Capability::TerminalRead)?;
                let Some(dimensions) = value.dimensions else {
                    return Err(RuntimeError::InvalidArgument);
                };
                if !super::terminal::valid_dimensions(&dimensions) {
                    return Err(RuntimeError::InvalidArgument);
                }
                if !super::terminal::valid_pane_id(&value.pane_id)
                    || self
                        .state
                        .lock()?
                        .target_ownership_for_pane(&value.pane_id)
                        .is_none()
                {
                    return Err(RuntimeError::NotFound);
                }
                Ok(super::terminal::TerminalDispatch::Observe {
                    pane_id: value.pane_id,
                    dimensions,
                })
            }
            Control::TerminalAttach(value) => {
                self.require_active_capability(attachment_id, Capability::TerminalInput)?;
                let ownership = self.claim_or_owned_target(attachment_id, &value.pane_id)?;
                Ok(super::terminal::TerminalDispatch::Attach {
                    pane_id: value.pane_id,
                    ownership_generation: ownership.generation,
                })
            }
            Control::ScrollAttach(value) => {
                self.require_active_capability(attachment_id, Capability::TerminalInput)?;
                let ownership = self.owned_target(attachment_id, &value.pane_id, None)?;
                Ok(super::terminal::TerminalDispatch::ScrollAttach {
                    pane_id: value.pane_id,
                    attached: value.attached,
                    ownership_generation: ownership.generation,
                })
            }
            Control::TerminalTakeover(value) => {
                self.require_active_capability(attachment_id, Capability::TerminalInput)?;
                let current = self.owned_target(
                    attachment_id,
                    &value.pane_id,
                    Some(value.expected_ownership_generation),
                )?;
                let generation = current
                    .generation
                    .checked_add(1)
                    .ok_or(RuntimeError::ResourceExhausted)?;
                self.state.lock()?.set_target_ownership(TargetOwnership {
                    workspace_id: current.workspace_id,
                    pane_id: current.pane_id.clone(),
                    generation,
                    principal: current.principal,
                    active_attachment_id: attachment_id,
                    foreground: true,
                })?;
                self.services.audit_for(
                    Some(attachment_id),
                    RuntimeAudit::TerminalTakeover {
                        pane_id: current.pane_id.clone(),
                        ownership_generation: generation,
                    },
                );
                Ok(super::terminal::TerminalDispatch::Takeover {
                    pane_id: current.pane_id,
                    ownership_generation: generation,
                })
            }
            Control::MouseCapture(_)
            | Control::KeybindingConfig(_)
            | Control::InputSource(_)
            | Control::SoundConfig(_) => Err(RuntimeError::InvalidArgument),
        }
    }

    pub(crate) fn require_active_capability(
        &self,
        attachment_id: [u8; 16],
        capability: Capability,
    ) -> Result<(), RuntimeError> {
        let attachment = self
            .services
            .attachments
            .attachment(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        let negotiated = attachment
            .negotiated()
            .ok_or(RuntimeError::FailedPrecondition)?;
        if attachment.state != generated::AttachmentState::Active {
            return Err(RuntimeError::FailedPrecondition);
        }
        if !negotiated.capabilities.contains(&(capability as i32)) {
            return Err(RuntimeError::PermissionDenied);
        }
        Ok(())
    }

    fn claim_or_owned_target(
        &mut self,
        attachment_id: [u8; 16],
        pane_id: &str,
    ) -> Result<TargetOwnership, RuntimeError> {
        if !super::terminal::valid_pane_id(pane_id) {
            return Err(RuntimeError::InvalidArgument);
        }
        let existing = {
            self.state
                .lock()?
                .target_ownership_for_pane(pane_id)
                .cloned()
        };
        if let Some(ownership) = existing {
            if ownership.active_attachment_id == attachment_id {
                return Ok(ownership);
            }
            if ownership.active_attachment_id != [0; 16] {
                return Err(RuntimeError::PermissionDenied);
            }
            let generation = ownership
                .generation
                .checked_add(1)
                .ok_or(RuntimeError::ResourceExhausted)?;
            let principal = self
                .services
                .attachments
                .verified_principal(&attachment_id)
                .ok_or(RuntimeError::PermissionDenied)?;
            let claimed = TargetOwnership {
                workspace_id: ownership.workspace_id,
                pane_id: ownership.pane_id,
                generation,
                principal,
                active_attachment_id: attachment_id,
                foreground: true,
            };
            self.state.lock()?.set_target_ownership(claimed.clone())?;
            return Ok(claimed);
        }
        let pane = self
            .state
            .lock()?
            .pane_state(pane_id)
            .cloned()
            .ok_or(RuntimeError::NotFound)?;
        let principal = self
            .services
            .attachments
            .verified_principal(&attachment_id)
            .ok_or(RuntimeError::PermissionDenied)?;
        let ownership = TargetOwnership {
            workspace_id: pane.workspace_id,
            pane_id: pane.pane_id,
            generation: pane.ownership_generation,
            principal,
            active_attachment_id: attachment_id,
            foreground: true,
        };
        self.state.lock()?.set_target_ownership(ownership.clone())?;
        Ok(ownership)
    }

    fn owned_target(
        &self,
        attachment_id: [u8; 16],
        pane_id: &str,
        expected_generation: Option<u64>,
    ) -> Result<TargetOwnership, RuntimeError> {
        if !super::terminal::valid_pane_id(pane_id)
            || expected_generation.is_some_and(|generation| generation == 0)
        {
            return Err(RuntimeError::InvalidArgument);
        }
        let ownership = self
            .state
            .lock()?
            .target_ownership_for_pane(pane_id)
            .cloned()
            .ok_or(RuntimeError::NotFound)?;
        if expected_generation.is_none() && ownership.active_attachment_id != attachment_id {
            return Err(RuntimeError::PermissionDenied);
        }
        if expected_generation.is_some_and(|generation| generation != ownership.generation) {
            return Err(RuntimeError::PermissionDenied);
        }
        Ok(ownership)
    }

    pub fn register_cleanup_service(&mut self, service: Arc<dyn RuntimeCleanupService>) {
        self.services.register_cleanup_service(service);
    }

    pub fn prepare_request(
        &mut self,
        attachment_id: [u8; 16],
        request: Request,
    ) -> PrepareRequestOutcome {
        self.services.prepare_request(attachment_id, request)
    }

    pub fn commit_request(&mut self, prepared: Box<PreparedRequest>) -> usize {
        self.services.commit_request(prepared)
    }

    pub fn complete_operation(&mut self, key: OperationKey, result: ServiceResult) -> usize {
        self.services.complete_operation(key, result)
    }

    pub(crate) fn register_port_mapping(&mut self, key: OperationKey) -> Result<(), RuntimeError> {
        self.services
            .attachments
            .register_port(key.attachment_id, key.request_id)
            .map_err(RuntimeError::from_lifecycle)
    }

    pub fn begin_client_effect(
        &mut self,
        key: OperationKey,
        effect: generated::ClientEffect,
        success: ServiceCompletion,
    ) -> Result<(), generated::ErrorCode> {
        self.services.begin_client_effect(key, effect, success)
    }

    pub(crate) fn begin_event_wait(
        &mut self,
        key: OperationKey,
        domain: Domain,
    ) -> Result<(Snapshot, EventWaitReceiver), generated::ErrorCode> {
        self.services.begin_event_wait(key, domain)
    }

    pub(crate) fn owner_effect_target(
        &self,
        key: OperationKey,
        workspace_id: &str,
        pane_id: &str,
        ownership_generation: u64,
        explicit_target: Option<[u8; 16]>,
    ) -> Result<Option<([u8; 16], u64)>, generated::ErrorCode> {
        self.services.owner_effect_target(
            key,
            workspace_id,
            pane_id,
            ownership_generation,
            explicit_target,
        )
    }

    pub(crate) fn pending_client_effect_target(&self, key: OperationKey) -> Option<[u8; 16]> {
        self.services.pending_client_effect_target(key)
    }

    pub fn begin_server_client_effect(
        &mut self,
        attachment_id: [u8; 16],
        effect: generated::client_effect::Effect,
        required_capability: Capability,
    ) -> Result<u64, generated::ErrorCode> {
        self.services
            .begin_server_client_effect(attachment_id, effect, required_capability)
    }

    pub fn complete_client_effect(
        &mut self,
        attachment_id: [u8; 16],
        result: generated::ClientEffectResult,
    ) -> usize {
        self.services.complete_client_effect(attachment_id, result)
    }

    pub fn operation_pending(&self, key: OperationKey) -> bool {
        self.services.operation_pending(key)
    }

    /// Revalidates a queued owner effect immediately before execution.
    pub fn validate_scheduled_operation(
        &self,
        key: OperationKey,
    ) -> Result<(), generated::ErrorCode> {
        self.services.validate_scheduled_operation(key)
    }

    pub fn poll_timers(&mut self) -> usize {
        self.services.poll_timers()
    }

    #[cfg(test)]
    pub(crate) fn force_pending_attachment_cleanup_for_test(&mut self) {
        self.services.attachments.tick(u64::MAX);
    }

    /// Sole writer dequeue hook; accounting remains in OutboundScheduler until this call.
    pub fn writer_dequeue(&mut self, attachment_id: [u8; 16]) -> Option<Vec<u8>> {
        self.services.writer_dequeue(attachment_id)
    }

    #[cfg(test)]
    pub fn poll_responses(&mut self, attachment_id: [u8; 16]) -> Vec<Delivery> {
        self.services
            .attachment_runtime
            .get_mut(&attachment_id)
            .map(AttachmentRuntime::drain_terminal)
            .unwrap_or_default()
    }

    pub fn runtime_audit(&self) -> Vec<RuntimeAudit> {
        self.services.runtime_audit()
    }
}

impl CanonicalRuntime<SystemClock> {
    pub fn with_system_clock(
        server_instance_id: [u8; 16],
        process_epoch: [u8; 16],
        logical_session_id: String,
    ) -> Result<Self, RuntimeError> {
        Self::new_for_session(
            server_instance_id,
            process_epoch,
            logical_session_id,
            SystemClock::default(),
        )
    }
}

fn port_stream_dispatch(
    message: &StreamMessage,
    peer: StreamPeer,
    effect: &StreamEffect,
    existing_direction: Option<generated::StreamDirection>,
    record: Option<&super::stream::StreamRecord>,
) -> Option<PortStreamDispatch> {
    let stream_id = message.stream_id();
    let opened_port = matches!(
        effect,
        StreamEffect::Opened {
            purpose: StreamPurpose::PortConnect,
            ..
        }
    );
    if existing_direction.is_none() && !opened_port {
        return None;
    }
    let event = match message {
        StreamMessage::Open(open) if opened_port => {
            let generated::stream_open::Purpose::PortConnect(purpose) = open.purpose.as_ref()?
            else {
                return None;
            };
            PortStreamEvent::Opened {
                purpose: purpose.clone(),
                direction: generated::StreamDirection::try_from(open.direction).ok()?,
                initial_credit_bytes: open.initial_credit_bytes,
            }
        }
        StreamMessage::Accept(value) => PortStreamEvent::Accepted {
            initial_credit_bytes: value.initial_credit_bytes,
        },
        StreamMessage::Data(value) => PortStreamEvent::Data {
            peer,
            offset: value.offset,
            bytes: value.data.clone(),
        },
        StreamMessage::Credit(value) => {
            let sender = match peer {
                StreamPeer::Local => StreamPeer::Remote,
                StreamPeer::Remote => StreamPeer::Local,
            };
            let (granted, sent, _) = record?.counters(sender);
            PortStreamEvent::Credit {
                peer,
                additional_bytes: value.additional_bytes,
                available_bytes: granted.saturating_sub(sent),
            }
        }
        StreamMessage::HalfClose(value) => PortStreamEvent::HalfClosed {
            peer,
            direction: generated::HalfCloseDirection::try_from(value.direction).ok()?,
        },
        StreamMessage::Abort(value) => PortStreamEvent::Aborted {
            error: value.error.clone(),
            release: match effect {
                StreamEffect::Released(release) => Some(release.clone()),
                _ => None,
            },
        },
        StreamMessage::Finish(_) | StreamMessage::Complete(_) => {
            let StreamEffect::Released(release) = effect else {
                return None;
            };
            PortStreamEvent::Released {
                release: release.clone(),
            }
        }
        StreamMessage::Open(_) => return None,
    };
    Some(PortStreamDispatch { stream_id, event })
}

impl<C: Clock> RuntimeServices<C> {
    fn available_capabilities(&self) -> Vec<i32> {
        super::attachment::available_capabilities(
            super::attachment::current_link_platform(),
            self.attachments.update_operations_enabled(),
        )
    }

    pub fn activate_attachment(
        &mut self,
        attachment_id: [u8; 16],
        requested: &[(Domain, u64)],
    ) -> Result<(), RuntimeError> {
        self.attachments
            .activate_attachment(attachment_id, requested)
            .map_err(RuntimeError::from_lifecycle)?;
        self.install_attachment_runtime(attachment_id)
    }

    pub fn install_attachment_runtime(
        &mut self,
        attachment_id: [u8; 16],
    ) -> Result<(), RuntimeError> {
        if self.attachment_runtime.len() >= MAX_CLIENTS
            || self.attachment_runtime.contains_key(&attachment_id)
        {
            return Err(RuntimeError::ResourceExhausted);
        }
        let attachment = self
            .attachments
            .attachment(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        let negotiated = attachment
            .negotiated()
            .ok_or(RuntimeError::FailedPrecondition)?;
        Role::try_from(negotiated.role).map_err(|_| RuntimeError::InvalidArgument)?;
        negotiated.capabilities.iter().try_for_each(|value| {
            Capability::try_from(*value)
                .map(|_| ())
                .map_err(|_| RuntimeError::InvalidArgument)
        })?;
        negotiated.domains.iter().try_for_each(|value| {
            Domain::try_from(*value)
                .map(|_| ())
                .map_err(|_| RuntimeError::InvalidArgument)
        })?;
        PresentationEncoding::try_from(negotiated.presentation_encoding)
            .map_err(|_| RuntimeError::InvalidArgument)?;
        let subscription_cursors = attachment
            .snapshots
            .iter()
            .map(|snapshot| {
                Domain::try_from(snapshot.domain)
                    .map(|domain| (domain, snapshot.revision))
                    .map_err(|_| RuntimeError::InvalidArgument)
            })
            .collect::<Result<_, _>>()?;
        let snapshots = attachment.snapshots.clone();
        let now_ms = self.clock.now_ms();
        self.attachment_runtime.insert(
            attachment_id,
            AttachmentRuntime {
                server_instance_id: attachment.server_instance_id,
                attachment_id,
                codec: CodecState {
                    protocol_major: negotiated.protocol_major,
                    protocol_minor: negotiated.protocol_minor,
                    buffered_inbound_bytes: 0,
                },
                scheduler: OutboundScheduler::default(),
                sequences: SequenceState {
                    last_inbound: 1,
                    next_outbound: 2,
                },
                subscription_cursors,
                pending_resync: BTreeSet::new(),
                baseline: None,
                presentation: PresentationPublisher::default(),
                inbound_bytes: 0,
                staged_bytes: 0,
                staged_objects: BTreeMap::new(),
                #[cfg(test)]
                dequeued_state: VecDeque::new(),
                #[cfg(test)]
                dequeued_deliveries: VecDeque::new(),
                stream_bytes_in_flight: 0,
            },
        );
        if let Some(runtime) = self.attachment_runtime.get_mut(&attachment_id) {
            for snapshot in snapshots {
                runtime.enqueue_state(StateDelivery::Snapshot(snapshot), now_ms);
            }
        }
        self.reconcile_peer_catalog()?;
        Ok(())
    }

    fn reconcile_peer_catalog(&mut self) -> Result<(), RuntimeError> {
        let mut peers = Vec::with_capacity(self.attachment_runtime.len());
        for (attachment_id, runtime) in &self.attachment_runtime {
            let Some(attachment) = self.attachments.attachment(attachment_id) else {
                continue;
            };
            if !matches!(
                attachment.state,
                generated::AttachmentState::Active | generated::AttachmentState::Draining
            ) {
                continue;
            }
            let Some(negotiated) = attachment.negotiated() else {
                continue;
            };
            let mut capabilities = negotiated.capabilities.iter().copied().collect::<Vec<_>>();
            capabilities.sort_unstable();
            let (reliable_queue_messages, reliable_queue_bytes) =
                runtime.scheduler.reliable_usage();
            peers.push(generated::PeerState {
                attachment_id: attachment_id.to_vec(),
                client_instance_id: negotiated.client_instance_id.to_vec(),
                role: negotiated.role,
                state: attachment.state as i32,
                capabilities,
                product: Some(negotiated.product.clone()),
                stream_count: self
                    .attachments
                    .streams(*attachment_id)
                    .map_err(RuntimeError::from_lifecycle)?
                    .active_count()
                    .try_into()
                    .map_err(|_| RuntimeError::ResourceExhausted)?,
                stream_bytes: runtime.stream_bytes_in_flight as u64,
                reliable_queue_messages: reliable_queue_messages
                    .try_into()
                    .map_err(|_| RuntimeError::ResourceExhausted)?,
                reliable_queue_bytes: reliable_queue_bytes
                    .try_into()
                    .map_err(|_| RuntimeError::ResourceExhausted)?,
                last_error: None,
            });
        }
        let next = generated::PeerCatalogState { peers };
        let (current, server_instance_id) = {
            let state = self.state.lock()?;
            let snapshot = state.snapshot(Domain::PeerCatalog)?;
            let current = match snapshot.value {
                Some(snapshot::Value::PeerCatalog(value)) => value,
                _ => return Err(RuntimeError::InvalidArgument),
            };
            (current, state.server_instance_id())
        };
        if current == next {
            return Ok(());
        }
        let next_ids = next
            .peers
            .iter()
            .map(|peer| peer.attachment_id.as_slice())
            .collect::<BTreeSet<_>>();
        let removed_attachment_ids = current
            .peers
            .iter()
            .filter(|peer| !next_ids.contains(peer.attachment_id.as_slice()))
            .map(|peer| peer.attachment_id.clone())
            .collect();
        self.publish_state(
            Domain::PeerCatalog,
            snapshot::Value::PeerCatalog(next.clone()),
            delta::Change::PeerCatalog(generated::PeerDelta {
                upserted: next.peers,
                removed_attachment_ids,
            }),
            server_instance_id,
        )?;
        Ok(())
    }

    fn begin_request(&mut self, attachment_id: [u8; 16], request: &Request) -> BeginOutcome {
        let operation = match OperationCode::try_from(request.operation) {
            Ok(operation) if metadata(operation).is_some() => operation,
            _ => {
                return self.reject_request(
                    attachment_id,
                    request.request_id,
                    generated::ErrorCode::UnsupportedOperation,
                );
            }
        };
        let meta = metadata(operation).expect("closed registry");
        let key_invalid = request.idempotency_key.as_ref().is_some_and(|key| {
            !meta.idempotent || key.is_empty() || key.len() > MAX_IDEMPOTENCY_KEY_BYTES
        });
        if request.request_id == 0
            || request.deadline_ms == 0
            || request.deadline_ms > MAX_REQUEST_DEADLINE_MS
            || request.deadline_ms > meta.max_deadline_ms
            || key_invalid
            || request
                .arguments
                .as_ref()
                .is_none_or(|arguments| !validate_arguments(meta, arguments))
        {
            return self.reject_request(
                attachment_id,
                request.request_id,
                generated::ErrorCode::InvalidArgument,
            );
        }
        let principal = match self
            .attachments
            .authorize_operation(attachment_id, operation)
        {
            Ok(principal) => principal,
            Err(error) => {
                self.audit_sensitive_denial(
                    attachment_id,
                    request,
                    meta,
                    lifecycle_error_code(error),
                );
                return self.reject_request(
                    attachment_id,
                    request.request_id,
                    lifecycle_error_code(error),
                );
            }
        };
        if self
            .requests
            .lock()
            .is_ok_and(|requests| requests.is_known(attachment_id, request.request_id))
        {
            return self
                .requests
                .lock()
                .map(|mut requests| requests.begin(attachment_id, principal, request))
                .unwrap_or(BeginOutcome::DuplicateIgnored);
        }
        if self
            .attachments
            .register_request(attachment_id, request.request_id)
            .is_err()
        {
            return self.reject_request(
                attachment_id,
                request.request_id,
                generated::ErrorCode::ResourceExhausted,
            );
        }
        let outcome = match self.requests.lock() {
            Ok(mut requests) => requests.begin(attachment_id, principal, request),
            Err(_) => BeginOutcome::Terminal(error_response(
                request.request_id,
                generated::ErrorCode::Unavailable,
            )),
        };
        match &outcome {
            BeginOutcome::Execute { .. } | BeginOutcome::Waiting => {}
            BeginOutcome::Terminal(response) => {
                if let Ok(mut requests) = self.requests.lock() {
                    if !requests.is_known(attachment_id, request.request_id) {
                        requests.record_terminal(attachment_id, response.as_ref().clone());
                    }
                }
                self.attachments
                    .complete_request(attachment_id, request.request_id);
            }
            BeginOutcome::DuplicateIgnored => {
                self.attachments
                    .complete_request(attachment_id, request.request_id);
            }
        }
        outcome
    }

    fn reject_request(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
        code: generated::ErrorCode,
    ) -> BeginOutcome {
        self.requests
            .lock()
            .map(|mut requests| requests.reject(attachment_id, request_id, code))
            .unwrap_or_else(|_| BeginOutcome::Terminal(error_response(request_id, code)))
    }

    #[cfg(test)]
    fn mark_request_committed(&mut self, attachment_id: [u8; 16], request_id: u64) -> bool {
        self.requests
            .lock()
            .is_ok_and(|mut requests| requests.mark_committed(attachment_id, request_id))
    }

    fn finish_request(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
        result: generated::OperationResult,
    ) -> Vec<Delivery> {
        let deliveries = self
            .requests
            .lock()
            .map(|mut requests| requests.finish(attachment_id, request_id, result))
            .unwrap_or_default();
        self.release_deliveries(&deliveries);
        deliveries
    }

    fn fail_request(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
        code: generated::ErrorCode,
    ) -> Vec<Delivery> {
        let deliveries = self
            .requests
            .lock()
            .map(|mut requests| requests.fail(attachment_id, request_id, code))
            .unwrap_or_default();
        self.release_deliveries(&deliveries);
        deliveries
    }

    pub fn cancel_request(&mut self, attachment_id: [u8; 16], request_id: u64) -> usize {
        if self
            .cleanup_attempts
            .contains_key(&(attachment_id, request_id))
        {
            return 0;
        }
        let outcome = self
            .requests
            .lock()
            .map(|mut requests| requests.try_cancel_before_commit(attachment_id, request_id))
            .unwrap_or_default();
        self.apply_cancellation(outcome)
    }

    fn apply_cancellation(&mut self, outcome: CancelOutcome) -> usize {
        if outcome.deliveries.is_empty() {
            return 0;
        }
        if let Some(execution_id) = outcome.execution_id {
            if let Some(execution) = self.pending_requests.get(&execution_id) {
                execution.cancellation.cancel();
            }
            let cancelled = self
                .operation_services
                .lock()
                .map_err(|_| LifecycleError::Unavailable)
                .and_then(|services| services.cleanup.cancel_job(execution_id.0, execution_id.1));
            if cancelled.is_err() {
                self.audit_for(
                    Some(execution_id.0),
                    RuntimeAudit::CleanupFailed {
                        request_id: outcome.request_id,
                    },
                );
                self.cleanup_attempts.insert(execution_id, 1);
                if let Some(delivery) = outcome.deliveries.into_iter().next() {
                    self.cleanup_deliveries.insert(execution_id, delivery);
                }
                return 0;
            }
            self.release_pending(execution_id.0, execution_id.1);
        }
        self.audit_for(
            outcome.execution_id.map(|execution_id| execution_id.0),
            RuntimeAudit::RequestCancelled(outcome.request_id),
        );
        self.enqueue_terminal_deliveries(outcome.deliveries)
    }

    pub fn poll_timers(&mut self) -> usize {
        let now_ms = self.clock.now_ms();
        self.retain_valid_server_client_effects();
        self.retry_quarantined_staged();
        let attachment_ids = self.attachment_runtime.keys().copied().collect::<Vec<_>>();
        for attachment_id in attachment_ids {
            self.retry_stream_terminals(attachment_id);
        }
        let retries = std::mem::take(&mut self.cleanup_attempts);
        let mut cleaned = Vec::new();
        for ((attachment_id, request_id), attempts) in retries {
            let result = self
                .operation_services
                .lock()
                .map_err(|_| LifecycleError::Unavailable)
                .and_then(|services| services.cleanup.cancel_job(attachment_id, request_id));
            if result.is_ok() || attempts + 1 >= MAX_RUNTIME_CLEANUP_ATTEMPTS {
                if result.is_err() {
                    self.audit_for(
                        Some(attachment_id),
                        RuntimeAudit::CleanupFailed { request_id },
                    );
                    self.audit_for(
                        Some(attachment_id),
                        RuntimeAudit::Forced(ForcedCleanup::Request(request_id)),
                    );
                } else {
                    self.audit_for(
                        Some(attachment_id),
                        RuntimeAudit::RequestCancelled(request_id),
                    );
                }
                if let Some(delivery) = self.cleanup_deliveries.remove(&(attachment_id, request_id))
                {
                    cleaned.push(delivery);
                }
                self.release_pending(attachment_id, request_id);
            } else {
                self.audit_for(
                    Some(attachment_id),
                    RuntimeAudit::CleanupFailed { request_id },
                );
                self.cleanup_attempts
                    .insert((attachment_id, request_id), attempts + 1);
            }
        }
        let mut queued = self.enqueue_terminal_deliveries(cleaned);
        let cancellations = self
            .requests
            .lock()
            .map(|mut requests| requests.poll_timer_cancellations())
            .unwrap_or_default();
        for outcome in cancellations {
            queued += self.apply_cancellation(outcome);
        }
        let attachment_ids = self.attachment_runtime.keys().copied().collect::<Vec<_>>();
        for attachment_id in attachment_ids {
            let timed_out = self
                .attachments
                .streams_mut(attachment_id)
                .map(|streams| streams.poll_timeouts(now_ms))
                .unwrap_or_default();
            for (message, release) in timed_out {
                if self
                    .queue_stream_terminal(
                        attachment_id,
                        StreamMessage::Abort(message).into_body(),
                        Some(release),
                    )
                    .is_err()
                {
                    break;
                }
            }
            self.release_inactive_graphics(attachment_id);
        }
        self.attachments.tick(now_ms);
        let reaped = self
            .attachment_runtime
            .keys()
            .filter(|attachment_id| self.attachments.attachment(attachment_id).is_none())
            .copied()
            .collect::<Vec<_>>();
        for attachment_id in reaped {
            self.hard_close_without_drain(attachment_id);
        }
        let slow: Vec<_> = self
            .attachment_runtime
            .iter()
            .filter_map(|(id, runtime)| {
                runtime
                    .scheduler
                    .should_close_slow_consumer(now_ms)
                    .then_some(*id)
            })
            .collect();
        for id in slow {
            self.disconnect(id);
        }
        queued
    }

    fn abort_attachment_streams_with_effects(
        &mut self,
        attachment_id: [u8; 16],
    ) -> Result<Vec<StreamDispatch>, RuntimeError> {
        let port_ids = self
            .attachments
            .streams(attachment_id)
            .map_err(RuntimeError::from_lifecycle)?
            .active_ids()
            .into_iter()
            .filter(|stream_id| {
                self.attachments
                    .streams(attachment_id)
                    .ok()
                    .and_then(|streams| streams.record(*stream_id))
                    .is_some_and(|record| {
                        record.purpose.policy.purpose == StreamPurpose::PortConnect
                    })
            })
            .collect::<BTreeSet<_>>();
        let aborted = self
            .attachments
            .streams_mut(attachment_id)
            .map_err(RuntimeError::from_lifecycle)?
            .abort_all(generated::ErrorCode::Cancelled);
        let mut dispatches = Vec::with_capacity(aborted.len());
        for (abort, release) in aborted {
            let queued = self.queue_stream_terminal(
                attachment_id,
                StreamMessage::Abort(abort.clone()).into_body(),
                Some(release.clone()),
            )?;
            let port = port_ids
                .contains(&release.stream_id)
                .then(|| PortStreamDispatch {
                    stream_id: release.stream_id,
                    event: PortStreamEvent::Aborted {
                        error: abort.error.clone(),
                        release: Some(release.clone()),
                    },
                });
            dispatches.push(StreamDispatch {
                effect: StreamEffect::Released(release),
                outbound_queued: usize::from(queued),
                finalized: None,
                port,
            });
        }
        Ok(dispatches)
    }

    pub fn disconnect(&mut self, attachment_id: [u8; 16]) -> usize {
        if let Ok(mut state) = self.state.lock() {
            state.release_attachment_ownership(attachment_id);
        }
        let active_ids = self.attachments.request_ids(attachment_id);
        let mut terminal = Vec::new();
        let mut cleanup_failed = false;
        for request_id in active_ids {
            let outcome = self
                .requests
                .lock()
                .map(|mut requests| requests.try_cancel_before_commit(attachment_id, request_id))
                .unwrap_or_default();
            if outcome.deliveries.is_empty() {
                // Commit won: detach this disconnected waiter without cancelling execution.
                self.attachments.complete_request(attachment_id, request_id);
                continue;
            }
            if let Some(execution_id) = outcome.execution_id {
                if let Some(execution) = self.pending_requests.get(&execution_id) {
                    execution.cancellation.cancel();
                }
                let result = self
                    .operation_services
                    .lock()
                    .map_err(|_| LifecycleError::Unavailable)
                    .and_then(|services| {
                        services.cleanup.cancel_job(execution_id.0, execution_id.1)
                    });
                if result.is_err() {
                    self.audit_for(
                        Some(attachment_id),
                        RuntimeAudit::CleanupFailed { request_id },
                    );
                    cleanup_failed = true;
                    continue;
                }
                self.release_pending(execution_id.0, execution_id.1);
            }
            self.audit_for(
                Some(attachment_id),
                RuntimeAudit::RequestCancelled(request_id),
            );
            self.release_deliveries(&outcome.deliveries);
            terminal.extend(outcome.deliveries);
        }
        if let Ok(mut requests) = self.requests.lock() {
            requests.disconnect(attachment_id);
        }
        self.cleanup_attempts
            .retain(|(candidate, _), _| *candidate != attachment_id);
        self.cleanup_deliveries
            .retain(|(candidate, _), _| *candidate != attachment_id);
        let cleanup_report = self
            .attachments
            .close_at(attachment_id, self.clock.now_ms());
        let _ = self.reconcile_peer_catalog();
        if cleanup_failed || !cleanup_report.complete() {
            // AttachmentManager retains failed ownership for bounded retry/force cleanup.
            return 0;
        }
        let pending = self
            .pending_requests
            .keys()
            .filter(|(candidate, _)| *candidate == attachment_id)
            .copied()
            .collect::<Vec<_>>();
        for key in pending {
            self.detach_pending_accounting(key);
        }
        self.remove_attachment_runtime_index(attachment_id);
        terminal.len()
    }

    /// Installs the subscription while the state fence is held, then returns the complete snapshot.
    pub fn subscribe(
        &mut self,
        attachment_id: [u8; 16],
        domain: Domain,
    ) -> Result<Snapshot, RuntimeError> {
        let runtime = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        if domain == Domain::Unspecified
            || runtime.subscription_cursors.len() >= MAX_SUBSCRIPTIONS
                && !runtime.subscription_cursors.contains_key(&domain)
        {
            return Err(RuntimeError::PermissionDenied);
        }
        let new_subscription = !self.attachments.has_subscription(attachment_id, domain);
        if new_subscription {
            self.attachments
                .register_subscription(attachment_id, domain)
                .map_err(RuntimeError::from_lifecycle)?;
        }
        let snapshot = match self
            .state
            .lock()
            .and_then(|state| state.snapshot(domain).map_err(Into::into))
        {
            Ok(snapshot) => snapshot,
            Err(error) => {
                if new_subscription {
                    self.attachments
                        .complete_subscription(attachment_id, domain);
                }
                return Err(error);
            }
        };
        runtime
            .subscription_cursors
            .insert(domain, snapshot.revision);
        Ok(snapshot)
    }

    pub fn resume(
        &mut self,
        attachment_id: [u8; 16],
        domain: Domain,
        after_revision: u64,
    ) -> Result<Resume, RuntimeError> {
        let runtime = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        if !self.attachments.has_subscription(attachment_id, domain) {
            return Err(RuntimeError::FailedPrecondition);
        }
        let state = self.state.lock()?;
        let resume = state.resume(domain, after_revision)?;
        runtime
            .subscription_cursors
            .insert(domain, state.revision(domain)?);
        Ok(resume)
    }

    pub fn unsubscribe(&mut self, attachment_id: [u8; 16], domain: Domain) -> bool {
        let removed = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .is_some_and(|runtime| runtime.subscription_cursors.remove(&domain).is_some());
        if removed {
            self.attachments
                .complete_subscription(attachment_id, domain);
        }
        removed
    }

    pub fn publish_state(
        &mut self,
        domain: Domain,
        value: generated::snapshot::Value,
        change: delta::Change,
        fresh_server_instance_id: [u8; 16],
    ) -> Result<PublishOutcome, RuntimeError> {
        let outcome =
            self.state
                .lock()?
                .publish(domain, value, change, fresh_server_instance_id)?;
        self.fanout_publish(&outcome)?;
        Ok(outcome)
    }

    fn fanout_publish(&mut self, outcome: &PublishOutcome) -> Result<(), RuntimeError> {
        match outcome {
            PublishOutcome::Delta(delta) => {
                let domain =
                    Domain::try_from(delta.domain).map_err(|_| RuntimeError::InvalidArgument)?;
                for wait in self.pending_event_waits.values() {
                    if wait.domain == domain && delta.revision > wait.after_revision {
                        wait.queue.push(delta.as_ref().clone());
                    }
                }
                for runtime in self.attachment_runtime.values_mut() {
                    if let std::collections::btree_map::Entry::Occupied(mut subscription) =
                        runtime.subscription_cursors.entry(domain)
                    {
                        subscription.insert(delta.revision);
                        runtime.enqueue_state(
                            StateDelivery::Delta(delta.as_ref().clone()),
                            self.clock.now_ms(),
                        );
                    }
                }
            }
            PublishOutcome::InstanceRotated { server_instance_id } => {
                for (_, wait) in std::mem::take(&mut self.pending_event_waits) {
                    wait.queue.close(generated::ErrorCode::FailedPrecondition);
                }
                let deliveries = self
                    .requests
                    .lock()
                    .map(|mut requests| requests.rotate_server_instance(*server_instance_id))
                    .unwrap_or_default();
                for delivery in &deliveries {
                    if let Some(runtime) = self.attachment_runtime.get_mut(&delivery.attachment_id)
                    {
                        runtime.server_instance_id = *server_instance_id;
                        let reserved = terminal_reserved(&delivery.response);
                        runtime.enqueue_terminal(
                            delivery.response.clone(),
                            reserved,
                            self.clock.now_ms(),
                        )?;
                    }
                }
                self.release_deliveries(&deliveries);
                self.attachments.rotate_server_instance(*server_instance_id);
                let snapshots: Vec<_> = {
                    let state = self.state.lock()?;
                    DOMAINS
                        .into_iter()
                        .map(|domain| state.snapshot(domain))
                        .collect::<Result<_, _>>()?
                };
                for runtime in self.attachment_runtime.values_mut() {
                    runtime.server_instance_id = *server_instance_id;
                    for snapshot in &snapshots {
                        let domain = Domain::try_from(snapshot.domain)
                            .map_err(|_| RuntimeError::InvalidArgument)?;
                        if let std::collections::btree_map::Entry::Occupied(mut subscription) =
                            runtime.subscription_cursors.entry(domain)
                        {
                            subscription.insert(1);
                            runtime
                                .scheduler
                                .remove_coalesce(&CoalesceKey::State(snapshot.domain));
                            runtime.enqueue_state(
                                StateDelivery::Snapshot(snapshot.clone()),
                                self.clock.now_ms(),
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn reserve_inbound(
        &mut self,
        attachment_id: [u8; 16],
        bytes: usize,
    ) -> Result<(), RuntimeError> {
        let runtime = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        let attachment_total = runtime
            .inbound_bytes
            .checked_add(bytes)
            .ok_or(RuntimeError::ResourceExhausted)?;
        let server_total = self
            .aggregate_inbound_bytes
            .checked_add(bytes)
            .ok_or(RuntimeError::ResourceExhausted)?;
        if attachment_total > MAX_INBOUND_BYTES || server_total > MAX_SERVER_INBOUND_BYTES {
            return Err(RuntimeError::ResourceExhausted);
        }
        runtime.inbound_bytes = attachment_total;
        self.aggregate_inbound_bytes = server_total;
        Ok(())
    }

    pub fn release_inbound(
        &mut self,
        attachment_id: [u8; 16],
        bytes: usize,
    ) -> Result<(), RuntimeError> {
        let runtime = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        if bytes > runtime.inbound_bytes || bytes > self.aggregate_inbound_bytes {
            return Err(RuntimeError::InvalidArgument);
        }
        runtime.inbound_bytes -= bytes;
        self.aggregate_inbound_bytes -= bytes;
        Ok(())
    }

    pub fn reserve_staged_object(
        &mut self,
        attachment_id: [u8; 16],
        object_id: &str,
    ) -> Result<(), RuntimeError> {
        let runtime = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        if object_id.is_empty()
            || object_id.len() > 4_096
            || runtime.staged_objects.contains_key(object_id)
            || runtime.staged_objects.len() >= MAX_STAGED_OBJECTS_PER_ATTACHMENT
            || self.aggregate_staged_objects >= MAX_STAGED_OBJECTS_SERVER
        {
            return Err(RuntimeError::ResourceExhausted);
        }
        runtime.staged_objects.insert(object_id.to_owned(), 0);
        self.aggregate_staged_objects += 1;
        Ok(())
    }

    pub fn reserve_staged_bytes(
        &mut self,
        attachment_id: [u8; 16],
        object_id: &str,
        bytes: u64,
    ) -> Result<(), RuntimeError> {
        let runtime = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        let object_bytes = runtime
            .staged_objects
            .get(object_id)
            .copied()
            .ok_or(RuntimeError::NotFound)?
            .checked_add(bytes)
            .ok_or(RuntimeError::ResourceExhausted)?;
        let attachment_bytes = runtime
            .staged_bytes
            .checked_add(bytes)
            .ok_or(RuntimeError::ResourceExhausted)?;
        let server_bytes = self
            .aggregate_staged_bytes
            .checked_add(bytes)
            .ok_or(RuntimeError::ResourceExhausted)?;
        if attachment_bytes > MAX_STAGED_BYTES_PER_ATTACHMENT
            || server_bytes > MAX_STAGED_BYTES_SERVER
        {
            return Err(RuntimeError::ResourceExhausted);
        }
        runtime
            .staged_objects
            .insert(object_id.to_owned(), object_bytes);
        runtime.staged_bytes = attachment_bytes;
        self.aggregate_staged_bytes = server_bytes;
        Ok(())
    }

    pub fn release_staged_bytes(
        &mut self,
        attachment_id: [u8; 16],
        object_id: &str,
        bytes: u64,
    ) -> Result<(), RuntimeError> {
        let runtime = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        let object_bytes = runtime
            .staged_objects
            .get_mut(object_id)
            .ok_or(RuntimeError::NotFound)?;
        if bytes > *object_bytes
            || bytes > runtime.staged_bytes
            || bytes > self.aggregate_staged_bytes
        {
            return Err(RuntimeError::InvalidArgument);
        }
        *object_bytes -= bytes;
        runtime.staged_bytes -= bytes;
        self.aggregate_staged_bytes -= bytes;
        Ok(())
    }

    pub fn release_staged_object(
        &mut self,
        attachment_id: [u8; 16],
        object_id: &str,
    ) -> Result<(), RuntimeError> {
        let runtime = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        let bytes = runtime
            .staged_objects
            .remove(object_id)
            .ok_or(RuntimeError::NotFound)?;
        runtime.staged_bytes -= bytes;
        self.aggregate_staged_bytes -= bytes;
        self.aggregate_staged_objects -= 1;
        Ok(())
    }

    fn publish_graphics(
        &mut self,
        attachment_id: [u8; 16],
        blobs: Vec<GraphicsBlob>,
        presentation: GraphicsPresentation,
    ) -> Result<Vec<u64>, RuntimeError> {
        self.attachments
            .authorize_stream(
                attachment_id,
                StreamPurpose::GraphicsBlob,
                generated::StreamDirection::ServerToClient,
            )
            .map_err(RuntimeError::from_lifecycle)?;
        if blobs.is_empty() {
            return Err(RuntimeError::InvalidArgument);
        }
        let total = blobs.iter().try_fold(0usize, |total, blob| {
            let size = usize::try_from(blob.purpose.declared_size)
                .map_err(|_| RuntimeError::ResourceExhausted)?;
            if size != blob.bytes.len() {
                return Err(RuntimeError::InvalidArgument);
            }
            PurposeSpec::from_open(&generated::StreamOpen {
                stream_id: 1,
                direction: generated::StreamDirection::ServerToClient as i32,
                initial_credit_bytes: 0,
                purpose: Some(generated::stream_open::Purpose::GraphicsBlob(
                    blob.purpose.clone(),
                )),
            })
            .map_err(|_| RuntimeError::InvalidArgument)?;
            total
                .checked_add(size)
                .ok_or(RuntimeError::ResourceExhausted)
        })?;
        let stream_count =
            u64::try_from(blobs.len()).map_err(|_| RuntimeError::ResourceExhausted)?;
        let next_stream_id = stream_count
            .checked_mul(2)
            .and_then(|span| self.next_graphics_stream_id.checked_add(span))
            .ok_or(RuntimeError::ResourceExhausted)?;
        self.reserve_stream_bytes(attachment_id, total)?;

        let mut admitted = Vec::with_capacity(blobs.len());
        let mut stream_id = self.next_graphics_stream_id;
        for blob in blobs {
            let open = generated::StreamOpen {
                stream_id,
                direction: generated::StreamDirection::ServerToClient as i32,
                initial_credit_bytes: 0,
                purpose: Some(generated::stream_open::Purpose::GraphicsBlob(
                    blob.purpose.clone(),
                )),
            };
            match self.stream_message(attachment_id, StreamPeer::Local, StreamMessage::Open(open)) {
                Ok(StreamDispatch {
                    effect: StreamEffect::Opened { .. },
                    ..
                }) => {}
                Ok(_) => {
                    self.rollback_graphics(attachment_id, &admitted, total);
                    return Err(RuntimeError::ResourceExhausted);
                }
                Err(error) => {
                    self.rollback_graphics(attachment_id, &admitted, total);
                    return Err(error);
                }
            }
            self.pending_graphics.insert(
                (attachment_id, stream_id),
                PendingGraphicsBlob {
                    bytes: blob.bytes,
                    offset: 0,
                    credit: 0,
                    ready: false,
                    half_closed: false,
                    finished: false,
                    sha256: blob.purpose.sha256,
                },
            );
            admitted.push(stream_id);
            stream_id += 2;
        }
        self.next_graphics_stream_id = next_stream_id;
        let presentation_result = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::FailedPrecondition)
            .and_then(|runtime| match presentation {
                GraphicsPresentation::Baseline(value) => {
                    runtime.enqueue_presentation_baseline(value, self.clock.now_ms())
                }
                GraphicsPresentation::Frame(value) => {
                    runtime.enqueue_presentation_frame(value, self.clock.now_ms())
                }
            });
        if let Err(error) = presentation_result {
            self.rollback_graphics(attachment_id, &admitted, total);
            return Err(error);
        }
        Ok(admitted)
    }

    fn rollback_graphics(&mut self, attachment_id: [u8; 16], streams: &[u64], bytes: usize) {
        for stream_id in streams {
            self.pending_graphics.remove(&(attachment_id, *stream_id));
            let _ = self.stream_message(
                attachment_id,
                StreamPeer::Local,
                StreamMessage::Abort(super::stream::abort(
                    *stream_id,
                    generated::ErrorCode::ResourceExhausted,
                )),
            );
        }
        let _ = self.release_stream_bytes(attachment_id, bytes);
    }

    fn credit_graphics(
        &mut self,
        attachment_id: [u8; 16],
        stream_id: u64,
        credit: u64,
    ) -> Result<(), RuntimeError> {
        let key = (attachment_id, stream_id);
        let Some(pending) = self.pending_graphics.get_mut(&key) else {
            return Ok(());
        };
        pending.credit = pending
            .credit
            .checked_add(credit)
            .ok_or(RuntimeError::ResourceExhausted)?;
        if !pending.ready && !pending.finished {
            pending.ready = true;
            self.ready_graphics.push_back(key);
        }
        Ok(())
    }

    fn pump_ready_graphics(&mut self, attachment_id: [u8; 16]) -> Result<(), RuntimeError> {
        let Some(position) = self
            .ready_graphics
            .iter()
            .position(|(candidate, _)| *candidate == attachment_id)
        else {
            return Ok(());
        };
        let Some(key) = self.ready_graphics.remove(position) else {
            return Ok(());
        };
        let (_, stream_id) = key;
        let Some(pending) = self.pending_graphics.get_mut(&key) else {
            return Ok(());
        };
        pending.ready = false;
        if pending.finished {
            return Ok(());
        }
        if pending.offset == pending.bytes.len() {
            let half_closed = pending.half_closed;
            let length = pending.bytes.len() as u64;
            let sha256 = pending.sha256.clone();
            let message = if half_closed {
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id,
                    final_length: Some(length),
                    sha256: Some(sha256),
                })
            } else {
                StreamMessage::HalfClose(generated::StreamHalfClose {
                    stream_id,
                    direction: generated::HalfCloseDirection::SenderToReceiver as i32,
                })
            };
            if let Err(error) = self.stream_message(attachment_id, StreamPeer::Local, message) {
                self.release_graphics(attachment_id, stream_id);
                return Err(error);
            }
            let pending = self
                .pending_graphics
                .get_mut(&key)
                .ok_or(RuntimeError::NotFound)?;
            if half_closed {
                pending.finished = true;
            } else {
                pending.half_closed = true;
                pending.ready = true;
                self.ready_graphics.push_back(key);
            }
            return Ok(());
        }
        if pending.credit == 0 {
            return Ok(());
        }
        let remaining = pending.bytes.len() - pending.offset;
        let chunk = remaining
            .min(MAX_STREAM_DATA)
            .min(usize::try_from(pending.credit).unwrap_or(usize::MAX));
        let offset = pending.offset;
        let data = pending.bytes[offset..offset + chunk].to_vec();
        if let Err(error) = self.stream_message(
            attachment_id,
            StreamPeer::Local,
            StreamMessage::Data(generated::StreamData {
                stream_id,
                offset: offset as u64,
                data,
            }),
        ) {
            self.release_graphics(attachment_id, stream_id);
            return Err(error);
        }

        let pending = self
            .pending_graphics
            .get_mut(&key)
            .ok_or(RuntimeError::NotFound)?;
        pending.offset += chunk;
        pending.credit -= chunk as u64;
        if pending.offset == pending.bytes.len() || pending.credit != 0 {
            pending.ready = true;
            self.ready_graphics.push_back(key);
        }
        Ok(())
    }

    fn release_graphics(&mut self, attachment_id: [u8; 16], stream_id: u64) {
        if let Some(pending) = self.pending_graphics.remove(&(attachment_id, stream_id)) {
            let _ = self.release_stream_bytes(attachment_id, pending.bytes.len());
        }
    }

    pub fn stream_message(
        &mut self,
        attachment_id: [u8; 16],
        peer: StreamPeer,
        message: StreamMessage,
    ) -> Result<StreamDispatch, RuntimeError> {
        let result = self.stream_message_inner(attachment_id, peer, message);
        if result.is_ok() {
            self.reconcile_peer_catalog()?;
        }
        result
    }

    fn stream_message_inner(
        &mut self,
        attachment_id: [u8; 16],
        peer: StreamPeer,
        message: StreamMessage,
    ) -> Result<StreamDispatch, RuntimeError> {
        let now_ms = self.clock.now_ms();
        let stream_id = message.stream_id();
        let graphics_credit = (peer == StreamPeer::Remote).then_some(match &message {
            StreamMessage::Accept(value) => value.initial_credit_bytes,
            StreamMessage::Credit(value) => value.additional_bytes,
            _ => 0,
        });
        let graphics_terminal = peer == StreamPeer::Remote
            && matches!(
                message,
                StreamMessage::Complete(_) | StreamMessage::Abort(_)
            );
        if let StreamMessage::Open(open) = &message {
            // Stream ID zero remains an envelope-level fatal violation and must reach the registry.
            if stream_id != 0 {
                let purpose = match PurposeSpec::from_open(open) {
                    Ok(purpose) => purpose,
                    Err(code) => {
                        let queued = self.queue_stream_terminal(
                            attachment_id,
                            StreamMessage::Abort(super::stream::abort(stream_id, code)).into_body(),
                            None,
                        )?;
                        return Ok(StreamDispatch {
                            effect: StreamEffect::None,
                            outbound_queued: usize::from(queued),
                            finalized: None,
                            port: None,
                        });
                    }
                };
                let direction = generated::StreamDirection::try_from(open.direction)
                    .map_err(|_| RuntimeError::InvalidArgument)?;
                if let Err(error) = self.attachments.authorize_stream_admission(attachment_id) {
                    let queued = self.queue_stream_terminal(
                        attachment_id,
                        StreamMessage::Abort(super::stream::abort(
                            stream_id,
                            lifecycle_error_code(error),
                        ))
                        .into_body(),
                        None,
                    )?;
                    return Ok(StreamDispatch {
                        effect: StreamEffect::None,
                        outbound_queued: usize::from(queued),
                        finalized: None,
                        port: None,
                    });
                }
                let duplicate = self
                    .attachments
                    .streams(attachment_id)
                    .map_err(RuntimeError::from_lifecycle)?
                    .contains_id(stream_id);
                if !duplicate {
                    if let Err(error) = self.attachments.authorize_stream(
                        attachment_id,
                        purpose.policy.purpose,
                        direction,
                    ) {
                        let queued = self.queue_stream_terminal(
                            attachment_id,
                            StreamMessage::Abort(super::stream::abort(
                                stream_id,
                                lifecycle_error_code(error),
                            ))
                            .into_body(),
                            None,
                        )?;
                        return Ok(StreamDispatch {
                            effect: StreamEffect::None,
                            outbound_queued: usize::from(queued),
                            finalized: None,
                            port: None,
                        });
                    }
                }
            }
        }

        let artifact_open_metadata = if peer == StreamPeer::Remote {
            match &message {
                StreamMessage::Open(open) => match open.purpose.as_ref() {
                    Some(generated::stream_open::Purpose::Artifact(artifact)) => {
                        let metadata =
                            match self.authenticate_artifact_open(attachment_id, artifact) {
                                Ok(metadata) => metadata,
                                Err(code) => {
                                    let queued = self.queue_stream_terminal(
                                        attachment_id,
                                        StreamMessage::Abort(super::stream::abort(stream_id, code))
                                            .into_body(),
                                        None,
                                    )?;
                                    return Ok(StreamDispatch {
                                        effect: StreamEffect::None,
                                        outbound_queued: usize::from(queued),
                                        finalized: None,
                                        port: None,
                                    });
                                }
                            };
                        if self.artifact_open_rejected(&metadata)? {
                            let queued = self.queue_stream_terminal(
                                attachment_id,
                                StreamMessage::Abort(super::stream::abort(
                                    stream_id,
                                    generated::ErrorCode::FailedPrecondition,
                                ))
                                .into_body(),
                                None,
                            )?;
                            return Ok(StreamDispatch {
                                effect: StreamEffect::None,
                                outbound_queued: usize::from(queued),
                                finalized: None,
                                port: None,
                            });
                        }
                        Some(metadata)
                    }
                    _ => None,
                },
                _ => None,
            }
        } else {
            None
        };
        let clipboard_open_metadata = if peer == StreamPeer::Remote {
            match &message {
                StreamMessage::Open(open) => match open.purpose.as_ref() {
                    Some(generated::stream_open::Purpose::ClipboardBlob(blob)) => {
                        Some(ClipboardBlobMetadata {
                            sender_object_id: blob.object_id.clone(),
                            media_type: blob.media_type.clone(),
                            declared_size: blob.declared_size,
                            sha256: blob.sha256.clone(),
                            prefix: Vec::new(),
                        })
                    }
                    _ => None,
                },
                _ => None,
            }
        } else {
            None
        };
        let canonical_message = message.clone();
        let existing_port = self
            .attachments
            .streams(attachment_id)
            .ok()
            .and_then(|streams| streams.record(stream_id))
            .filter(|record| record.purpose.policy.purpose == StreamPurpose::PortConnect)
            .map(|record| record.purpose.policy.direction);
        let local_message = (peer == StreamPeer::Local).then(|| message.clone().into_body());
        let inbound_bytes = match (&message, peer) {
            (StreamMessage::Data(data), StreamPeer::Remote) => data.data.len(),
            _ => 0,
        };
        if inbound_bytes != 0 {
            if let Err(error) = self.reserve_stream_bytes(attachment_id, inbound_bytes) {
                let failure =
                    self.attachments
                        .streams_mut(attachment_id)
                        .ok()
                        .and_then(|streams| {
                            streams.abort_local(stream_id, generated::ErrorCode::ResourceExhausted)
                        });
                if let Some((abort, release)) = failure {
                    self.queue_stream_terminal(
                        attachment_id,
                        StreamMessage::Abort(abort).into_body(),
                        Some(release),
                    )?;
                }
                return Err(error);
            }
        }

        let processed = self
            .attachments
            .streams_mut(attachment_id)
            .map_err(RuntimeError::from_lifecycle)?
            .process(peer, message, now_ms);
        if inbound_bytes != 0 {
            self.release_stream_bytes(attachment_id, inbound_bytes)?;
        }
        let mut effect = match processed {
            Ok(effect) => effect,
            Err(StreamFailure::Fatal) => {
                self.disconnect(attachment_id);
                return Err(RuntimeError::InvalidArgument);
            }
            Err(StreamFailure::Abort { message, release }) => {
                let effect = release
                    .clone()
                    .map(StreamEffect::Released)
                    .unwrap_or(StreamEffect::None);
                let queued = self.queue_stream_terminal(
                    attachment_id,
                    StreamMessage::Abort(message).into_body(),
                    release,
                )?;
                return Ok(StreamDispatch {
                    effect,
                    outbound_queued: usize::from(queued),
                    finalized: None,
                    port: None,
                });
            }
        };

        if let StreamEffect::Opened { purpose, .. } = &effect {
            match purpose {
                StreamPurpose::ClipboardBlob => {
                    let metadata = clipboard_open_metadata.ok_or(RuntimeError::InvalidArgument)?;
                    self.pending_clipboard_blobs
                        .insert((attachment_id, stream_id), metadata);
                }
                StreamPurpose::Artifact => {
                    let metadata = artifact_open_metadata.ok_or(RuntimeError::InvalidArgument)?;
                    self.pending_artifacts
                        .insert((attachment_id, stream_id), metadata);
                }
                _ => {}
            }
        }

        let mut auto_accept_queued = 0;
        if let StreamEffect::Opened {
            staging, purpose, ..
        } = &effect
        {
            if *staging != StagingPolicy::None {
                let can_stage =
                    self.attachment_runtime
                        .get(&attachment_id)
                        .is_some_and(|runtime| {
                            runtime.staged_objects.len() < MAX_STAGED_OBJECTS_PER_ATTACHMENT
                                && self.aggregate_staged_objects < MAX_STAGED_OBJECTS_SERVER
                        });
                if !can_stage {
                    return self.fail_opened_stream(attachment_id, stream_id);
                }
                let stage_id = match self.stream_storage.create(now_ms) {
                    Ok(stage_id) => stage_id,
                    Err(_) => return self.fail_opened_stream(attachment_id, stream_id),
                };
                if self
                    .reserve_staged_object(attachment_id, &stage_id)
                    .is_err()
                {
                    if self.stream_storage.abort(&stage_id).is_err() {
                        self.quarantined_staged.insert(stage_id, 0);
                        self.aggregate_staged_objects =
                            self.aggregate_staged_objects.saturating_add(1);
                    }
                    return self.fail_opened_stream(attachment_id, stream_id);
                }
                if !self
                    .attachments
                    .streams_mut(attachment_id)
                    .map_err(RuntimeError::from_lifecycle)?
                    .set_stage(stream_id, stage_id.clone())
                {
                    if self.stream_storage.abort(&stage_id).is_ok() {
                        let _ = self.release_staged_object(attachment_id, &stage_id);
                    } else {
                        self.quarantine_staged_object(attachment_id, &stage_id);
                    }
                    return self.fail_opened_stream(attachment_id, stream_id);
                }
                if peer == StreamPeer::Remote
                    && matches!(
                        purpose,
                        StreamPurpose::ClipboardBlob | StreamPurpose::Artifact
                    )
                {
                    let accept = generated::StreamAccept {
                        stream_id,
                        initial_credit_bytes: super::stream::DEFAULT_STREAM_CREDIT,
                    };
                    self.attachments
                        .streams_mut(attachment_id)
                        .map_err(RuntimeError::from_lifecycle)?
                        .process(StreamPeer::Local, StreamMessage::Accept(accept), now_ms)
                        .map_err(|_| RuntimeError::InvalidArgument)?;
                    if self
                        .enqueue_stream_body(
                            attachment_id,
                            StreamMessage::Accept(accept).into_body(),
                        )
                        .is_err()
                    {
                        return self.fail_opened_stream(attachment_id, stream_id);
                    }
                    auto_accept_queued = 1;
                }
            }
        }

        if let StreamEffect::Data {
            stage_id: Some(stage_id),
            data,
            ..
        } = &effect
        {
            if let Some(metadata) = self
                .pending_clipboard_blobs
                .get_mut(&(attachment_id, stream_id))
            {
                let remaining = 16usize.saturating_sub(metadata.prefix.len());
                metadata
                    .prefix
                    .extend_from_slice(&data[..data.len().min(remaining)]);
            }
            let bytes = u64::try_from(data.len()).map_err(|_| RuntimeError::ResourceExhausted)?;
            if self
                .reserve_staged_bytes(attachment_id, stage_id, bytes)
                .is_err()
            {
                return self.fail_integrity(attachment_id, stream_id);
            }
            if self.stream_storage.write(stage_id, data).is_err() {
                self.release_staged_bytes(attachment_id, stage_id, bytes)?;
                return self.fail_integrity(attachment_id, stream_id);
            }
            if !self
                .attachments
                .streams_mut(attachment_id)
                .map_err(RuntimeError::from_lifecycle)?
                .add_staged_bytes(stream_id, bytes)
            {
                self.hard_close_without_drain(attachment_id);
                return Err(RuntimeError::InvalidArgument);
            }
        }

        let mut finalized = None;
        let mut verified_artifact_identity = None;
        let mut outbound_queued = auto_accept_queued;
        let mut terminal_release_handled = false;
        if let StreamEffect::Finalize {
            stage_id: Some(stage_id),
            durable,
            ..
        } = &effect
        {
            if let Some(metadata) = self.pending_artifacts.get(&(attachment_id, stream_id)) {
                let highest = self.highest_activated_sequence(metadata.channel)?;
                let codec = &self
                    .attachment_runtime
                    .get(&attachment_id)
                    .ok_or(RuntimeError::NotFound)?
                    .codec;
                let policy = UpdateManifestPolicy {
                    now_unix_seconds: unix_time_seconds(),
                    expected_channel: metadata.channel,
                    target_triple: crate::build_info::TARGET_TRIPLE,
                    target_os: target_os(),
                    target_arch: target_arch(),
                    protocol_major: codec.protocol_major,
                    protocol_minor: codec.protocol_minor,
                    highest_activated_sequence: highest,
                };
                verified_artifact_identity = match self.update_manifest_verifier.verify_metadata(
                    &metadata.signed_manifest,
                    &metadata.sender_object_id,
                    metadata.declared_size,
                    &metadata.sha256,
                    &policy,
                ) {
                    Ok(identity) => Some(identity),
                    Err(_) => return self.fail_integrity(attachment_id, stream_id),
                };
            }
            if self
                .pending_clipboard_blobs
                .get(&(attachment_id, stream_id))
                .is_some_and(|metadata| {
                    !clipboard_image_signature_valid(&metadata.media_type, &metadata.prefix)
                })
            {
                return self.fail_integrity(attachment_id, stream_id);
            }
            let object = self
                .stream_storage
                .finalize(stage_id, *durable)
                .map_err(|_| RuntimeError::Unavailable)?;
            let release = self
                .attachments
                .streams_mut(attachment_id)
                .map_err(RuntimeError::from_lifecycle)?
                .complete_local_finalization(stream_id)
                .map_err(|_| RuntimeError::InvalidArgument)?;
            let clipboard_metadata = self
                .pending_clipboard_blobs
                .remove(&(attachment_id, stream_id));
            let artifact_metadata = self.pending_artifacts.remove(&(attachment_id, stream_id));
            match self.queue_stream_terminal(
                attachment_id,
                StreamMessage::Complete(generated::StreamComplete { stream_id }).into_body(),
                Some(release.clone()),
            ) {
                Ok(true) => outbound_queued += 1,
                Ok(false) => {}
                Err(error) => {
                    let _ = self.stream_storage.delete_finalized(&object.object_id);
                    return Err(error);
                }
            }
            if let Some(metadata) = artifact_metadata {
                if self.finalized_artifacts.len() >= MAX_FINALIZED_ARTIFACTS
                    || self.finalized_artifacts.contains_key(&object.object_id)
                {
                    let _ = self.stream_storage.delete_finalized(&object.object_id);
                    self.apply_stream_release(attachment_id, &release);
                    return Err(RuntimeError::ResourceExhausted);
                }
                let Some(identity) = verified_artifact_identity else {
                    let _ = self.stream_storage.delete_finalized(&object.object_id);
                    self.apply_stream_release(attachment_id, &release);
                    return Err(RuntimeError::FailedPrecondition);
                };
                self.finalized_artifacts.insert(
                    object.object_id.clone(),
                    FinalizedArtifactEntry {
                        metadata,
                        identity,
                        receiver_object_id: object.object_id.clone(),
                        claimed: false,
                    },
                );
            }
            if let Some(metadata) = clipboard_metadata {
                let correlated = self.pending_client_effects.iter().any(|(key, pending)| {
                    key.attachment_id == attachment_id
                        && pending.operation == OperationCode::OperationClipboardContentRequestMedia
                        && pending.expected_sender_object_id.as_deref()
                            == Some(metadata.sender_object_id.as_str())
                });
                let key = (attachment_id, metadata.sender_object_id.clone());
                if self.finalized_clipboard_objects.len() >= MAX_FINALIZED_CLIPBOARD_OBJECTS
                    || self.finalized_clipboard_objects.contains_key(&key)
                    || (!correlated
                        && self.finalized_clipboard_pastes.len() >= MAX_FINALIZED_CLIPBOARD_OBJECTS)
                {
                    let _ = self.stream_storage.delete_finalized(&object.object_id);
                    self.apply_stream_release(attachment_id, &release);
                    return Err(RuntimeError::ResourceExhausted);
                }
                self.finalized_clipboard_objects.insert(
                    key,
                    FinalizedClipboardObject {
                        receiver_object_id: object.object_id.clone(),
                        media_type: metadata.media_type.clone(),
                        declared_size: metadata.declared_size,
                        sha256: metadata.sha256.clone(),
                        correlated,
                    },
                );
                if !correlated {
                    self.finalized_clipboard_pastes
                        .push_back(FinalizedClipboardPaste {
                            attachment_id,
                            receiver_object_id: object.object_id.clone(),
                            media_type: metadata.media_type,
                            declared_size: metadata.declared_size,
                            sha256: metadata.sha256,
                        });
                }
            }
            finalized = Some(object);
            effect = StreamEffect::Released(release);
            terminal_release_handled = true;
        }

        if let Some(body) = local_message {
            if let StreamEffect::Released(release) = &effect {
                if self.queue_stream_terminal(attachment_id, body, Some(release.clone()))? {
                    outbound_queued += 1;
                }
            } else if let Err(error) = self.enqueue_stream_body(attachment_id, body) {
                if let Ok(streams) = self.attachments.streams_mut(attachment_id) {
                    if let Some((abort, release)) =
                        streams.abort_local(stream_id, generated::ErrorCode::ResourceExhausted)
                    {
                        let _ = self.queue_stream_terminal(
                            attachment_id,
                            StreamMessage::Abort(abort).into_body(),
                            Some(release),
                        );
                    }
                }
                return Err(error);
            } else {
                outbound_queued += 1;
            }
        } else if !terminal_release_handled {
            if let StreamEffect::Released(release) = &effect {
                self.apply_stream_release(attachment_id, release);
            }
        }
        if graphics_terminal {
            if let Some(pending) = self.pending_graphics.remove(&(attachment_id, stream_id)) {
                self.release_stream_bytes(attachment_id, pending.bytes.len())?;
            }
        } else if let Some(credit) = graphics_credit.filter(|credit| *credit != 0) {
            self.credit_graphics(attachment_id, stream_id, credit)?;
        }
        let port = port_stream_dispatch(
            &canonical_message,
            peer,
            &effect,
            existing_port,
            self.attachments
                .streams(attachment_id)
                .ok()
                .and_then(|streams| streams.record(stream_id)),
        );
        Ok(StreamDispatch {
            effect,
            outbound_queued,
            finalized,
            port,
        })
    }

    fn highest_activated_sequence(
        &self,
        channel: generated::UpdateChannel,
    ) -> Result<u64, RuntimeError> {
        let snapshot = self
            .state
            .lock()?
            .snapshot(Domain::UpdateStatus)
            .map_err(RuntimeError::from)?;
        let Some(snapshot::Value::UpdateStatus(status)) = snapshot.value else {
            return Err(RuntimeError::InvalidArgument);
        };
        let channel = match channel {
            generated::UpdateChannel::Stable => "stable",
            generated::UpdateChannel::Preview => "preview",
            generated::UpdateChannel::Unspecified => return Err(RuntimeError::InvalidArgument),
        };
        Ok(status
            .activated_sequences
            .iter()
            .find(|value| value.channel == channel)
            .map_or(0, |value| value.highest_sequence))
    }

    fn authenticate_artifact_open(
        &self,
        attachment_id: [u8; 16],
        artifact: &generated::ArtifactPurpose,
    ) -> Result<ArtifactMetadata, generated::ErrorCode> {
        let signed = artifact
            .signed_manifest
            .as_ref()
            .ok_or(generated::ErrorCode::InvalidArgument)?;
        let manifest = generated::UpdateManifest::decode(signed.manifest_protobuf.as_slice())
            .map_err(|_| generated::ErrorCode::InvalidArgument)?;
        let channel = generated::UpdateChannel::try_from(manifest.channel)
            .map_err(|_| generated::ErrorCode::InvalidArgument)?;
        let highest = self
            .highest_activated_sequence(channel)
            .map_err(|_| generated::ErrorCode::Unavailable)?;
        let codec = &self
            .attachment_runtime
            .get(&attachment_id)
            .ok_or(generated::ErrorCode::NotFound)?
            .codec;
        let policy = UpdateManifestPolicy {
            now_unix_seconds: unix_time_seconds(),
            expected_channel: channel,
            target_triple: crate::build_info::TARGET_TRIPLE,
            target_os: target_os(),
            target_arch: target_arch(),
            protocol_major: codec.protocol_major,
            protocol_minor: codec.protocol_minor,
            highest_activated_sequence: highest,
        };
        self.update_manifest_verifier
            .verify_metadata(
                signed,
                &artifact.object_id,
                manifest.size,
                &manifest.sha256,
                &policy,
            )
            .map_err(|error| match error {
                super::update_manifest_verifier::UpdateManifestVerificationError::InvalidStructure
                | super::update_manifest_verifier::UpdateManifestVerificationError::NonCanonicalManifest => {
                    generated::ErrorCode::InvalidArgument
                }
                super::update_manifest_verifier::UpdateManifestVerificationError::PolicyMismatch => {
                    generated::ErrorCode::FailedPrecondition
                }
                super::update_manifest_verifier::UpdateManifestVerificationError::WrongTarget => {
                    generated::ErrorCode::WrongTarget
                }
                super::update_manifest_verifier::UpdateManifestVerificationError::Rollback => {
                    generated::ErrorCode::RollbackRejected
                }
                _ => generated::ErrorCode::IntegrityFailed,
            })?;
        Ok(ArtifactMetadata {
            attachment_id,
            sender_object_id: artifact.object_id.clone(),
            signed_manifest: signed.clone(),
            channel,
            anti_rollback_sequence: manifest.anti_rollback_sequence,
            declared_size: manifest.size,
            sha256: manifest.sha256,
        })
    }

    fn artifact_open_rejected(&self, metadata: &ArtifactMetadata) -> Result<bool, RuntimeError> {
        let attachment_count = self
            .pending_artifacts
            .values()
            .filter(|value| value.attachment_id == metadata.attachment_id)
            .count()
            + self
                .finalized_artifacts
                .values()
                .filter(|value| value.metadata.attachment_id == metadata.attachment_id)
                .count();
        let duplicate = self
            .pending_artifacts
            .values()
            .chain(
                self.finalized_artifacts
                    .values()
                    .map(|value| &value.metadata),
            )
            .any(|value| {
                value.attachment_id == metadata.attachment_id
                    && value.sender_object_id == metadata.sender_object_id
            });
        Ok(duplicate
            || attachment_count >= MAX_STAGED_OBJECTS_PER_ATTACHMENT
            || self.pending_artifacts.len() + self.finalized_artifacts.len()
                >= MAX_FINALIZED_ARTIFACTS
            || metadata.anti_rollback_sequence
                <= self.highest_activated_sequence(metadata.channel)?)
    }

    fn fail_opened_stream(
        &mut self,
        attachment_id: [u8; 16],
        stream_id: u64,
    ) -> Result<StreamDispatch, RuntimeError> {
        let (abort, release) = self
            .attachments
            .streams_mut(attachment_id)
            .map_err(RuntimeError::from_lifecycle)?
            .abort_local(stream_id, generated::ErrorCode::ResourceExhausted)
            .ok_or(RuntimeError::NotFound)?;
        let queued = self.queue_stream_terminal(
            attachment_id,
            StreamMessage::Abort(abort).into_body(),
            Some(release.clone()),
        )?;
        Ok(StreamDispatch {
            effect: StreamEffect::Released(release),
            outbound_queued: usize::from(queued),
            finalized: None,
            port: None,
        })
    }

    fn fail_integrity(
        &mut self,
        attachment_id: [u8; 16],
        stream_id: u64,
    ) -> Result<StreamDispatch, RuntimeError> {
        let (abort, release) = self
            .attachments
            .streams_mut(attachment_id)
            .map_err(RuntimeError::from_lifecycle)?
            .abort_local(stream_id, generated::ErrorCode::IntegrityFailed)
            .ok_or(RuntimeError::NotFound)?;
        let queued = self.queue_stream_terminal(
            attachment_id,
            StreamMessage::Abort(abort).into_body(),
            Some(release.clone()),
        )?;
        Ok(StreamDispatch {
            effect: StreamEffect::Released(release),
            outbound_queued: usize::from(queued),
            finalized: None,
            port: None,
        })
    }

    fn apply_stream_release(&mut self, attachment_id: [u8; 16], release: &StreamRelease) {
        self.pending_clipboard_blobs
            .remove(&(attachment_id, release.stream_id));
        self.pending_artifacts
            .remove(&(attachment_id, release.stream_id));
        let Some(stage_id) = release.stage_id.as_deref() else {
            return;
        };
        if !release.finalized && self.stream_storage.abort(stage_id).is_err() {
            self.quarantine_staged_object(attachment_id, stage_id);
            return;
        }
        let _ = self.release_staged_object(attachment_id, stage_id);
    }

    fn quarantine_staged_object(&mut self, attachment_id: [u8; 16], object_id: &str) {
        let Some(runtime) = self.attachment_runtime.get_mut(&attachment_id) else {
            return;
        };
        let Some(bytes) = runtime.staged_objects.remove(object_id) else {
            return;
        };
        runtime.staged_bytes = runtime.staged_bytes.saturating_sub(bytes);
        self.quarantined_staged.insert(object_id.to_owned(), bytes);
    }

    fn retry_quarantined_staged(&mut self) {
        let ids = self.quarantined_staged.keys().cloned().collect::<Vec<_>>();
        for id in ids {
            if self.stream_storage.abort(&id).is_ok() {
                if let Some(bytes) = self.quarantined_staged.remove(&id) {
                    self.aggregate_staged_bytes = self.aggregate_staged_bytes.saturating_sub(bytes);
                    self.aggregate_staged_objects = self.aggregate_staged_objects.saturating_sub(1);
                }
            }
        }
    }

    fn queue_stream_terminal(
        &mut self,
        attachment_id: [u8; 16],
        body: generated::envelope::Body,
        release: Option<StreamRelease>,
    ) -> Result<bool, RuntimeError> {
        if self
            .enqueue_stream_body(attachment_id, body.clone())
            .is_ok()
        {
            if let Some(release) = release.as_ref() {
                self.apply_stream_release(attachment_id, release);
            }
            return Ok(true);
        }
        let pending = self
            .pending_stream_terminals
            .entry(attachment_id)
            .or_default();
        if pending.len() >= MAX_PENDING_STREAM_TERMINALS_PER_ATTACHMENT {
            self.hard_close_without_drain(attachment_id);
            return Err(RuntimeError::ResourceExhausted);
        }
        pending.push_back(PendingStreamTerminal { body, release });
        Ok(false)
    }

    fn retry_stream_terminals(&mut self, attachment_id: [u8; 16]) -> usize {
        let Some(mut pending) = self.pending_stream_terminals.remove(&attachment_id) else {
            return 0;
        };
        let mut queued = 0;
        while let Some(terminal) = pending.pop_front() {
            if self
                .enqueue_stream_body(attachment_id, terminal.body.clone())
                .is_err()
            {
                pending.push_front(terminal);
                break;
            }
            if let Some(release) = terminal.release.as_ref() {
                self.apply_stream_release(attachment_id, release);
            }
            queued += 1;
        }
        if !pending.is_empty() {
            self.pending_stream_terminals.insert(attachment_id, pending);
        }
        queued
    }

    fn writer_dequeue(&mut self, attachment_id: [u8; 16]) -> Option<Vec<u8>> {
        let mut bytes = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .and_then(AttachmentRuntime::writer_dequeue);
        if bytes.is_none() {
            let _ = self.pump_ready_graphics(attachment_id);
            bytes = self
                .attachment_runtime
                .get_mut(&attachment_id)
                .and_then(AttachmentRuntime::writer_dequeue);
        }
        if bytes.is_some() {
            self.retry_stream_terminals(attachment_id);
        }
        bytes
    }

    pub fn complete_streaming(
        &mut self,
        attachment_id: [u8; 16],
        stream_id: u64,
    ) -> Result<StreamDispatch, RuntimeError> {
        if self
            .pending_stream_terminals
            .get(&attachment_id)
            .is_some_and(|pending| !pending.is_empty())
        {
            return Err(RuntimeError::Unavailable);
        }
        let is_port = self
            .attachments
            .streams(attachment_id)
            .ok()
            .and_then(|streams| streams.record(stream_id))
            .is_some_and(|record| record.purpose.policy.purpose == StreamPurpose::PortConnect);
        let release = self
            .attachments
            .streams_mut(attachment_id)
            .map_err(RuntimeError::from_lifecycle)?
            .complete_streaming(stream_id)
            .map_err(|_| RuntimeError::FailedPrecondition)?;
        self.apply_stream_release(attachment_id, &release);
        let port = is_port.then(|| PortStreamDispatch {
            stream_id,
            event: PortStreamEvent::Released {
                release: release.clone(),
            },
        });
        Ok(StreamDispatch {
            effect: StreamEffect::Released(release),
            outbound_queued: 0,
            finalized: None,
            port,
        })
    }

    fn enqueue_stream_body(
        &mut self,
        attachment_id: [u8; 16],
        body: generated::envelope::Body,
    ) -> Result<(), RuntimeError> {
        self.attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?
            .enqueue_stream_body(body, self.clock.now_ms())
    }

    pub fn revoke_stream_capability(
        &mut self,
        attachment_id: [u8; 16],
        capability: Capability,
    ) -> Result<usize, RuntimeError> {
        let aborted = self
            .attachments
            .revoke_capability(attachment_id, capability)
            .map_err(RuntimeError::from_lifecycle)?;
        let mut queued = 0;
        let mut enqueue_failed = false;
        for (message, release) in aborted {
            match self.queue_stream_terminal(
                attachment_id,
                StreamMessage::Abort(message).into_body(),
                Some(release),
            ) {
                Ok(true) => queued += 1,
                Ok(false) | Err(_) => enqueue_failed = true,
            }
        }
        self.release_inactive_graphics(attachment_id);
        if capability == Capability::UpdateStage {
            let finalized = self
                .finalized_artifacts
                .iter()
                .filter(|(_, entry)| entry.metadata.attachment_id == attachment_id)
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();
            for object_id in finalized {
                self.finalized_artifacts.remove(&object_id);
                let _ = self.stream_storage.delete_finalized(&object_id);
            }
        }
        self.pending_server_client_effects.retain(|key, pending| {
            key.attachment_id != attachment_id || pending.capability != capability
        });
        self.deferred_server_client_effects
            .retain(|(candidate, _), (_, required)| {
                *candidate != attachment_id || *required != capability
            });
        let revoked_effects = self
            .pending_client_effects
            .iter()
            .filter(|(key, pending)| {
                (key.attachment_id == attachment_id
                    && self.scheduled_operations.get(key).is_some_and(|scheduled| {
                        scheduled.context.metadata.capability == capability
                    }))
                    || (pending.target_attachment_id == attachment_id
                        && pending.capability == capability)
            })
            .map(|(key, _)| key)
            .copied()
            .collect::<Vec<_>>();
        for key in revoked_effects {
            queued += self.complete_operation(key, Err(generated::ErrorCode::PermissionDenied));
        }
        if enqueue_failed {
            self.hard_close_without_drain(attachment_id);
            Err(RuntimeError::ResourceExhausted)
        } else {
            self.reconcile_peer_catalog()?;
            Ok(queued)
        }
    }

    fn release_inactive_graphics(&mut self, attachment_id: [u8; 16]) {
        let inactive = self
            .pending_graphics
            .keys()
            .filter(|(candidate, stream_id)| {
                *candidate == attachment_id
                    && self
                        .attachments
                        .streams(attachment_id)
                        .map_or(true, |streams| streams.record(*stream_id).is_none())
            })
            .copied()
            .collect::<Vec<_>>();
        for key in inactive {
            if let Some(pending) = self.pending_graphics.remove(&key) {
                let _ = self.release_stream_bytes(attachment_id, pending.bytes.len());
            }
        }
    }

    /// Stream bytes share the existing inbound-memory authority.
    pub fn reserve_stream_bytes(
        &mut self,
        attachment_id: [u8; 16],
        bytes: usize,
    ) -> Result<(), RuntimeError> {
        self.reserve_inbound(attachment_id, bytes)?;
        let runtime = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        runtime.stream_bytes_in_flight = runtime
            .stream_bytes_in_flight
            .checked_add(bytes)
            .ok_or(RuntimeError::ResourceExhausted)?;
        Ok(())
    }

    pub fn release_stream_bytes(
        &mut self,
        attachment_id: [u8; 16],
        bytes: usize,
    ) -> Result<(), RuntimeError> {
        let runtime = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        if bytes > runtime.stream_bytes_in_flight {
            return Err(RuntimeError::InvalidArgument);
        }
        runtime.stream_bytes_in_flight -= bytes;
        self.release_inbound(attachment_id, bytes)
    }

    pub fn aggregate_usage(&self) -> (usize, u64, usize) {
        (
            self.aggregate_inbound_bytes,
            self.aggregate_staged_bytes,
            self.aggregate_staged_objects,
        )
    }

    #[cfg(test)]
    pub fn request_active_count(&self, attachment_id: [u8; 16]) -> usize {
        self.requests
            .lock()
            .map_or(0, |requests| requests.active_count(attachment_id))
    }

    #[cfg(test)]
    fn assert_lifecycle_indexes(&self, attachment_id: [u8; 16]) {
        let owned_requests = self.attachments.request_ids(attachment_id);
        let indexed_requests: BTreeSet<u64> = self
            .requests
            .lock()
            .map(|requests| requests.active_ids(attachment_id).into_iter().collect())
            .unwrap_or_default();
        assert_eq!(
            indexed_requests, owned_requests,
            "request execution index drift"
        );
        if let Ok(requests) = self.requests.lock() {
            assert!(self
                .pending_requests
                .keys()
                .all(|execution_id| requests.has_execution(*execution_id)));
        }

        let owned_subscriptions = self.attachments.subscription_domains(attachment_id);
        let indexed_subscriptions: BTreeSet<Domain> = self
            .attachment_runtime
            .get(&attachment_id)
            .map(|runtime| runtime.subscription_cursors.keys().copied().collect())
            .unwrap_or_default();
        assert_eq!(
            indexed_subscriptions, owned_subscriptions,
            "subscription cursor index drift"
        );
    }

    #[cfg(test)]
    pub fn idempotency_len(&self) -> usize {
        self.requests
            .lock()
            .map_or(0, |requests| requests.idempotency_len())
    }

    pub fn runtime_audit(&self) -> Vec<RuntimeAudit> {
        self.audit
            .lock()
            .map(|audit| audit.iter().map(|record| record.event.clone()).collect())
            .unwrap_or_default()
    }

    fn release_deliveries(&mut self, deliveries: &[Delivery]) {
        for delivery in deliveries {
            self.attachments
                .complete_request(delivery.attachment_id, delivery.response.request_id);
        }
    }
}

impl RuntimeError {
    fn from_lifecycle(error: LifecycleError) -> Self {
        match error {
            LifecycleError::PermissionDenied => Self::PermissionDenied,
            LifecycleError::FailedPrecondition | LifecycleError::WrongState => {
                Self::FailedPrecondition
            }
            LifecycleError::Unavailable => Self::Unavailable,
            LifecycleError::ResourceExhausted => Self::ResourceExhausted,
            _ => Self::InvalidArgument,
        }
    }
}

fn lifecycle_error_code(error: LifecycleError) -> generated::ErrorCode {
    match error {
        LifecycleError::PermissionDenied => generated::ErrorCode::PermissionDenied,
        LifecycleError::FailedPrecondition | LifecycleError::WrongState => {
            generated::ErrorCode::FailedPrecondition
        }
        LifecycleError::Unavailable => generated::ErrorCode::Unavailable,
        LifecycleError::ResourceExhausted => generated::ErrorCode::ResourceExhausted,
        _ => generated::ErrorCode::InvalidArgument,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HandlerFailure(pub generated::ErrorCode);

pub type ServiceResult = Result<ServiceCompletion, generated::ErrorCode>;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct OperationKey {
    pub attachment_id: [u8; 16],
    pub request_id: u64,
}

pub type ServiceDispatch = ServiceResult;

#[derive(Clone, Default)]
pub struct CancellationToken(Arc<AtomicBool>);
impl CancellationToken {
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    pub(crate) fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
}

#[derive(Clone)]
pub struct CommitTransaction {
    requests: Arc<Mutex<RequestEngine>>,
    attachment_id: [u8; 16],
    request_id: u64,
    metadata: &'static OperationMetadata,
}
impl CommitTransaction {
    pub fn commit(&self) -> Result<(), generated::ErrorCode> {
        let _immutable_policy = self.metadata;
        self.requests
            .lock()
            .map_err(|_| generated::ErrorCode::Unavailable)?
            .mark_committed(self.attachment_id, self.request_id)
            .then_some(())
            .ok_or(generated::ErrorCode::Cancelled)
    }
    pub fn is_committed(&self) -> bool {
        self.requests
            .lock()
            .is_ok_and(|requests| requests.is_committed(self.attachment_id, self.request_id))
    }
}

#[derive(Clone)]
pub struct AttachmentAuthority {
    pub principal: VerifiedPrincipal,
    pub attachment_id: [u8; 16],
    pub role: Role,
    pub capabilities: BTreeSet<Capability>,
    pub domains: BTreeSet<Domain>,
}

#[derive(Clone)]
pub struct RequestContext {
    pub authority: AttachmentAuthority,
    pub metadata: &'static OperationMetadata,
    pub request_id: u64,
    pub receipt_ms: u64,
    pub deadline_at_ms: u64,
    pub cancellation: CancellationToken,
    pub commit: CommitTransaction,
    pub handoff: HandoffPolicy,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeMutation {
    pub domain: Domain,
    pub value: generated::snapshot::Value,
    pub change: delta::Change,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ServiceCompletion {
    pub result: generated::OperationResult,
    pub mutation: Option<RuntimeMutation>,
    error: Option<generated::Error>,
    scheduled: Option<OperationKey>,
    owner_reconciled: bool,
}
impl ServiceCompletion {
    pub fn result(result: generated::OperationResult) -> Self {
        Self {
            result,
            mutation: None,
            error: None,
            scheduled: None,
            owner_reconciled: false,
        }
    }

    pub fn detailed_error(code: generated::ErrorCode, mut detail: String) -> Self {
        if detail.len() > MAX_CLIENT_EFFECT_ERROR_DETAIL_BYTES {
            let mut end = MAX_CLIENT_EFFECT_ERROR_DETAIL_BYTES;
            while !detail.is_char_boundary(end) {
                end -= 1;
            }
            detail.truncate(end);
        }
        Self {
            result: generated::OperationResult::default(),
            mutation: None,
            error: Some(generated::Error {
                code: code as i32,
                detail,
            }),
            scheduled: None,
            owner_reconciled: false,
        }
    }

    pub fn scheduled(key: OperationKey) -> Self {
        Self {
            result: generated::OperationResult::default(),
            mutation: None,
            error: None,
            scheduled: Some(key),
            owner_reconciled: false,
        }
    }

    pub(crate) fn mark_owner_reconciled(&mut self) {
        self.owner_reconciled = true;
    }

    pub(crate) fn is_owner_reconciled(&self) -> bool {
        self.owner_reconciled
    }
}

pub struct ServiceJob {
    receiver: mpsc::Receiver<ServiceResult>,
}
impl ServiceJob {
    fn spawn(run: impl FnOnce() -> ServiceResult + Send + 'static) -> Self {
        let (sender, receiver) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ = sender.send(run());
        });
        Self { receiver }
    }
    fn wait(self) -> ServiceResult {
        self.receiver
            .recv()
            .unwrap_or(Err(generated::ErrorCode::Unavailable))
    }
}

enum PreparedExecution {
    Builtin(Box<generated::OperationArguments>),
    Service(ServiceJob),
}

pub struct PreparedRequest {
    attachment_id: [u8; 16],
    request_id: u64,
    operation: OperationCode,
    context: RequestContext,
    sensitive_audit: Option<SensitiveAuditContext>,
    execution: PreparedExecution,
}

struct ScheduledRequest {
    attachment_id: [u8; 16],
    request_id: u64,
    operation: OperationCode,
    context: RequestContext,
    sensitive_audit: Option<SensitiveAuditContext>,
}

struct PendingClientEffect {
    success: ServiceCompletion,
    operation: OperationCode,
    capability: Capability,
    target_attachment_id: [u8; 16],
    effect_request_id: u64,
    expected_sender_object_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum ServerClientEffectKind {
    Browser,
    WindowTitle,
    Notification,
    Clipboard,
}

struct PendingServerClientEffect {
    capability: Capability,
    kind: ServerClientEffectKind,
    expects_clipboard_text: bool,
    workspace_id: String,
    pane_id: String,
    ownership_generation: u64,
    principal: VerifiedPrincipal,
    deadline_at_ms: u64,
}

fn server_client_effect_kind(
    effect: &generated::client_effect::Effect,
) -> Option<(ServerClientEffectKind, bool)> {
    use generated::client_effect::Effect;
    Some(match effect {
        Effect::WindowTitle(_) => (ServerClientEffectKind::WindowTitle, true),
        Effect::Notification(_) => (ServerClientEffectKind::Notification, false),
        Effect::Clipboard(_) => (ServerClientEffectKind::Clipboard, false),
        Effect::BrowserOpen(_) => (ServerClientEffectKind::Browser, false),
    })
}

fn safe_client_effect_text(value: &str, allow_empty: bool) -> bool {
    (allow_empty || !value.is_empty())
        && value.len() <= 4_096
        && !value.chars().any(char::is_control)
}

fn server_client_effect_capability_matches(
    effect: &generated::client_effect::Effect,
    capability: Capability,
) -> bool {
    use generated::{client_effect::Effect, OperationCode};
    match effect {
        Effect::WindowTitle(value) => {
            capability == Capability::RuntimeMutate
                && value
                    .title
                    .as_deref()
                    .is_none_or(|title| safe_client_effect_text(title, true))
        }
        Effect::Notification(value) => {
            capability == Capability::RuntimeMutate
                && safe_client_effect_text(&value.title, false)
                && safe_client_effect_text(&value.body, true)
                && safe_client_effect_text(&value.level, true)
        }
        Effect::Clipboard(request) => {
            let operation = match capability {
                Capability::ClipboardReadText
                    if request.offer.is_none() && request.object_id.is_none() =>
                {
                    OperationCode::OperationClipboardReadText
                }
                Capability::ClipboardReadText => {
                    OperationCode::OperationClipboardContentRequestText
                }
                Capability::ClipboardReadMedia
                    if request.offer.is_none() && request.object_id.is_none() =>
                {
                    OperationCode::OperationClipboardReadMedia
                }
                Capability::ClipboardReadMedia => {
                    OperationCode::OperationClipboardContentRequestMedia
                }
                Capability::ClipboardWriteText => OperationCode::OperationClipboardWriteText,
                Capability::ClipboardWriteMedia => OperationCode::OperationClipboardWriteMedia,
                _ => return false,
            };
            super::operation::valid_clipboard_request(operation, request)
        }
        Effect::BrowserOpen(target) => {
            capability == Capability::BrowserOpen
                && crate::browser_url::validate_browser_open_url(&target.url).is_ok()
                && !target.workspace_id.is_empty()
                && !target.pane_id.is_empty()
                && target.target_attachment_id.len() == 16
        }
    }
}

fn clipboard_image_signature_valid(media_type: &str, bytes: &[u8]) -> bool {
    match media_type {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes[8..12] == *b"WEBP",
        "image/bmp" => bytes.starts_with(b"BM"),
        _ => false,
    }
}

fn clipboard_result_valid(
    operation: OperationCode,
    capability: Capability,
    offer: &generated::ClipboardOffer,
) -> bool {
    let (class, validation_operation, expected_capability) = match operation {
        OperationCode::OperationClipboardReadText
        | OperationCode::OperationClipboardContentRequestText => (
            generated::ClipboardMediaClass::Text,
            OperationCode::OperationClipboardWriteText,
            Capability::ClipboardReadText,
        ),
        OperationCode::OperationClipboardReadMedia
        | OperationCode::OperationClipboardContentRequestMedia => (
            generated::ClipboardMediaClass::Image,
            OperationCode::OperationClipboardWriteMedia,
            Capability::ClipboardReadMedia,
        ),
        _ => return false,
    };
    capability == expected_capability
        && super::operation::valid_clipboard_request(
            validation_operation,
            &generated::ClipboardRequest {
                media_class: class as i32,
                offer: Some(offer.clone()),
                ..Default::default()
            },
        )
}

impl PreparedRequest {
    pub fn context(&self) -> &RequestContext {
        &self.context
    }
}

/// Non-owning execution resource index. AttachmentManager owns request lifecycle.
struct PendingRequest {
    cancellation: CancellationToken,
    inbound_bytes: usize,
    staged_object: Option<String>,
}

pub enum PrepareRequestOutcome {
    Execute(Box<PreparedRequest>),
    Delivered(usize),
    Pending,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestDispatch {
    Queued { terminal_count: usize },
    Pending,
    AttachmentClosed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandlerPath {
    RuntimeQuery,
    StateMutation,
    ExactService,
}

#[derive(Clone, Copy, Default)]
pub struct OperationHandlers;

impl OperationHandlers {
    fn dispatch(
        &self,
        operation: OperationCode,
        context: RequestContext,
        arguments: &generated::OperationArguments,
        service: Arc<dyn OperationService>,
    ) -> Result<PreparedExecution, HandlerFailure> {
        dispatch_operation(operation, context, arguments, service)
    }

    pub fn operations(&self) -> impl Iterator<Item = OperationCode> {
        HANDLER_OPERATIONS.into_iter()
    }

    pub fn path(&self, operation: OperationCode) -> Option<HandlerPath> {
        metadata(operation).map(|metadata| {
            if metadata.capability == Capability::RuntimeQuery && !requires_exact_service(operation)
            {
                HandlerPath::RuntimeQuery
            } else if is_pure_state_mutation(operation) {
                HandlerPath::StateMutation
            } else {
                HandlerPath::ExactService
            }
        })
    }
}

macro_rules! define_operation_handlers {
    ($($operation:ident => $handler:ident($variant:ident: $argument:ident),)*) => {
        const HANDLER_OPERATIONS: [OperationCode; OPERATION_COUNT] = [
            $(OperationCode::$operation,)*
        ];

        pub trait OperationService: Send + Sync {
            fn handle_operation(
                &self,
                _context: &RequestContext,
                _operation: OperationCode,
                _arguments: generated::OperationArguments,
            ) -> ServiceDispatch {
                Err(generated::ErrorCode::Unavailable)
            }

            $(fn $handler(
                &self,
                context: &RequestContext,
                arguments: generated::$argument,
            ) -> ServiceDispatch {
                self.handle_operation(
                    context,
                    OperationCode::$operation,
                    generated::OperationArguments {
                        value: Some(generated::operation_arguments::Value::$variant(arguments)),
                    },
                )
            })*
        }

        struct UnavailableOperationService;
        impl OperationService for UnavailableOperationService {}

        fn dispatch_operation(
            operation: OperationCode,
            context: RequestContext,
            arguments: &generated::OperationArguments,
            service: Arc<dyn OperationService>,
        ) -> Result<PreparedExecution, HandlerFailure> {
            match (operation, arguments.value.as_ref()) {
                (OperationCode::OperationUnspecified, _) => {
                    Err(HandlerFailure(generated::ErrorCode::UnsupportedOperation))
                }
                $((OperationCode::$operation, Some(generated::operation_arguments::Value::$variant(arguments))) => {
                    $handler(context, arguments.clone(), service)
                },)*
                _ => Err(HandlerFailure(generated::ErrorCode::InvalidArgument)),
            }
        }

        $(fn $handler(
            context: RequestContext,
            arguments: generated::$argument,
            service: Arc<dyn OperationService>,
        ) -> Result<PreparedExecution, HandlerFailure> {
            let operation = OperationCode::$operation;
            if is_builtin_operation(operation) {
                return Ok(PreparedExecution::Builtin(Box::new(generated::OperationArguments {
                    value: Some(generated::operation_arguments::Value::$variant(arguments)),
                })));
            }
            Ok(PreparedExecution::Service(ServiceJob::spawn(move || {
                service.$handler(&context, arguments)
            })))
        })*
    };
}

include!("runtime_handlers.rs");

fn is_builtin_operation(operation: OperationCode) -> bool {
    metadata(operation).is_some_and(|metadata| {
        (metadata.capability == Capability::RuntimeQuery && !requires_exact_service(operation))
            || is_pure_state_mutation(operation)
    })
}

fn requires_exact_service(operation: OperationCode) -> bool {
    use OperationCode::*;
    metadata(operation).is_some()
        && !is_pure_state_mutation(operation)
        && !matches!(
            operation,
            OperationLinkPeers
                | OperationLinkInspect
                | OperationLinkCapabilities
                | OperationLinkDomains
                | OperationLinkStreams
                | OperationLinkEvents
                | OperationLinkDoctor
        )
}

fn is_pure_state_mutation(operation: OperationCode) -> bool {
    use OperationCode::*;
    metadata(operation).is_some_and(|meta| meta.result != ResultKind::Api)
        && matches!(
            operation,
            OperationAgentRename
                | OperationAttentionClear
                | OperationAttentionRaise
                | OperationPaneClearAgentAuthority
                | OperationPaneReleaseAgent
                | OperationPaneRename
                | OperationTabRename
                | OperationWorkspacePin
                | OperationWorkspaceRename
                | OperationWorkspaceUnpin
        )
}

impl<C: Clock> RuntimeServices<C> {
    pub fn register_operation_service(&mut self, service: Arc<dyn OperationService>) {
        if let Ok(mut services) = self.operation_services.lock() {
            services.operations = service;
        }
    }

    pub fn register_cleanup_service(&mut self, service: Arc<dyn RuntimeCleanupService>) {
        if let Ok(mut services) = self.operation_services.lock() {
            services.cleanup = service;
        }
    }

    pub fn prepare_request(
        &mut self,
        attachment_id: [u8; 16],
        mut request: Request,
    ) -> PrepareRequestOutcome {
        if self
            .pending_server_client_effects
            .contains_key(&OperationKey {
                attachment_id,
                request_id: request.request_id,
            })
        {
            return PrepareRequestOutcome::Pending;
        }
        let inbound_bytes = request.encoded_len();
        if self.reserve_inbound(attachment_id, inbound_bytes).is_err() {
            let outcome = self.reject_request(
                attachment_id,
                request.request_id,
                generated::ErrorCode::ResourceExhausted,
            );
            return self.prepare_terminal(attachment_id, outcome);
        }
        match self.begin_request(attachment_id, &request) {
            BeginOutcome::Execute { metadata } => {
                let operation = metadata.operation;
                let (principal, negotiated) =
                    match self.attachments.negotiated_authority(attachment_id) {
                        Ok(authority) => authority,
                        Err(error) => {
                            self.release_inbound(attachment_id, inbound_bytes).ok();
                            let deliveries = self.fail_request(
                                attachment_id,
                                request.request_id,
                                lifecycle_error_code(error),
                            );
                            return PrepareRequestOutcome::Delivered(
                                self.enqueue_terminal_deliveries(deliveries),
                            );
                        }
                    };
                let receipt_ms = self.clock.now_ms();
                let cancellation = CancellationToken::default();
                let context = RequestContext {
                    authority: AttachmentAuthority {
                        principal,
                        attachment_id,
                        role: Role::try_from(negotiated.role).unwrap_or(Role::Unspecified),
                        capabilities: negotiated
                            .capabilities
                            .iter()
                            .filter_map(|value| Capability::try_from(*value).ok())
                            .collect(),
                        domains: negotiated
                            .domains
                            .iter()
                            .filter_map(|value| Domain::try_from(*value).ok())
                            .collect(),
                    },
                    metadata,
                    request_id: request.request_id,
                    receipt_ms,
                    deadline_at_ms: receipt_ms + u64::from(request.deadline_ms),
                    cancellation: cancellation.clone(),
                    commit: CommitTransaction {
                        requests: self.requests.clone(),
                        attachment_id,
                        request_id: request.request_id,
                        metadata,
                    },
                    handoff: metadata.handoff(),
                };
                if let Err(error) = self
                    .attachments
                    .authorize_operation(attachment_id, operation)
                {
                    let audit = match self.authorize_effect_target(operation, &request, &context) {
                        Ok(audit) => audit,
                        Err((_, audit)) => audit,
                    };
                    if let Some(audit) = audit {
                        self.audit_for(
                            Some(attachment_id),
                            RuntimeAudit::SensitiveEffect {
                                request_id: request.request_id,
                                operation,
                                context: audit,
                                outcome: SensitiveAuditOutcome::Denied(lifecycle_error_code(error)),
                            },
                        );
                    }
                    self.release_inbound(attachment_id, inbound_bytes).ok();
                    let deliveries = self.fail_request(
                        attachment_id,
                        request.request_id,
                        lifecycle_error_code(error),
                    );
                    return PrepareRequestOutcome::Delivered(
                        self.enqueue_terminal_deliveries(deliveries),
                    );
                }
                self.claim_automation_pane_input_target(operation, &mut request, &context);
                let sensitive_audit = match self
                    .authorize_effect_target(operation, &request, &context)
                {
                    Ok(audit) => audit,
                    Err((code, audit)) => {
                        if let Some(context) = audit {
                            self.audit_for(
                                Some(attachment_id),
                                RuntimeAudit::SensitiveEffect {
                                    request_id: request.request_id,
                                    operation,
                                    context,
                                    outcome: SensitiveAuditOutcome::Denied(code),
                                },
                            );
                        }
                        self.release_inbound(attachment_id, inbound_bytes).ok();
                        let deliveries = self.fail_request(attachment_id, request.request_id, code);
                        return PrepareRequestOutcome::Delivered(
                            self.enqueue_terminal_deliveries(deliveries),
                        );
                    }
                };
                let staged_object = match staged_object_reservation(operation, &request) {
                    Some((object_id, bytes)) => {
                        let reserved = self
                            .reserve_staged_object(attachment_id, &object_id)
                            .and_then(|()| {
                                self.reserve_staged_bytes(attachment_id, &object_id, bytes)
                                    .inspect_err(|_| {
                                        self.release_staged_object(attachment_id, &object_id).ok();
                                    })
                            });
                        if reserved.is_err() {
                            self.release_inbound(attachment_id, inbound_bytes).ok();
                            let deliveries = self.fail_request(
                                attachment_id,
                                request.request_id,
                                generated::ErrorCode::ResourceExhausted,
                            );
                            return PrepareRequestOutcome::Delivered(
                                self.enqueue_terminal_deliveries(deliveries),
                            );
                        }
                        Some(object_id)
                    }
                    None => None,
                };
                self.pending_requests.insert(
                    (attachment_id, request.request_id),
                    PendingRequest {
                        cancellation,
                        inbound_bytes,
                        staged_object,
                    },
                );
                let service = self
                    .operation_services
                    .lock()
                    .ok()
                    .map(|services| services.operations.clone());
                let Some(service) = service else {
                    self.release_pending(attachment_id, request.request_id);
                    let deliveries = self.fail_request(
                        attachment_id,
                        request.request_id,
                        generated::ErrorCode::Unavailable,
                    );
                    return PrepareRequestOutcome::Delivered(
                        self.enqueue_terminal_deliveries(deliveries),
                    );
                };
                let Some(arguments) = request.arguments.as_ref() else {
                    self.release_pending(attachment_id, request.request_id);
                    let deliveries = self.fail_request(
                        attachment_id,
                        request.request_id,
                        generated::ErrorCode::InvalidArgument,
                    );
                    return PrepareRequestOutcome::Delivered(
                        self.enqueue_terminal_deliveries(deliveries),
                    );
                };
                match self
                    .handlers
                    .dispatch(operation, context.clone(), arguments, service)
                {
                    Ok(execution) => PrepareRequestOutcome::Execute(Box::new(PreparedRequest {
                        attachment_id,
                        request_id: request.request_id,
                        operation,
                        context,
                        sensitive_audit,
                        execution,
                    })),
                    Err(HandlerFailure(code)) => {
                        self.release_pending(attachment_id, request.request_id);
                        let deliveries = self.fail_request(attachment_id, request.request_id, code);
                        PrepareRequestOutcome::Delivered(
                            self.enqueue_terminal_deliveries(deliveries),
                        )
                    }
                }
            }
            BeginOutcome::Terminal(response) => {
                self.release_inbound(attachment_id, inbound_bytes).ok();
                self.prepare_terminal(attachment_id, BeginOutcome::Terminal(response))
            }
            BeginOutcome::Waiting | BeginOutcome::DuplicateIgnored => {
                self.release_inbound(attachment_id, inbound_bytes).ok();
                PrepareRequestOutcome::Pending
            }
        }
    }

    fn audit_sensitive_denial(
        &self,
        attachment_id: [u8; 16],
        request: &Request,
        metadata: &'static OperationMetadata,
        code: generated::ErrorCode,
    ) {
        let Ok((principal, negotiated)) = self.attachments.negotiated_authority(attachment_id)
        else {
            return;
        };
        let receipt_ms = self.clock.now_ms();
        let context = RequestContext {
            authority: AttachmentAuthority {
                principal,
                attachment_id,
                role: Role::try_from(negotiated.role).unwrap_or(Role::Unspecified),
                capabilities: negotiated
                    .capabilities
                    .iter()
                    .filter_map(|value| Capability::try_from(*value).ok())
                    .collect(),
                domains: negotiated
                    .domains
                    .iter()
                    .filter_map(|value| Domain::try_from(*value).ok())
                    .collect(),
            },
            metadata,
            request_id: request.request_id,
            receipt_ms,
            deadline_at_ms: receipt_ms + u64::from(request.deadline_ms),
            cancellation: CancellationToken::default(),
            commit: CommitTransaction {
                requests: self.requests.clone(),
                attachment_id,
                request_id: request.request_id,
                metadata,
            },
            handoff: metadata.handoff(),
        };
        let audit = match self.authorize_effect_target(metadata.operation, request, &context) {
            Ok(audit) => audit,
            Err((_, audit)) => audit,
        };
        if let Some(context) = audit {
            self.audit_for(
                Some(attachment_id),
                RuntimeAudit::SensitiveEffect {
                    request_id: request.request_id,
                    operation: metadata.operation,
                    context,
                    outcome: SensitiveAuditOutcome::Denied(code),
                },
            );
        }
    }

    fn claim_automation_pane_input_target(
        &mut self,
        operation: OperationCode,
        request: &mut Request,
        context: &RequestContext,
    ) {
        use generated::operation_arguments::Value;
        if !matches!(
            operation,
            OperationCode::OperationPaneSendInput
                | OperationCode::OperationPaneSendKeys
                | OperationCode::OperationPaneSendText
        ) || context.authority.role != Role::Automation
            || !context
                .authority
                .capabilities
                .contains(&Capability::TerminalInput)
            || self
                .attachments
                .verified_principal(&context.authority.attachment_id)
                != Some(context.authority.principal.clone())
        {
            return;
        }
        let Some(Value::Api(arguments)) = request
            .arguments
            .as_mut()
            .and_then(|arguments| arguments.value.as_mut())
        else {
            return;
        };
        let Some(authority) = arguments.authority.as_mut() else {
            return;
        };
        let (Some(pane_id), Some(generation)) =
            (authority.pane_id.as_deref(), authority.ownership_generation)
        else {
            return;
        };
        let claim_workspace = self.state.lock().ok().and_then(|state| {
            let pane = state.pane_state(pane_id)?;
            (generation == pane.ownership_generation
                && authority
                    .workspace_id
                    .as_deref()
                    .is_none_or(|workspace_id| workspace_id == pane.workspace_id)
                && state
                    .target_ownership_for_pane(pane_id)
                    .is_none_or(|ownership| {
                        ownership.active_attachment_id == [0; 16]
                            || ownership.active_attachment_id == context.authority.attachment_id
                    }))
            .then(|| pane.workspace_id.clone())
        });
        let Some(claim_workspace) = claim_workspace else {
            return;
        };
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let existing = state.target_ownership_for_pane(pane_id).cloned();
        let claimed_generation = match existing.as_ref() {
            Some(ownership)
                if ownership.active_attachment_id == context.authority.attachment_id =>
            {
                authority.ownership_generation = Some(ownership.generation);
                return;
            }
            Some(ownership) => ownership.generation.checked_add(1),
            None => Some(generation),
        };
        let Some(claimed_generation) = claimed_generation else {
            return;
        };
        let claimed = TargetOwnership {
            workspace_id: existing
                .as_ref()
                .map(|ownership| ownership.workspace_id.clone())
                .unwrap_or(claim_workspace),
            pane_id: pane_id.to_owned(),
            generation: claimed_generation,
            principal: context.authority.principal.clone(),
            active_attachment_id: context.authority.attachment_id,
            foreground: true,
        };
        if state.set_target_ownership(claimed).is_ok() {
            authority.ownership_generation = Some(claimed_generation);
        }
    }

    fn authorize_effect_target(
        &self,
        operation: OperationCode,
        request: &Request,
        context: &RequestContext,
    ) -> Result<Option<SensitiveAuditContext>, (generated::ErrorCode, Option<SensitiveAuditContext>)>
    {
        use generated::operation_arguments::Value;
        use OperationCode::*;
        let value = request
            .arguments
            .as_ref()
            .and_then(|arguments| arguments.value.as_ref());
        let requested =
            match (operation, value) {
                (
                    OperationPaneSendInput | OperationPaneSendKeys | OperationPaneSendText,
                    Some(Value::Api(arguments)),
                ) => arguments.authority.as_ref().and_then(|authority| {
                    Some((
                        authority.workspace_id.clone(),
                        authority.pane_id.clone()?,
                        authority.ownership_generation?,
                        Some(context.authority.attachment_id),
                    ))
                }),
                (OperationBrowserOpen, Some(Value::Api(arguments))) => {
                    arguments.authority.as_ref().and_then(|authority| {
                        Some((
                            authority.workspace_id.clone(),
                            authority.pane_id.clone()?,
                            authority.ownership_generation?,
                            authority
                                .target_attachment_id
                                .as_deref()
                                .map(<[u8; 16]>::try_from)
                                .transpose()
                                .ok()?,
                        ))
                    })
                }
                (
                    OperationClipboardReadText
                    | OperationClipboardReadMedia
                    | OperationClipboardWriteText
                    | OperationClipboardWriteMedia
                    | OperationClipboardContentRequestText
                    | OperationClipboardContentRequestMedia,
                    Some(Value::Clipboard(target)),
                ) => target.target_attachment_id.as_slice().try_into().ok().map(
                    |target_attachment| {
                        (
                            Some(target.workspace_id.clone()),
                            target.pane_id.clone(),
                            target.ownership_generation,
                            Some(target_attachment),
                        )
                    },
                ),
                _ => return Ok(None),
            };
        let Some((workspace_id, pane_id, generation, explicit_target)) = requested else {
            return Err((generated::ErrorCode::InvalidArgument, None));
        };
        let mut audit = SensitiveAuditContext {
            principal_ref: principal_reference(&context.authority.principal),
            workspace_id: workspace_id.clone().unwrap_or_default(),
            pane_id: pane_id.clone(),
            ownership_generation: generation,
            target_attachment_id: explicit_target.unwrap_or([0; 16]),
            capability: context.metadata.capability,
        };
        let state = self
            .state
            .lock()
            .map_err(|_| (generated::ErrorCode::Unavailable, Some(audit.clone())))?;
        let ownership = workspace_id
            .as_deref()
            .and_then(|workspace_id| state.target_ownership(workspace_id, &pane_id))
            .or_else(|| {
                workspace_id
                    .is_none()
                    .then(|| state.target_ownership_for_pane(&pane_id))
                    .flatten()
            });
        let Some(ownership) = ownership else {
            return Err((generated::ErrorCode::PermissionDenied, Some(audit)));
        };
        let projected_generation = state
            .pane_state(&pane_id)
            .map(|pane| pane.ownership_generation);
        audit.workspace_id = ownership.workspace_id.clone();
        audit.ownership_generation = ownership.generation;
        audit.target_attachment_id = ownership.active_attachment_id;
        let browser = operation == OperationBrowserOpen;
        if (generation != ownership.generation && projected_generation != Some(generation))
            || explicit_target.is_some_and(|target| target != ownership.active_attachment_id)
            || (!browser && context.authority.attachment_id != ownership.active_attachment_id)
            || context.authority.principal != ownership.principal
            || !ownership.foreground
            || (browser
                && self
                    .require_full_app_effect_target(
                        ownership.active_attachment_id,
                        Capability::BrowserOpen,
                    )
                    .is_err())
        {
            return Err((generated::ErrorCode::PermissionDenied, Some(audit)));
        }
        Ok(Some(audit))
    }

    fn audit(&self, event: RuntimeAudit) {
        let attachment_id = match &event {
            RuntimeAudit::ClientEffectResultIgnored { attachment_id, .. }
            | RuntimeAudit::ServerClientEffect { attachment_id, .. } => Some(*attachment_id),
            _ => None,
        };
        self.audit_for(attachment_id, event);
    }

    fn audit_for(&self, attachment_id: Option<[u8; 16]>, event: RuntimeAudit) {
        if let Ok(mut audit) = self.audit.lock() {
            if audit.len() == MAX_RUNTIME_AUDIT {
                audit.pop_front();
            }
            audit.push_back(RecordedAudit {
                timestamp_unix_millis: self.clock.now_ms(),
                attachment_id,
                event,
            });
        }
    }

    fn prepare_terminal(
        &mut self,
        attachment_id: [u8; 16],
        outcome: BeginOutcome,
    ) -> PrepareRequestOutcome {
        let BeginOutcome::Terminal(response) = outcome else {
            return PrepareRequestOutcome::Pending;
        };
        PrepareRequestOutcome::Delivered(self.enqueue_terminal_deliveries(vec![Delivery {
            attachment_id,
            response: *response,
        }]))
    }

    pub fn commit_request(&mut self, prepared: Box<PreparedRequest>) -> usize {
        let PreparedRequest {
            attachment_id,
            request_id,
            operation,
            context,
            sensitive_audit,
            execution,
        } = *prepared;
        let dispatch = match execution {
            PreparedExecution::Builtin(arguments) => {
                self.builtin_completion(operation, &arguments, &context)
            }
            PreparedExecution::Service(job) => job.wait(),
        };
        let prepared = ScheduledRequest {
            attachment_id,
            request_id,
            operation,
            context,
            sensitive_audit,
        };
        match dispatch {
            Ok(completion) if completion.scheduled.is_some() => {
                let key = completion.scheduled.expect("checked above");
                if key
                    != (OperationKey {
                        attachment_id,
                        request_id,
                    })
                    || !self.operation_pending(key)
                {
                    return self.finish_operation(prepared, Err(generated::ErrorCode::Cancelled));
                }
                self.scheduled_operations.insert(key, prepared);
                0
            }
            completion => self.finish_operation(prepared, completion),
        }
    }

    pub fn operation_pending(&self, key: OperationKey) -> bool {
        self.pending_requests
            .contains_key(&(key.attachment_id, key.request_id))
    }

    pub fn validate_scheduled_operation(
        &self,
        key: OperationKey,
    ) -> Result<(), generated::ErrorCode> {
        let scheduled = self
            .scheduled_operations
            .get(&key)
            .ok_or(generated::ErrorCode::Cancelled)?;
        let pending = self
            .pending_requests
            .get(&(key.attachment_id, key.request_id))
            .ok_or(generated::ErrorCode::Cancelled)?;
        let committed = scheduled.context.commit.is_committed();
        if !committed && pending.cancellation.is_cancelled() {
            return Err(generated::ErrorCode::Cancelled);
        }
        // The deadline governs whether a client-local effect may be committed. After the exact
        // owner can observe it, the response only resolves an already-committed side effect.
        if !committed && self.clock.now_ms() >= scheduled.context.deadline_at_ms {
            return Err(generated::ErrorCode::DeadlineExceeded);
        }
        if !self
            .requests
            .lock()
            .map_err(|_| generated::ErrorCode::Unavailable)?
            .is_active(key.attachment_id, key.request_id)
        {
            return Err(generated::ErrorCode::Cancelled);
        }
        self.attachments
            .authorize_operation(key.attachment_id, scheduled.operation)
            .map_err(lifecycle_error_code)?;
        if let Some(expected) = scheduled.sensitive_audit.as_ref() {
            let ownership = self
                .state
                .lock()
                .map_err(|_| generated::ErrorCode::Unavailable)?
                .target_ownership(&expected.workspace_id, &expected.pane_id)
                .cloned()
                .ok_or(generated::ErrorCode::PermissionDenied)?;
            if ownership.generation != expected.ownership_generation
                || ownership.active_attachment_id != expected.target_attachment_id
                || (scheduled.operation != OperationCode::OperationBrowserOpen
                    && ownership.active_attachment_id != key.attachment_id)
                || ownership.principal != scheduled.context.authority.principal
                || !ownership.foreground
            {
                return Err(generated::ErrorCode::PermissionDenied);
            }
            if scheduled.operation == OperationCode::OperationBrowserOpen {
                self.require_full_app_effect_target(
                    ownership.active_attachment_id,
                    Capability::BrowserOpen,
                )?;
            }
        }
        Ok(())
    }

    pub fn begin_server_client_effect(
        &mut self,
        attachment_id: [u8; 16],
        effect: generated::client_effect::Effect,
        required_capability: Capability,
    ) -> Result<u64, generated::ErrorCode> {
        let (kind, replaceable) =
            server_client_effect_kind(&effect).ok_or(generated::ErrorCode::PermissionDenied)?;
        if !server_client_effect_capability_matches(&effect, required_capability) {
            return Err(generated::ErrorCode::InvalidArgument);
        }
        let attachment = self
            .attachments
            .attachment(&attachment_id)
            .ok_or(generated::ErrorCode::PermissionDenied)?;
        let negotiated = attachment
            .negotiated()
            .ok_or(generated::ErrorCode::PermissionDenied)?;
        if attachment.state != generated::AttachmentState::Active
            || Role::try_from(negotiated.role).ok() != Some(Role::FullApp)
            || !negotiated
                .capabilities
                .contains(&(required_capability as i32))
        {
            return Err(generated::ErrorCode::PermissionDenied);
        }
        let principal = self
            .attachments
            .verified_principal(&attachment_id)
            .ok_or(generated::ErrorCode::PermissionDenied)?;
        let (ownership, projected_generation) = {
            let state = self
                .state
                .lock()
                .map_err(|_| generated::ErrorCode::Unavailable)?;
            let session = state
                .snapshot(Domain::Session)
                .map_err(|_| generated::ErrorCode::Unavailable)?;
            let Some(snapshot::Value::Session(session)) = session.value else {
                return Err(generated::ErrorCode::Unavailable);
            };
            let workspace_id = session
                .focused_workspace_id
                .ok_or(generated::ErrorCode::PermissionDenied)?;
            let panes = state
                .snapshot(Domain::Panes)
                .map_err(|_| generated::ErrorCode::Unavailable)?;
            let Some(snapshot::Value::Panes(panes)) = panes.value else {
                return Err(generated::ErrorCode::Unavailable);
            };
            let pane = panes
                .panes
                .into_iter()
                .find(|pane| pane.focused && pane.workspace_id == workspace_id)
                .ok_or(generated::ErrorCode::PermissionDenied)?;
            let ownership = state
                .target_ownership(&workspace_id, &pane.pane_id)
                .cloned()
                .ok_or(generated::ErrorCode::PermissionDenied)?;
            (ownership, pane.ownership_generation)
        };
        if !ownership.foreground
            || ownership.active_attachment_id != attachment_id
            || ownership.principal != principal
        {
            return Err(generated::ErrorCode::PermissionDenied);
        }
        let expects_clipboard_text = matches!(
            &effect,
            generated::client_effect::Effect::Clipboard(request)
                if required_capability == Capability::ClipboardReadText
                    && request.object_id.is_none()
                    && request.offer.is_none()
        );
        if let generated::client_effect::Effect::BrowserOpen(target) = &effect {
            if target.workspace_id != ownership.workspace_id
                || target.pane_id != ownership.pane_id
                || target.ownership_generation != projected_generation
                || target.target_attachment_id.as_slice() != attachment_id.as_slice()
            {
                return Err(generated::ErrorCode::PermissionDenied);
            }
        }
        let mut effect = effect;
        if let generated::client_effect::Effect::Clipboard(request) = &mut effect {
            request.workspace_id = ownership.workspace_id.clone();
            request.pane_id = ownership.pane_id.clone();
            request.ownership_generation = projected_generation;
            request.target_attachment_id = attachment_id.to_vec();
        }
        if replaceable {
            if let Some(existing) =
                self.pending_server_client_effects
                    .iter()
                    .find_map(|(key, pending)| {
                        (key.attachment_id == attachment_id && pending.kind == kind)
                            .then_some(key.request_id)
                    })
            {
                self.deferred_server_client_effects
                    .insert((attachment_id, kind), (effect, required_capability));
                return Ok(existing);
            }
        }
        if self
            .pending_server_client_effects
            .keys()
            .filter(|key| key.attachment_id == attachment_id)
            .count()
            >= MAX_ACTIVE_REQUESTS
        {
            return Err(generated::ErrorCode::ResourceExhausted);
        }
        let request_id = (0..=u16::MAX)
            .find_map(|_| {
                let candidate = self.next_server_effect_request_id;
                self.next_server_effect_request_id = self
                    .next_server_effect_request_id
                    .checked_add(1)
                    .filter(|next| *next >= SERVER_EFFECT_REQUEST_ID_START)
                    .unwrap_or(SERVER_EFFECT_REQUEST_ID_START);
                let key = OperationKey {
                    attachment_id,
                    request_id: candidate,
                };
                (candidate != 0
                    && !self
                        .attachments
                        .request_ids(attachment_id)
                        .contains(&candidate)
                    && !self
                        .pending_requests
                        .contains_key(&(attachment_id, candidate))
                    && !self.scheduled_operations.contains_key(&key)
                    && !self.pending_client_effects.contains_key(&key)
                    && !self.pending_server_client_effects.contains_key(&key))
                .then_some(candidate)
            })
            .ok_or(generated::ErrorCode::ResourceExhausted)?;
        self.attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(generated::ErrorCode::Cancelled)?
            .enqueue_response_body(
                generated::envelope::Body::ClientEffect(generated::ClientEffect {
                    request_id,
                    initiating_principal: Some(principal.proto()),
                    workspace_id: ownership.workspace_id.clone(),
                    pane_id: ownership.pane_id.clone(),
                    ownership_generation: projected_generation,
                    target_attachment_id: attachment_id.to_vec(),
                    required_capability: required_capability as i32,
                    effect: Some(effect),
                }),
                self.clock.now_ms(),
            )
            .map_err(|error| match error {
                RuntimeError::ResourceExhausted => generated::ErrorCode::ResourceExhausted,
                _ => generated::ErrorCode::Unavailable,
            })?;
        self.pending_server_client_effects.insert(
            OperationKey {
                attachment_id,
                request_id,
            },
            PendingServerClientEffect {
                capability: required_capability,
                kind,
                expects_clipboard_text,
                workspace_id: ownership.workspace_id,
                pane_id: ownership.pane_id,
                ownership_generation: ownership.generation,
                principal,
                deadline_at_ms: self.clock.now_ms() + u64::from(MAX_REQUEST_DEADLINE_MS),
            },
        );
        self.audit(RuntimeAudit::ServerClientEffect {
            attachment_id,
            request_id,
            capability: required_capability,
            completed: false,
        });
        Ok(request_id)
    }

    fn owner_effect_target(
        &self,
        key: OperationKey,
        workspace_id: &str,
        pane_id: &str,
        ownership_generation: u64,
        explicit_target: Option<[u8; 16]>,
    ) -> Result<Option<([u8; 16], u64)>, generated::ErrorCode> {
        self.validate_scheduled_operation(key)?;
        let scheduled = self
            .scheduled_operations
            .get(&key)
            .ok_or(generated::ErrorCode::Cancelled)?;
        if !matches!(
            scheduled.operation,
            OperationCode::OperationBrowserOpen
                | OperationCode::OperationClientWindowTitleSet
                | OperationCode::OperationClientWindowTitleClear
                | OperationCode::OperationNotificationShow
        ) {
            return Err(generated::ErrorCode::PermissionDenied);
        }
        let state = self
            .state
            .lock()
            .map_err(|_| generated::ErrorCode::Unavailable)?;
        let Some(ownership) = state.target_ownership(workspace_id, pane_id) else {
            return Ok(None);
        };
        let projected_generation = state
            .pane_state(pane_id)
            .map(|pane| pane.ownership_generation)
            .ok_or(generated::ErrorCode::PermissionDenied)?;
        if (ownership_generation != ownership.generation
            && ownership_generation != projected_generation)
            || explicit_target.is_some_and(|target| target != ownership.active_attachment_id)
            || ownership.principal != scheduled.context.authority.principal
        {
            return Err(generated::ErrorCode::PermissionDenied);
        }
        if !ownership.foreground {
            return Ok(None);
        }
        self.require_full_app_effect_target(
            ownership.active_attachment_id,
            scheduled.context.metadata.capability,
        )?;
        Ok(Some((ownership.active_attachment_id, projected_generation)))
    }

    fn require_full_app_effect_target(
        &self,
        attachment_id: [u8; 16],
        capability: Capability,
    ) -> Result<(), generated::ErrorCode> {
        let attachment = self
            .attachments
            .attachment(&attachment_id)
            .ok_or(generated::ErrorCode::PermissionDenied)?;
        let negotiated = attachment
            .negotiated()
            .ok_or(generated::ErrorCode::PermissionDenied)?;
        if attachment.state != generated::AttachmentState::Active
            || Role::try_from(negotiated.role).ok() != Some(Role::FullApp)
            || !negotiated.capabilities.contains(&(capability as i32))
        {
            return Err(generated::ErrorCode::PermissionDenied);
        }
        Ok(())
    }

    fn allocate_correlated_effect_request_id(
        &mut self,
        operation_key: OperationKey,
        target: [u8; 16],
    ) -> Result<u64, generated::ErrorCode> {
        let available = |services: &Self, candidate: u64| {
            let target_key = OperationKey {
                attachment_id: target,
                request_id: candidate,
            };
            candidate != 0
                && !services
                    .client_effect_correlations
                    .contains_key(&(target, candidate))
                && !services
                    .pending_server_client_effects
                    .contains_key(&target_key)
                && (target == operation_key.attachment_id && candidate == operation_key.request_id
                    || (!services
                        .attachments
                        .request_ids(target)
                        .contains(&candidate)
                        && !services.pending_requests.contains_key(&(target, candidate))
                        && !services.scheduled_operations.contains_key(&target_key)
                        && !services.pending_client_effects.contains_key(&target_key)))
        };
        if target == operation_key.attachment_id && available(self, operation_key.request_id) {
            return Ok(operation_key.request_id);
        }
        (0..=u16::MAX)
            .find_map(|_| {
                let candidate = self.next_server_effect_request_id;
                self.next_server_effect_request_id = self
                    .next_server_effect_request_id
                    .checked_add(1)
                    .filter(|next| *next >= SERVER_EFFECT_REQUEST_ID_START)
                    .unwrap_or(SERVER_EFFECT_REQUEST_ID_START);
                available(self, candidate).then_some(candidate)
            })
            .ok_or(generated::ErrorCode::ResourceExhausted)
    }

    pub fn pending_client_effect_target(&self, key: OperationKey) -> Option<[u8; 16]> {
        self.pending_client_effects
            .get(&key)
            .map(|pending| pending.target_attachment_id)
    }

    fn begin_event_wait(
        &mut self,
        key: OperationKey,
        domain: Domain,
    ) -> Result<(Snapshot, EventWaitReceiver), generated::ErrorCode> {
        self.validate_scheduled_operation(key)?;
        let scheduled = self
            .scheduled_operations
            .get(&key)
            .ok_or(generated::ErrorCode::Cancelled)?;
        if scheduled.operation != OperationCode::OperationEventsWait
            || domain == Domain::Unspecified
            || !scheduled.context.authority.domains.contains(&domain)
            || self.pending_event_waits.contains_key(&key)
        {
            return Err(generated::ErrorCode::PermissionDenied);
        }
        if self.pending_event_waits.len() >= MAX_ACTIVE_REQUESTS {
            return Err(generated::ErrorCode::ResourceExhausted);
        }
        let snapshot = self
            .state
            .lock()
            .map_err(|_| generated::ErrorCode::Unavailable)?
            .snapshot(domain)
            .map_err(|_| generated::ErrorCode::InvalidArgument)?;
        let queue = Arc::new(EventWaitQueue::default());
        self.pending_event_waits.insert(
            key,
            PendingEventWait {
                domain,
                after_revision: snapshot.revision,
                queue: Arc::clone(&queue),
            },
        );
        Ok((snapshot, EventWaitReceiver(queue)))
    }

    pub fn begin_client_effect(
        &mut self,
        key: OperationKey,
        mut effect: generated::ClientEffect,
        success: ServiceCompletion,
    ) -> Result<(), generated::ErrorCode> {
        self.validate_scheduled_operation(key)?;
        let scheduled = self
            .scheduled_operations
            .get(&key)
            .ok_or(generated::ErrorCode::Cancelled)?;
        let operation = scheduled.operation;
        let commit = scheduled.context.commit.clone();
        let target: [u8; 16] = effect
            .target_attachment_id
            .as_slice()
            .try_into()
            .map_err(|_| generated::ErrorCode::InvalidArgument)?;
        let required = Capability::try_from(effect.required_capability)
            .map_err(|_| generated::ErrorCode::InvalidArgument)?;
        let effect_matches_operation = matches!(
            (operation, effect.effect.as_ref()),
            (
                OperationCode::OperationBrowserOpen,
                Some(generated::client_effect::Effect::BrowserOpen(_))
            ) | (
                OperationCode::OperationClientWindowTitleSet
                    | OperationCode::OperationClientWindowTitleClear,
                Some(generated::client_effect::Effect::WindowTitle(_))
            ) | (
                OperationCode::OperationNotificationShow,
                Some(generated::client_effect::Effect::Notification(_))
            ) | (
                OperationCode::OperationClipboardReadText
                    | OperationCode::OperationClipboardReadMedia
                    | OperationCode::OperationClipboardWriteText
                    | OperationCode::OperationClipboardWriteMedia
                    | OperationCode::OperationClipboardContentRequestText
                    | OperationCode::OperationClipboardContentRequestMedia,
                Some(generated::client_effect::Effect::Clipboard(_))
            )
        );
        let clipboard_valid = match effect.effect.as_ref() {
            Some(generated::client_effect::Effect::Clipboard(request)) => {
                super::operation::valid_clipboard_request(operation, request)
            }
            _ => true,
        };
        let owner_routed = matches!(
            operation,
            OperationCode::OperationBrowserOpen
                | OperationCode::OperationClientWindowTitleSet
                | OperationCode::OperationClientWindowTitleClear
                | OperationCode::OperationNotificationShow
        );
        if required != scheduled.context.metadata.capability
            || !scheduled.context.authority.capabilities.contains(&required)
            || effect.initiating_principal.as_ref()
                != Some(&scheduled.context.authority.principal.proto())
            || !effect_matches_operation
            || !clipboard_valid
            || self.pending_client_effects.contains_key(&key)
            || (!owner_routed
                && (target != key.attachment_id
                    || target != scheduled.context.authority.attachment_id
                    || scheduled.context.authority.role != Role::FullApp))
        {
            return Err(generated::ErrorCode::PermissionDenied);
        }
        if self.pending_client_effects.len() >= MAX_ACTIVE_REQUESTS {
            return Err(generated::ErrorCode::ResourceExhausted);
        }
        let state = self
            .state
            .lock()
            .map_err(|_| generated::ErrorCode::Unavailable)?;
        let ownership = state
            .target_ownership(&effect.workspace_id, &effect.pane_id)
            .ok_or(generated::ErrorCode::PermissionDenied)?;
        let projected_generation = state
            .pane_state(&effect.pane_id)
            .map(|pane| pane.ownership_generation);
        if (ownership.generation != effect.ownership_generation
            && projected_generation != Some(effect.ownership_generation))
            || ownership.active_attachment_id != target
            || ownership.principal != scheduled.context.authority.principal
            || !ownership.foreground
        {
            return Err(generated::ErrorCode::PermissionDenied);
        }
        drop(state);
        self.require_full_app_effect_target(target, required)?;
        let effect_request_id = self.allocate_correlated_effect_request_id(key, target)?;
        effect.request_id = effect_request_id;
        let expected_sender_object_id = match (operation, effect.effect.as_ref()) {
            (
                OperationCode::OperationClipboardContentRequestMedia,
                Some(generated::client_effect::Effect::Clipboard(request)),
            ) => request.object_id.clone().or_else(|| {
                request
                    .offer
                    .as_ref()
                    .map(|offer| offer.object_id.clone())
                    .filter(|id| !id.is_empty())
            }),
            _ => None,
        };
        self.attachment_runtime
            .get_mut(&target)
            .ok_or(generated::ErrorCode::Cancelled)?
            .enqueue_response_body(
                generated::envelope::Body::ClientEffect(effect),
                self.clock.now_ms(),
            )
            .map_err(|error| match error {
                RuntimeError::ResourceExhausted => generated::ErrorCode::ResourceExhausted,
                _ => generated::ErrorCode::Unavailable,
            })?;
        // Enqueue is the client-effect commit fence: once the exact owner can observe the effect,
        // later cancellation cannot report that the operation never happened.
        commit.commit()?;
        self.pending_client_effects.insert(
            key,
            PendingClientEffect {
                success,
                operation,
                capability: required,
                target_attachment_id: target,
                effect_request_id,
                expected_sender_object_id,
            },
        );
        self.client_effect_correlations
            .insert((target, effect_request_id), key);
        Ok(())
    }

    pub fn complete_client_effect(
        &mut self,
        attachment_id: [u8; 16],
        result: generated::ClientEffectResult,
    ) -> usize {
        let key = OperationKey {
            attachment_id,
            request_id: result.request_id,
        };
        if let Some(pending) = self.pending_server_client_effects.get(&key) {
            let clipboard_text = match result.outcome.as_ref() {
                Some(generated::client_effect_result::Outcome::ClipboardOffer(offer))
                    if pending.expects_clipboard_text
                        && clipboard_result_valid(
                            OperationCode::OperationClipboardReadText,
                            pending.capability,
                            offer,
                        ) =>
                {
                    offer.text.clone()
                }
                _ => None,
            };
            let outcome_valid = if pending.expects_clipboard_text {
                clipboard_text.is_some()
                    || matches!(
                        result.outcome.as_ref(),
                        Some(generated::client_effect_result::Outcome::Error(error))
                            if error.detail.len() <= MAX_CLIENT_EFFECT_ERROR_DETAIL_BYTES
                                && generated::ErrorCode::try_from(error.code)
                                    .is_ok_and(|code| code != generated::ErrorCode::Unspecified)
                    )
            } else {
                match result.outcome.as_ref() {
                    Some(generated::client_effect_result::Outcome::Success(_)) => true,
                    Some(generated::client_effect_result::Outcome::Error(error)) => {
                        error.detail.len() <= MAX_CLIENT_EFFECT_ERROR_DETAIL_BYTES
                            && generated::ErrorCode::try_from(error.code)
                                .is_ok_and(|code| code != generated::ErrorCode::Unspecified)
                    }
                    _ => false,
                }
            };
            if !outcome_valid || !self.server_client_effect_is_current(key, pending) {
                self.audit(RuntimeAudit::ClientEffectResultIgnored {
                    attachment_id,
                    request_id: result.request_id,
                });
                return 0;
            }
            let pending = self
                .pending_server_client_effects
                .remove(&key)
                .expect("server effect was present");
            if let Some(text) = clipboard_text {
                if self.completed_server_clipboard_text.len() == MAX_ACTIVE_REQUESTS {
                    self.completed_server_clipboard_text.pop_front();
                }
                self.completed_server_clipboard_text
                    .push_back(ServerClipboardTextCompletion {
                        attachment_id,
                        text,
                    });
            }
            self.audit(RuntimeAudit::ServerClientEffect {
                attachment_id,
                request_id: result.request_id,
                capability: pending.capability,
                completed: true,
            });
            if let Some((effect, capability)) = self
                .deferred_server_client_effects
                .remove(&(attachment_id, pending.kind))
            {
                let _ = self.begin_server_client_effect(attachment_id, effect, capability);
            }
            return 1;
        }
        let Some(operation_key) = self
            .client_effect_correlations
            .get(&(attachment_id, result.request_id))
            .copied()
        else {
            self.audit(RuntimeAudit::ClientEffectResultIgnored {
                attachment_id,
                request_id: result.request_id,
            });
            return 0;
        };
        let Some(pending) = self.pending_client_effects.get(&operation_key) else {
            self.client_effect_correlations
                .remove(&(attachment_id, result.request_id));
            self.audit(RuntimeAudit::ClientEffectResultIgnored {
                attachment_id,
                request_id: result.request_id,
            });
            return 0;
        };
        let pending = PendingClientEffect {
            success: pending.success.clone(),
            operation: pending.operation,
            capability: pending.capability,
            target_attachment_id: pending.target_attachment_id,
            effect_request_id: pending.effect_request_id,
            expected_sender_object_id: pending.expected_sender_object_id.clone(),
        };
        if self.validate_scheduled_operation(operation_key).is_err() {
            self.audit(RuntimeAudit::ClientEffectResultIgnored {
                attachment_id,
                request_id: result.request_id,
            });
            self.release_pending(operation_key.attachment_id, operation_key.request_id);
            return 0;
        }
        let completion = match result.outcome {
            Some(generated::client_effect_result::Outcome::Success(_))
                if matches!(
                    pending.operation,
                    OperationCode::OperationClipboardWriteText
                        | OperationCode::OperationClipboardWriteMedia
                        | OperationCode::OperationBrowserOpen
                        | OperationCode::OperationClientWindowTitleSet
                        | OperationCode::OperationClientWindowTitleClear
                        | OperationCode::OperationNotificationShow
                ) =>
            {
                Ok(pending.success)
            }
            Some(generated::client_effect_result::Outcome::ClipboardOffer(mut offer))
                if clipboard_result_valid(pending.operation, pending.capability, &offer) =>
            {
                if pending.operation == OperationCode::OperationClipboardContentRequestMedia {
                    let mapped = pending
                        .expected_sender_object_id
                        .as_ref()
                        .and_then(|sender| {
                            self.finalized_clipboard_objects
                                .remove(&(attachment_id, sender.clone()))
                        });
                    let Some(mapped) = mapped else {
                        return self
                            .complete_operation(key, Err(generated::ErrorCode::InvalidArgument));
                    };
                    if pending.expected_sender_object_id.as_deref()
                        != Some(offer.object_id.as_str())
                        || !mapped.correlated
                        || mapped.media_type != offer.media_type
                        || mapped.declared_size != offer.declared_size
                        || mapped.sha256 != offer.sha256
                    {
                        let _ = self
                            .stream_storage
                            .delete_finalized(&mapped.receiver_object_id);
                        return self
                            .complete_operation(key, Err(generated::ErrorCode::InvalidArgument));
                    }
                    offer.object_id = mapped.receiver_object_id;
                }
                let mut success = pending.success;
                success.result.value =
                    Some(generated::operation_result::Value::ClipboardOffer(offer));
                Ok(success)
            }
            Some(generated::client_effect_result::Outcome::Error(error))
                if error.detail.len() <= MAX_CLIENT_EFFECT_ERROR_DETAIL_BYTES =>
            {
                Err(generated::ErrorCode::try_from(error.code)
                    .ok()
                    .filter(|code| *code != generated::ErrorCode::Unspecified)
                    .unwrap_or(generated::ErrorCode::Internal))
            }
            _ => Err(generated::ErrorCode::InvalidArgument),
        };
        self.complete_operation(operation_key, completion)
    }

    fn server_client_effect_is_current(
        &self,
        key: OperationKey,
        pending: &PendingServerClientEffect,
    ) -> bool {
        if self.clock.now_ms() >= pending.deadline_at_ms {
            return false;
        }
        let Some(attachment) = self.attachments.attachment(&key.attachment_id) else {
            return false;
        };
        let Some(negotiated) = attachment.negotiated() else {
            return false;
        };
        if attachment.state != generated::AttachmentState::Active
            || Role::try_from(negotiated.role).ok() != Some(Role::FullApp)
            || !negotiated
                .capabilities
                .contains(&(pending.capability as i32))
        {
            return false;
        }
        self.state.lock().is_ok_and(|state| {
            state
                .target_ownership(&pending.workspace_id, &pending.pane_id)
                .is_some_and(|ownership| {
                    ownership.foreground
                        && ownership.generation == pending.ownership_generation
                        && ownership.active_attachment_id == key.attachment_id
                        && ownership.principal == pending.principal
                })
        })
    }

    fn retain_valid_client_effects(&mut self) {
        let invalid = self
            .pending_client_effects
            .keys()
            .filter_map(|key| {
                self.validate_scheduled_operation(*key)
                    .is_err()
                    .then_some(*key)
            })
            .collect::<Vec<_>>();
        for key in invalid {
            self.complete_operation(key, Err(generated::ErrorCode::PermissionDenied));
        }
    }

    fn retain_valid_server_client_effects(&mut self) {
        let invalid = self
            .pending_server_client_effects
            .iter()
            .filter_map(|(key, pending)| {
                (!self.server_client_effect_is_current(*key, pending)).then_some(*key)
            })
            .collect::<Vec<_>>();
        for key in invalid {
            if let Some(pending) = self.pending_server_client_effects.remove(&key) {
                self.deferred_server_client_effects
                    .remove(&(key.attachment_id, pending.kind));
            }
        }
    }

    pub fn complete_operation(&mut self, key: OperationKey, completion: ServiceResult) -> usize {
        if let Some(pending) = self.pending_client_effects.remove(&key) {
            self.client_effect_correlations
                .remove(&(pending.target_attachment_id, pending.effect_request_id));
            if let Some(sender) = pending.expected_sender_object_id {
                if let Some(object) = self
                    .finalized_clipboard_objects
                    .remove(&(key.attachment_id, sender))
                {
                    let _ = self
                        .stream_storage
                        .delete_finalized(&object.receiver_object_id);
                }
            }
        }
        let Some(prepared) = self.scheduled_operations.remove(&key) else {
            return 0;
        };
        self.finish_operation(prepared, completion)
    }

    fn finish_operation(&mut self, prepared: ScheduledRequest, completion: ServiceResult) -> usize {
        if !self
            .pending_requests
            .contains_key(&(prepared.attachment_id, prepared.request_id))
        {
            if let Ok(mut requests) = self.requests.lock() {
                requests.audit_late_handler(prepared.attachment_id, prepared.request_id);
            }
            return 0;
        }
        let deliveries = match completion {
            Ok(completion) => {
                if let Some(error) = completion.error {
                    self.fail_request_with_detail(
                        prepared.attachment_id,
                        prepared.request_id,
                        error,
                    )
                } else {
                    let Some(meta) = metadata(prepared.operation) else {
                        self.release_pending(prepared.attachment_id, prepared.request_id);
                        return 0;
                    };
                    if !validate_result(meta, &completion.result) {
                        self.fail_request(
                            prepared.attachment_id,
                            prepared.request_id,
                            generated::ErrorCode::Internal,
                        )
                    } else {
                        match self.commit_completion(
                            &prepared.context,
                            completion.mutation,
                            completion.owner_reconciled,
                        ) {
                            Ok(()) => {
                                if let Some(context) = prepared.sensitive_audit.clone() {
                                    self.audit_for(
                                        Some(prepared.attachment_id),
                                        RuntimeAudit::SensitiveEffect {
                                            request_id: prepared.request_id,
                                            operation: prepared.operation,
                                            context,
                                            outcome: SensitiveAuditOutcome::Succeeded,
                                        },
                                    );
                                }
                                self.finish_request(
                                    prepared.attachment_id,
                                    prepared.request_id,
                                    completion.result,
                                )
                            }
                            Err(HandlerFailure(code)) => {
                                self.fail_request(prepared.attachment_id, prepared.request_id, code)
                            }
                        }
                    }
                }
            }
            Err(code) => self.fail_request(prepared.attachment_id, prepared.request_id, code),
        };
        self.release_pending(prepared.attachment_id, prepared.request_id);
        self.enqueue_terminal_deliveries(deliveries)
    }

    fn fail_request_with_detail(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
        error: generated::Error,
    ) -> Vec<Delivery> {
        let deliveries = self
            .requests
            .lock()
            .map(|mut requests| requests.fail_with_detail(attachment_id, request_id, error))
            .unwrap_or_default();
        self.release_deliveries(&deliveries);
        deliveries
    }

    fn commit_completion(
        &mut self,
        context: &RequestContext,
        mutation: Option<RuntimeMutation>,
        owner_reconciled: bool,
    ) -> Result<(), HandlerFailure> {
        validate_mutation_policy(context.metadata, mutation.as_ref(), owner_reconciled)?;
        let mut outcome = None;
        if let Some(mutation) = mutation {
            // Commit and cancellation serialize on this one RequestEngine lock.
            let mut requests = self
                .requests
                .lock()
                .map_err(|_| HandlerFailure(generated::ErrorCode::Unavailable))?;
            let already_committed =
                requests.is_committed(context.authority.attachment_id, context.request_id);
            let mut state = self
                .state
                .lock()
                .map_err(|_| HandlerFailure(generated::ErrorCode::Unavailable))?;
            let mut next = state.clone();
            let fresh = fresh_instance_id(
                next.server_instance_id(),
                context.authority.attachment_id,
                context.request_id,
            );
            outcome = Some(
                next.publish(mutation.domain, mutation.value, mutation.change, fresh)
                    .map_err(|_| HandlerFailure(generated::ErrorCode::Internal))?,
            );
            if !already_committed
                && !requests.mark_committed(context.authority.attachment_id, context.request_id)
            {
                return Err(HandlerFailure(generated::ErrorCode::Cancelled));
            }
            *state = next;
        } else if !context.commit.is_committed() {
            context.commit.commit().map_err(HandlerFailure)?;
        }
        if let Some(outcome) = outcome {
            self.fanout_publish(&outcome)
                .map_err(|_| HandlerFailure(generated::ErrorCode::Unavailable))?;
        }
        Ok(())
    }

    fn builtin_completion(
        &self,
        operation: OperationCode,
        arguments: &generated::OperationArguments,
        context: &RequestContext,
    ) -> ServiceResult {
        let meta = metadata(operation).ok_or(generated::ErrorCode::UnsupportedOperation)?;
        let snapshot = self
            .state
            .lock()
            .map_err(|_| generated::ErrorCode::Unavailable)?
            .snapshot(meta.domain)
            .map_err(|_| generated::ErrorCode::Internal)?;
        if meta.capability == Capability::RuntimeQuery {
            return query_completion(self, meta, arguments, context, snapshot);
        }
        mutation_completion(operation, meta, arguments, context, snapshot)
    }

    pub fn handle_request(&mut self, attachment_id: [u8; 16], request: Request) -> RequestDispatch {
        let queued = match self.prepare_request(attachment_id, request) {
            PrepareRequestOutcome::Execute(prepared) => self.commit_request(prepared),
            PrepareRequestOutcome::Delivered(queued) => queued,
            PrepareRequestOutcome::Pending => return RequestDispatch::Pending,
        };
        if queued > 0 {
            RequestDispatch::Queued {
                terminal_count: queued,
            }
        } else if self.attachment_runtime.contains_key(&attachment_id) {
            RequestDispatch::Pending
        } else {
            RequestDispatch::AttachmentClosed
        }
    }

    fn release_pending(&mut self, attachment_id: [u8; 16], request_id: u64) {
        let key = OperationKey {
            attachment_id,
            request_id,
        };
        if let Some(wait) = self.pending_event_waits.remove(&key) {
            let error = self
                .pending_requests
                .get(&(attachment_id, request_id))
                .is_some_and(|pending| pending.cancellation.is_cancelled())
                .then_some(generated::ErrorCode::Cancelled)
                .unwrap_or(generated::ErrorCode::Unavailable);
            wait.queue.close(error);
        }
        if let Some(pending) = self.pending_client_effects.remove(&key) {
            self.client_effect_correlations
                .remove(&(pending.target_attachment_id, pending.effect_request_id));
            if let Some(sender) = pending.expected_sender_object_id {
                if let Some(object) = self
                    .finalized_clipboard_objects
                    .remove(&(attachment_id, sender))
                {
                    let _ = self
                        .stream_storage
                        .delete_finalized(&object.receiver_object_id);
                }
            }
        }
        self.scheduled_operations.remove(&key);
        let Some(pending) = self.pending_requests.remove(&(attachment_id, request_id)) else {
            return;
        };
        self.release_inbound(attachment_id, pending.inbound_bytes)
            .ok();
        if let Some(object_id) = pending.staged_object {
            self.release_staged_object(attachment_id, &object_id).ok();
        }
    }

    fn detach_pending_accounting(&mut self, key: ([u8; 16], u64)) {
        let Some(pending) = self.pending_requests.get_mut(&key) else {
            return;
        };
        let inbound_bytes = std::mem::take(&mut pending.inbound_bytes);
        let staged_object = pending.staged_object.take();
        self.release_inbound(key.0, inbound_bytes).ok();
        if let Some(object_id) = staged_object {
            self.release_staged_object(key.0, &object_id).ok();
        }
    }

    fn enqueue_terminal_deliveries(&mut self, deliveries: Vec<Delivery>) -> usize {
        self.enqueue_terminal_deliveries_inner(deliveries, true)
    }

    fn enqueue_terminal_deliveries_inner(
        &mut self,
        deliveries: Vec<Delivery>,
        release_ownership: bool,
    ) -> usize {
        if release_ownership {
            self.release_deliveries(&deliveries);
        }
        let now_ms = self.clock.now_ms();
        let mut queued = BTreeMap::<[u8; 16], usize>::new();
        let mut hard_close = BTreeSet::new();
        for delivery in deliveries {
            let Some(runtime) = self.attachment_runtime.get_mut(&delivery.attachment_id) else {
                continue;
            };
            let reserved = terminal_reserved(&delivery.response);
            if runtime
                .enqueue_terminal(delivery.response, reserved, now_ms)
                .is_ok()
            {
                *queued.entry(delivery.attachment_id).or_default() += 1;
            } else {
                hard_close.insert(delivery.attachment_id);
            }
        }
        for attachment_id in hard_close {
            queued.remove(&attachment_id);
            self.hard_close_without_drain(attachment_id);
        }
        queued.values().sum()
    }

    fn quiesce_for_reconnect_drain(&mut self, attachment_id: [u8; 16]) -> Result<(), RuntimeError> {
        let runtime = self
            .attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?;
        runtime.scheduler.remove_class(QueueClass::ResponseState);
        runtime.scheduler.remove_class(QueueClass::Stream);
        runtime.scheduler.remove_class(QueueClass::Presentation);
        runtime.presentation.require_baseline();
        self.pending_stream_terminals.remove(&attachment_id);
        self.abort_attachment_streams(attachment_id, generated::ErrorCode::Cancelled);
        self.release_inactive_graphics(attachment_id);
        self.ready_graphics
            .retain(|(candidate, _)| *candidate != attachment_id);
        self.attachment_runtime
            .get_mut(&attachment_id)
            .ok_or(RuntimeError::NotFound)?
            .scheduler
            .remove_class(QueueClass::ResponseState);
        Ok(())
    }

    fn abort_attachment_streams(&mut self, attachment_id: [u8; 16], code: generated::ErrorCode) {
        let stream_releases = self
            .attachments
            .streams_mut(attachment_id)
            .map(|streams| streams.abort_all(code))
            .unwrap_or_default();
        for (_, release) in stream_releases {
            self.apply_stream_release(attachment_id, &release);
        }
    }

    fn hard_close_without_drain(&mut self, attachment_id: [u8; 16]) {
        self.cleanup_attempts
            .retain(|(candidate, _), _| *candidate != attachment_id);
        self.cleanup_deliveries
            .retain(|(candidate, _), _| *candidate != attachment_id);
        let pending = self
            .pending_requests
            .keys()
            .filter(|(candidate, _)| *candidate == attachment_id)
            .copied()
            .collect::<Vec<_>>();
        for key in &pending {
            if let Some(request) = self.pending_requests.get(key) {
                request.cancellation.cancel();
            }
        }
        if let Ok(mut requests) = self.requests.lock() {
            requests.disconnect(attachment_id);
        }
        self.abort_attachment_streams(attachment_id, generated::ErrorCode::Unavailable);
        self.attachments
            .close_at(attachment_id, self.clock.now_ms());
        for (_, request_id) in pending {
            self.release_pending(attachment_id, request_id);
        }
        let targeted = self
            .pending_client_effects
            .iter()
            .filter_map(|(key, pending)| {
                (pending.target_attachment_id == attachment_id).then_some(*key)
            })
            .collect::<Vec<_>>();
        for key in targeted {
            self.complete_operation(key, Err(generated::ErrorCode::Unavailable));
        }
        self.remove_attachment_runtime_index(attachment_id);
    }

    fn remove_attachment_runtime_index(&mut self, attachment_id: [u8; 16]) {
        self.release_inactive_graphics(attachment_id);
        self.ready_graphics
            .retain(|(candidate, _)| *candidate != attachment_id);
        let targeted = self
            .pending_client_effects
            .iter()
            .filter_map(|(key, pending)| {
                (key.attachment_id == attachment_id
                    || pending.target_attachment_id == attachment_id)
                    .then_some(*key)
            })
            .collect::<Vec<_>>();
        for key in targeted {
            self.complete_operation(key, Err(generated::ErrorCode::Unavailable));
        }
        self.pending_server_client_effects
            .retain(|key, _| key.attachment_id != attachment_id);
        self.deferred_server_client_effects
            .retain(|(candidate, _), _| *candidate != attachment_id);
        self.pending_clipboard_blobs
            .retain(|(candidate, _), _| *candidate != attachment_id);
        self.pending_artifacts
            .retain(|(candidate, _), _| *candidate != attachment_id);
        let finalized_artifacts = self
            .finalized_artifacts
            .iter()
            .filter(|(_, entry)| entry.metadata.attachment_id == attachment_id)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for object_id in finalized_artifacts {
            self.finalized_artifacts.remove(&object_id);
            let _ = self.stream_storage.delete_finalized(&object_id);
        }
        let finalized = self
            .finalized_clipboard_objects
            .iter()
            .filter(|((candidate, _), _)| *candidate == attachment_id)
            .map(|(_, object)| object.receiver_object_id.clone())
            .collect::<Vec<_>>();
        self.finalized_clipboard_objects
            .retain(|(candidate, _), _| *candidate != attachment_id);
        self.finalized_clipboard_pastes
            .retain(|paste| paste.attachment_id != attachment_id);
        for object_id in finalized {
            let _ = self.stream_storage.delete_finalized(&object_id);
        }
        let pending = self
            .pending_stream_terminals
            .remove(&attachment_id)
            .unwrap_or_default();
        for terminal in pending {
            if let Some(release) = terminal
                .release
                .as_ref()
                .filter(|release| release.finalized)
            {
                self.apply_stream_release(attachment_id, release);
            }
        }
        if let Some(runtime) = self.attachment_runtime.remove(&attachment_id) {
            let mut released_bytes = 0u64;
            let mut released_objects = 0usize;
            for (object_id, bytes) in &runtime.staged_objects {
                if self.stream_storage.abort(object_id).is_ok() {
                    released_bytes = released_bytes.saturating_add(*bytes);
                    released_objects += 1;
                } else {
                    self.quarantined_staged.insert(object_id.clone(), *bytes);
                }
            }
            self.aggregate_inbound_bytes = self
                .aggregate_inbound_bytes
                .saturating_sub(runtime.inbound_bytes);
            self.aggregate_staged_bytes =
                self.aggregate_staged_bytes.saturating_sub(released_bytes);
            self.aggregate_staged_objects = self
                .aggregate_staged_objects
                .saturating_sub(released_objects);
        }
    }
}

fn unix_time_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn target_os() -> generated::TargetOs {
    #[cfg(target_os = "linux")]
    return generated::TargetOs::Linux;
    #[cfg(target_os = "macos")]
    return generated::TargetOs::Macos;
    #[cfg(target_os = "windows")]
    return generated::TargetOs::Windows;
    #[allow(unreachable_code)]
    generated::TargetOs::Unspecified
}

fn target_arch() -> generated::TargetArch {
    #[cfg(target_arch = "x86_64")]
    return generated::TargetArch::X8664;
    #[cfg(target_arch = "aarch64")]
    return generated::TargetArch::Aarch64;
    #[allow(unreachable_code)]
    generated::TargetArch::Unspecified
}

fn terminal_reserved(response: &Response) -> bool {
    matches!(
        response.outcome,
        Some(generated::response::Outcome::Error(_))
    )
}

fn validate_mutation_policy(
    metadata: &'static OperationMetadata,
    mutation: Option<&RuntimeMutation>,
    owner_reconciled: bool,
) -> Result<(), HandlerFailure> {
    if owner_reconciled {
        if metadata.mutation != MutationPolicy::Required
            || metadata.commit != CommitSemantics::StateOrSnapshotFence
            || mutation.is_some()
        {
            return Err(HandlerFailure(generated::ErrorCode::Internal));
        }
        return Ok(());
    }
    match (metadata.mutation, mutation) {
        (MutationPolicy::Required, None) | (MutationPolicy::Forbidden, Some(_)) => {
            return Err(HandlerFailure(generated::ErrorCode::Internal));
        }
        (MutationPolicy::Forbidden, None) | (MutationPolicy::Optional, None) => return Ok(()),
        (MutationPolicy::Required | MutationPolicy::Optional, Some(mutation)) => {
            if metadata.commit != CommitSemantics::StateOrSnapshotFence
                || mutation.domain != metadata.domain
                || !snapshot_matches(metadata.domain, Some(&mutation.value))
                || !delta_matches(metadata.domain, Some(&mutation.change))
            {
                return Err(HandlerFailure(generated::ErrorCode::Internal));
            }
        }
    }
    Ok(())
}

fn principal_reference(principal: &VerifiedPrincipal) -> [u8; 32] {
    Sha256::digest(principal.proto().encode_to_vec()).into()
}

fn staged_object_reservation(operation: OperationCode, request: &Request) -> Option<(String, u64)> {
    if !matches!(
        operation,
        OperationCode::OperationClipboardWriteText
            | OperationCode::OperationClipboardWriteMedia
            | OperationCode::OperationClipboardContentRequestText
            | OperationCode::OperationClipboardContentRequestMedia
    ) {
        return None;
    }
    let generated::operation_arguments::Value::Clipboard(clipboard) =
        request.arguments.as_ref()?.value.as_ref()?
    else {
        return None;
    };
    let offer = clipboard.offer.as_ref()?;
    Some((offer.object_id.clone(), offer.declared_size))
}

fn query_completion<C: Clock>(
    services: &RuntimeServices<C>,
    meta: &OperationMetadata,
    arguments: &generated::OperationArguments,
    context: &RequestContext,
    snapshot: Snapshot,
) -> ServiceResult {
    use generated::operation_result::Value as ResultValue;
    use generated::snapshot::Value as SnapshotValue;

    let selector = selector_from_arguments(arguments);
    let value = match (meta.result, snapshot.value) {
        (ResultKind::Empty, _) => ResultValue::Empty(generated::EmptyResult {}),
        (ResultKind::Session, Some(SnapshotValue::Session(value))) => ResultValue::Session(value),
        (ResultKind::Workspace, Some(SnapshotValue::Workspaces(value))) => {
            ResultValue::Workspace(select_string_id(
                &value.workspaces,
                selector.and_then(|value| value.workspace_id.as_deref()),
                |value| value.workspace_id.as_str(),
            )?)
        }
        (ResultKind::Worktree, Some(SnapshotValue::Workspaces(value))) => {
            ResultValue::Worktree(select_string_id(
                &value.worktrees,
                selector.and_then(|value| value.worktree_id.as_deref()),
                |value| value.worktree_id.as_str(),
            )?)
        }
        (ResultKind::Tab, Some(SnapshotValue::Tabs(value))) => ResultValue::Tab(select_string_id(
            &value.tabs,
            selector.and_then(|value| value.tab_id.as_deref()),
            |value| value.tab_id.as_str(),
        )?),
        (ResultKind::Pane, Some(SnapshotValue::Panes(value))) => {
            ResultValue::Pane(select_string_id(
                &value.panes,
                selector.and_then(|value| value.pane_id.as_deref()),
                |value| value.pane_id.as_str(),
            )?)
        }
        (ResultKind::Agent, Some(SnapshotValue::Agents(value))) => {
            let id = arguments.value.as_ref().and_then(|value| match value {
                generated::operation_arguments::Value::Agent(value) => value.agent_id.as_deref(),
                _ => None,
            });
            ResultValue::Agent(select_string_id(&value.agents, id, |value| {
                value.agent_id.as_str()
            })?)
        }
        (ResultKind::Plugin, Some(SnapshotValue::Plugins(value))) => {
            ResultValue::Plugin(select_string_id(
                &value.plugins,
                selector.and_then(|value| value.plugin_id.as_deref()),
                |value| value.plugin_id.as_str(),
            )?)
        }
        (ResultKind::PortCatalog, Some(SnapshotValue::PortCatalog(value))) => {
            ResultValue::PortCatalog(value)
        }
        (ResultKind::LinkPeers, Some(SnapshotValue::PeerCatalog(value))) => {
            ResultValue::LinkPeers(value)
        }
        (ResultKind::LinkCapabilities, _) => {
            ResultValue::LinkCapabilities(generated::CapabilityCatalog {
                supported: services.available_capabilities(),
                granted: context
                    .authority
                    .capabilities
                    .iter()
                    .map(|value| *value as i32)
                    .collect(),
                role: context.authority.role as i32,
            })
        }
        (ResultKind::LinkDomains, _) => {
            let state = services
                .state
                .lock()
                .map_err(|_| generated::ErrorCode::Unavailable)?;
            let domains = DOMAINS
                .into_iter()
                .map(|domain| {
                    Ok(generated::LinkDomainStatus {
                        domain: domain as i32,
                        revision: state
                            .revision(domain)
                            .map_err(|_| generated::ErrorCode::Internal)?,
                        subscriber_count: services
                            .attachment_runtime
                            .values()
                            .filter(|runtime| runtime.subscription_cursors.contains_key(&domain))
                            .count() as u32,
                    })
                })
                .collect::<Result<Vec<_>, generated::ErrorCode>>()?;
            ResultValue::LinkDomains(generated::LinkDomainCatalog { domains })
        }
        (ResultKind::LinkStreams, _) => {
            let streams = services
                .attachments
                .streams(context.authority.attachment_id)
                .map_err(lifecycle_error_code)?;
            let streams = streams
                .active_ids()
                .into_iter()
                .filter_map(|stream_id| {
                    let record = streams.record(stream_id)?;
                    let (granted_bytes, sent_bytes, _) = record.counters(StreamPeer::Local);
                    let (_, _, received_bytes) = record.counters(StreamPeer::Remote);
                    Some(generated::LinkStreamStatus {
                        stream_id,
                        state: record.state as i32,
                        bytes_sent: sent_bytes,
                        bytes_received: received_bytes,
                        credit_available: granted_bytes.saturating_sub(sent_bytes),
                    })
                })
                .collect();
            ResultValue::LinkStreams(generated::LinkStreamCatalog { streams })
        }
        (ResultKind::LinkInspection, _) => {
            let state = services
                .state
                .lock()
                .map_err(|_| generated::ErrorCode::Unavailable)?;
            let session_id = match state
                .snapshot(Domain::Session)
                .map_err(|_| generated::ErrorCode::Internal)?
                .value
            {
                Some(SnapshotValue::Session(session)) => session.session_id,
                _ => return Err(generated::ErrorCode::Internal),
            };
            let limits = services
                .attachments
                .attachment(&context.authority.attachment_id)
                .and_then(|attachment| attachment.negotiated())
                .map(|negotiated| negotiated.limits)
                .ok_or(generated::ErrorCode::Unavailable)?;
            ResultValue::LinkInspection(generated::LinkInspection {
                server_instance_id: state.server_instance_id().to_vec(),
                process_epoch: services.attachments.process_epoch().to_vec(),
                session_id,
                limits: Some(limits),
                attachment_count: services.attachment_runtime.len() as u32,
                aggregate_inbound_bytes: services.aggregate_inbound_bytes as u64,
                aggregate_staged_bytes: services.aggregate_staged_bytes,
            })
        }
        (ResultKind::LinkEvents, _) => {
            let audit = services
                .audit
                .lock()
                .map_err(|_| generated::ErrorCode::Unavailable)?;
            let events = audit.iter().map(observability_event).collect();
            ResultValue::LinkEvents(generated::ObservabilityCatalog { events })
        }
        (ResultKind::LinkDoctor, _) => {
            let state = services
                .state
                .lock()
                .map_err(|_| generated::ErrorCode::Unavailable)?;
            let mut checks = vec![
                format!("domains:{}", DOMAINS.len()),
                format!("attachments:{}", services.attachment_runtime.len()),
                format!("pending_requests:{}", services.pending_requests.len()),
            ];
            let mut failures = Vec::new();
            let mut fail = |code: generated::ErrorCode, detail: &'static str| {
                failures.push(generated::Error {
                    code: code as i32,
                    detail: detail.into(),
                });
            };
            for domain in DOMAINS {
                if !state.revision(domain).is_ok_and(|revision| revision > 0) {
                    fail(
                        generated::ErrorCode::FailedPrecondition,
                        "domain revision invalid",
                    );
                }
            }
            let update_status = match state.snapshot(Domain::UpdateStatus) {
                Ok(Snapshot {
                    value: Some(SnapshotValue::UpdateStatus(status)),
                    ..
                }) => Some(status),
                _ => {
                    fail(
                        generated::ErrorCode::FailedPrecondition,
                        "update status unavailable",
                    );
                    None
                }
            };
            drop(state);

            let manager_ids = services.attachments.diagnostic_attachment_ids();
            let runtime_ids: BTreeSet<_> = services.attachment_runtime.keys().copied().collect();
            for attachment_id in &manager_ids {
                if !runtime_ids.contains(attachment_id)
                    && services
                        .attachments
                        .attachment(attachment_id)
                        .is_some_and(|attachment| {
                            attachment.state != generated::AttachmentState::Provisional
                        })
                {
                    fail(
                        generated::ErrorCode::FailedPrecondition,
                        "attachment manager record missing runtime",
                    );
                }
            }
            let now_ms = services.clock.now_ms();
            let (nonce_count, expired_nonce_count) = services
                .attachments
                .reconnect_nonce_counts(now_ms)
                .map_err(lifecycle_error_code)?;
            if nonce_count > MAX_RECONNECT_NONCES {
                fail(
                    generated::ErrorCode::ResourceExhausted,
                    "reconnect nonce bound exceeded",
                );
            }
            if expired_nonce_count > 0 {
                fail(
                    generated::ErrorCode::FailedPrecondition,
                    "expired reconnect nonce retained",
                );
            }
            let pending_cleanup_count = services.attachments.pending_cleanup_count();
            if pending_cleanup_count > 0 {
                fail(
                    generated::ErrorCode::Unavailable,
                    "attachment cleanup pending",
                );
            }
            let forced_cleanup_count = services.attachments.forced_cleanup().len();
            if forced_cleanup_count > 0 {
                fail(generated::ErrorCode::Internal, "attachment cleanup forced");
            }

            let mut inbound_sum = 0usize;
            let mut staged_bytes_sum = 0u64;
            let mut staged_objects_sum = services.quarantined_staged.len();
            let mut active = 0usize;
            let mut draining = 0usize;
            let provisional = manager_ids
                .iter()
                .filter(|id| {
                    services
                        .attachments
                        .attachment(id)
                        .is_some_and(|attachment| {
                            attachment.state == generated::AttachmentState::Provisional
                        })
                })
                .count();
            if provisional > nonce_count.saturating_sub(expired_nonce_count) {
                fail(
                    generated::ErrorCode::FailedPrecondition,
                    "provisional attachment missing reconnect authority",
                );
            }
            for (attachment_id, runtime) in &services.attachment_runtime {
                let Some(attachment) = services.attachments.attachment(attachment_id) else {
                    fail(
                        generated::ErrorCode::FailedPrecondition,
                        "attachment runtime missing manager record",
                    );
                    continue;
                };
                match attachment.state {
                    generated::AttachmentState::Active => active += 1,
                    generated::AttachmentState::Draining => draining += 1,
                    generated::AttachmentState::Provisional => {}
                    _ => fail(
                        generated::ErrorCode::FailedPrecondition,
                        "attachment runtime state invalid",
                    ),
                }
                let (reliable_messages, reliable_bytes) = runtime.scheduler.reliable_usage();
                if reliable_messages > MAX_RELIABLE_MESSAGES || reliable_bytes > MAX_RELIABLE_BYTES
                {
                    fail(
                        generated::ErrorCode::ResourceExhausted,
                        "attachment reliable queue bound exceeded",
                    );
                }
                let stream_count = services
                    .attachments
                    .streams(*attachment_id)
                    .map_err(lifecycle_error_code)?
                    .active_count();
                if stream_count > MAX_STREAMS_PER_ATTACHMENT {
                    fail(
                        generated::ErrorCode::ResourceExhausted,
                        "attachment stream bound exceeded",
                    );
                }
                if runtime.inbound_bytes > MAX_INBOUND_BYTES {
                    fail(
                        generated::ErrorCode::ResourceExhausted,
                        "attachment inbound bound exceeded",
                    );
                }
                if runtime.staged_bytes > MAX_STAGED_BYTES_PER_ATTACHMENT {
                    fail(
                        generated::ErrorCode::ResourceExhausted,
                        "attachment staged byte bound exceeded",
                    );
                }
                if runtime.staged_objects.len() > MAX_STAGED_OBJECTS_PER_ATTACHMENT {
                    fail(
                        generated::ErrorCode::ResourceExhausted,
                        "attachment staged object bound exceeded",
                    );
                }
                if services
                    .pending_stream_terminals
                    .get(attachment_id)
                    .is_some_and(|pending| {
                        pending.len() > MAX_PENDING_STREAM_TERMINALS_PER_ATTACHMENT
                    })
                {
                    fail(
                        generated::ErrorCode::ResourceExhausted,
                        "attachment stream terminal bound exceeded",
                    );
                }
                inbound_sum = inbound_sum.saturating_add(runtime.inbound_bytes);
                staged_bytes_sum = staged_bytes_sum.saturating_add(runtime.staged_bytes);
                staged_objects_sum =
                    staged_objects_sum.saturating_add(runtime.staged_objects.len());
            }
            if let Some(status) = update_status {
                if let Some(active_update) = status.active {
                    let phase = generated::UpdatePhase::try_from(active_update.phase).ok();
                    if matches!(
                        phase,
                        None | Some(
                            generated::UpdatePhase::Unspecified | generated::UpdatePhase::Idle
                        )
                    ) {
                        fail(
                            generated::ErrorCode::FailedPrecondition,
                            "active update phase invalid",
                        );
                    }
                    if phase == Some(generated::UpdatePhase::Failed) {
                        fail(
                            generated::ErrorCode::FailedPrecondition,
                            "active update failed",
                        );
                    }
                    if active_update.transaction_id.is_empty() {
                        fail(
                            generated::ErrorCode::FailedPrecondition,
                            "active update transaction id empty",
                        );
                    }
                    if active_update.signed_manifest.is_none() {
                        fail(
                            generated::ErrorCode::FailedPrecondition,
                            "active update signed manifest missing",
                        );
                    }
                    let mut participants = BTreeSet::new();
                    if active_update.participant_attachment_ids.iter().any(|id| {
                        id.len() != 16
                            || id.iter().all(|byte| *byte == 0)
                            || !participants.insert(id.as_slice())
                    }) {
                        fail(
                            generated::ErrorCode::FailedPrecondition,
                            "active update participant id invalid",
                        );
                    }
                    if matches!(
                        phase,
                        Some(
                            generated::UpdatePhase::Ready
                                | generated::UpdatePhase::Commit
                                | generated::UpdatePhase::Owned
                        )
                    ) && !active_update.verified_runnable_binary
                    {
                        fail(
                            generated::ErrorCode::FailedPrecondition,
                            "active update runnable verification missing",
                        );
                    }
                    if phase == Some(generated::UpdatePhase::Owned)
                        && (!active_update.live_runtime_owner || !active_update.pane_pty_owner)
                    {
                        fail(
                            generated::ErrorCode::FailedPrecondition,
                            "owned update owner flags invalid",
                        );
                    }
                }
                let mut channels = BTreeSet::new();
                if status
                    .activated_sequences
                    .iter()
                    .any(|row| row.channel.is_empty() || !channels.insert(row.channel.as_str()))
                {
                    fail(
                        generated::ErrorCode::FailedPrecondition,
                        "activated update sequence invalid",
                    );
                }
            }
            let pending_limit = MAX_ACTIVE_REQUESTS.saturating_mul(MAX_CLIENTS);
            if services.pending_requests.len() > pending_limit {
                fail(
                    generated::ErrorCode::ResourceExhausted,
                    "server pending request bound exceeded",
                );
            }
            if services.aggregate_inbound_bytes > MAX_SERVER_INBOUND_BYTES {
                fail(
                    generated::ErrorCode::ResourceExhausted,
                    "server inbound bound exceeded",
                );
            }
            if services.aggregate_staged_bytes > MAX_STAGED_BYTES_SERVER {
                fail(
                    generated::ErrorCode::ResourceExhausted,
                    "server staged byte bound exceeded",
                );
            }
            if services.aggregate_staged_objects > MAX_STAGED_OBJECTS_SERVER {
                fail(
                    generated::ErrorCode::ResourceExhausted,
                    "server staged object bound exceeded",
                );
            }
            if inbound_sum != services.aggregate_inbound_bytes
                || staged_bytes_sum != services.aggregate_staged_bytes
                || staged_objects_sum != services.aggregate_staged_objects
            {
                fail(
                    generated::ErrorCode::FailedPrecondition,
                    "server accounting drift",
                );
            }
            checks.push(format!("active_attachments:{active}"));
            checks.push(format!("draining_attachments:{draining}"));
            checks.push(format!("provisional_attachments:{provisional}"));
            checks.push(format!("reconnect_nonces:{nonce_count}"));
            checks.push(format!("expired_reconnect_nonces:{expired_nonce_count}"));
            checks.push(format!("pending_cleanup:{pending_cleanup_count}"));
            checks.push(format!("forced_cleanup:{forced_cleanup_count}"));
            checks.push(format!(
                "inbound_bytes:{}",
                services.aggregate_inbound_bytes
            ));
            checks.push(format!("staged_bytes:{}", services.aggregate_staged_bytes));
            checks.push(format!(
                "staged_objects:{}",
                services.aggregate_staged_objects
            ));
            ResultValue::LinkDoctor(generated::LinkDoctorReport {
                healthy: failures.is_empty(),
                checks,
                failures,
            })
        }
        _ => return Err(generated::ErrorCode::Unavailable),
    };
    Ok(ServiceCompletion::result(generated::OperationResult {
        code: meta.result_code as i32,
        value: Some(value),
    }))
}

fn observability_event(record: &RecordedAudit) -> generated::ObservabilityEvent {
    let (request_id, stream_id, operation, outcome, error_code) = match &record.event {
        RuntimeAudit::RequestCancelled(id) => (Some(*id), None, None, "request_cancelled", None),
        RuntimeAudit::SensitiveEffect {
            request_id,
            operation,
            outcome,
            ..
        } => (
            Some(*request_id),
            None,
            Some(*operation as i32),
            match outcome {
                SensitiveAuditOutcome::Succeeded => "sensitive_effect_succeeded",
                SensitiveAuditOutcome::Denied(_) => "sensitive_effect_denied",
            },
            match outcome {
                SensitiveAuditOutcome::Succeeded => None,
                SensitiveAuditOutcome::Denied(code) => Some(*code as i32),
            },
        ),
        RuntimeAudit::ClientEffectResultIgnored { request_id, .. } => (
            Some(*request_id),
            None,
            None,
            "client_effect_result_ignored",
            None,
        ),
        RuntimeAudit::ServerClientEffect {
            request_id,
            completed,
            ..
        } => (
            Some(*request_id),
            None,
            None,
            if *completed {
                "server_client_effect_completed"
            } else {
                "server_client_effect_requested"
            },
            None,
        ),
        RuntimeAudit::CleanupFailed { request_id } => (
            Some(*request_id),
            None,
            None,
            "cleanup_failed",
            Some(generated::ErrorCode::Unavailable as i32),
        ),
        RuntimeAudit::StreamAborted(id) => (None, Some(*id), None, "stream_aborted", None),
        RuntimeAudit::TerminalInputRejected { .. } => {
            (None, None, None, "terminal_input_rejected", None)
        }
        RuntimeAudit::TerminalTakeover { .. } => (None, None, None, "terminal_takeover", None),
        RuntimeAudit::Unsubscribed(_) => (None, None, None, "unsubscribed", None),
        RuntimeAudit::PortUnmapped(_) => (None, None, None, "port_unmapped", None),
        RuntimeAudit::Forced(resource) => match resource {
            ForcedCleanup::Request(id) => (Some(*id), None, None, "forced_request_cleanup", None),
            ForcedCleanup::Stream(id) => (None, Some(*id), None, "forced_stream_cleanup", None),
            ForcedCleanup::Subscription(_) => {
                (None, None, None, "forced_subscription_cleanup", None)
            }
            ForcedCleanup::Mapping(_) => (None, None, None, "forced_mapping_cleanup", None),
        },
    };
    generated::ObservabilityEvent {
        timestamp_unix_millis: record.timestamp_unix_millis,
        attachment_id: record
            .attachment_id
            .map_or_else(Vec::new, |attachment_id| attachment_id.to_vec()),
        request_id,
        stream_id,
        operation,
        outcome: outcome.into(),
        size_bytes: 0,
        duration_millis: 0,
        error_code,
    }
}

fn mutation_completion(
    operation: OperationCode,
    meta: &OperationMetadata,
    arguments: &generated::OperationArguments,
    context: &RequestContext,
    snapshot: Snapshot,
) -> ServiceResult {
    let mut value = snapshot.value.ok_or(generated::ErrorCode::Internal)?;
    let before = value.clone();
    apply_pure_mutation(operation, arguments, context, &mut value)?;
    if before == value {
        return Err(no_change_error(meta));
    }
    let change =
        complete_replacement_change(meta.domain, value.clone()).map_err(|failure| failure.0)?;
    let result = mutation_result(meta, &value, arguments)?;
    Ok(ServiceCompletion {
        result,
        mutation: Some(RuntimeMutation {
            domain: meta.domain,
            value,
            change,
        }),
        error: None,
        scheduled: None,
        owner_reconciled: false,
    })
}

fn no_change_error(meta: &OperationMetadata) -> generated::ErrorCode {
    [
        generated::ErrorCode::Conflict,
        generated::ErrorCode::FailedPrecondition,
        generated::ErrorCode::AlreadyExists,
        generated::ErrorCode::Unavailable,
    ]
    .into_iter()
    .find(|code| meta.allowed_errors().contains(code))
    .unwrap_or(generated::ErrorCode::Internal)
}

fn apply_pure_mutation(
    operation: OperationCode,
    arguments: &generated::OperationArguments,
    context: &RequestContext,
    value: &mut generated::snapshot::Value,
) -> Result<(), generated::ErrorCode> {
    use generated::operation_arguments::Value as Arguments;
    use generated::snapshot::Value;
    use OperationCode::*;
    match (operation, value, arguments.value.as_ref()) {
        (OperationAgentRename, Value::Agents(state), Some(Arguments::Agent(arguments))) => {
            let agent = find_mut(&mut state.agents, arguments.agent_id.as_deref(), |item| {
                item.agent_id.as_str()
            })?;
            agent.name = arguments
                .name
                .clone()
                .ok_or(generated::ErrorCode::InvalidArgument)?;
        }
        (
            OperationAttentionClear,
            Value::Attention(state),
            Some(Arguments::Mutation(arguments)),
        ) => {
            let target = arguments
                .target
                .as_ref()
                .and_then(|target| target.workspace_id.as_deref());
            if let Some(target) = target {
                state.items.retain(|item| item.workspace_id != target);
            } else {
                state.items.clear();
            }
        }
        (
            OperationAttentionRaise,
            Value::Attention(state),
            Some(Arguments::Mutation(arguments)),
        ) => {
            let workspace_id = arguments
                .target
                .as_ref()
                .and_then(|target| target.workspace_id.clone())
                .ok_or(generated::ErrorCode::InvalidArgument)?;
            state.items.push(generated::AttentionItem {
                attention_id: generated_id("attention", context),
                workspace_id,
                pane_id: arguments
                    .target
                    .as_ref()
                    .and_then(|target| target.pane_id.clone()),
                level: "attention".into(),
                summary: arguments.name.clone().unwrap_or_else(|| "attention".into()),
            });
        }
        (
            OperationPaneClearAgentAuthority | OperationPaneReleaseAgent,
            Value::Panes(state),
            Some(Arguments::Mutation(arguments)),
        ) => {
            let pane = find_mut(
                &mut state.panes,
                mutation_target(arguments, |target| target.pane_id.as_deref()),
                |item| item.pane_id.as_str(),
            )?;
            if arguments.ownership_generation != Some(pane.ownership_generation) {
                return Err(generated::ErrorCode::FailedPrecondition);
            }
            pane.agent_id = None;
        }
        (OperationPaneRename, Value::Panes(state), Some(Arguments::Mutation(arguments))) => {
            let pane = find_mut(
                &mut state.panes,
                mutation_target(arguments, |target| target.pane_id.as_deref()),
                |item| item.pane_id.as_str(),
            )?;
            pane.name = arguments
                .name
                .clone()
                .ok_or(generated::ErrorCode::InvalidArgument)?;
        }
        (OperationTabRename, Value::Tabs(state), Some(Arguments::Mutation(arguments))) => {
            let tab = find_mut(
                &mut state.tabs,
                mutation_target(arguments, |target| target.tab_id.as_deref()),
                |item| item.tab_id.as_str(),
            )?;
            tab.name = arguments
                .name
                .clone()
                .ok_or(generated::ErrorCode::InvalidArgument)?;
        }
        (
            OperationWorkspaceRename,
            Value::Workspaces(state),
            Some(Arguments::Mutation(arguments)),
        ) => {
            let workspace = find_mut(
                &mut state.workspaces,
                mutation_target(arguments, |target| target.workspace_id.as_deref()),
                |item| item.workspace_id.as_str(),
            )?;
            workspace.name = arguments
                .name
                .clone()
                .ok_or(generated::ErrorCode::InvalidArgument)?;
        }
        (
            OperationWorkspacePin | OperationWorkspaceUnpin,
            Value::Workspaces(state),
            Some(Arguments::Mutation(arguments)),
        ) => {
            let workspace = find_mut(
                &mut state.workspaces,
                mutation_target(arguments, |target| target.workspace_id.as_deref()),
                |item| item.workspace_id.as_str(),
            )?;
            workspace.pinned = operation == OperationWorkspacePin;
        }
        _ => return Err(generated::ErrorCode::Unavailable),
    }
    Ok(())
}

fn mutation_result(
    meta: &OperationMetadata,
    value: &generated::snapshot::Value,
    arguments: &generated::OperationArguments,
) -> Result<generated::OperationResult, generated::ErrorCode> {
    use generated::operation_result::Value as ResultValue;
    use generated::snapshot::Value;
    let result = match (meta.result, value) {
        (ResultKind::Empty, _) => ResultValue::Empty(generated::EmptyResult {}),
        (ResultKind::Agent, Value::Agents(state)) => ResultValue::Agent(
            state
                .agents
                .last()
                .cloned()
                .ok_or(generated::ErrorCode::NotFound)?,
        ),
        (ResultKind::Pane, Value::Panes(state)) => ResultValue::Pane(select_string_id(
            &state.panes,
            selector_from_arguments(arguments).and_then(|selector| selector.pane_id.as_deref()),
            |item| item.pane_id.as_str(),
        )?),
        (ResultKind::Tab, Value::Tabs(state)) => ResultValue::Tab(
            state
                .tabs
                .last()
                .cloned()
                .ok_or(generated::ErrorCode::NotFound)?,
        ),
        (ResultKind::Workspace, Value::Workspaces(state)) => ResultValue::Workspace(
            state
                .workspaces
                .last()
                .cloned()
                .ok_or(generated::ErrorCode::NotFound)?,
        ),
        (ResultKind::Resources, value) => ResultValue::Resources(resource_list(Some(value))),
        _ => return Err(generated::ErrorCode::Unavailable),
    };
    Ok(generated::OperationResult {
        code: meta.result_code as i32,
        value: Some(result),
    })
}

fn selector_from_arguments(
    arguments: &generated::OperationArguments,
) -> Option<&generated::ResourceSelector> {
    match arguments.value.as_ref()? {
        generated::operation_arguments::Value::Selector(value) => Some(value),
        generated::operation_arguments::Value::Mutation(value) => value.target.as_ref(),
        _ => None,
    }
}

fn mutation_target<'a>(
    mutation: &'a generated::ResourceMutation,
    field: impl FnOnce(&'a generated::ResourceSelector) -> Option<&'a str>,
) -> Option<&'a str> {
    mutation.target.as_ref().and_then(field)
}

fn select_string_id<T: Clone>(
    values: &[T],
    id: Option<&str>,
    key: impl Fn(&T) -> &str,
) -> Result<T, generated::ErrorCode> {
    values
        .iter()
        .find(|value| id.is_none_or(|id| key(value) == id))
        .cloned()
        .ok_or(generated::ErrorCode::NotFound)
}

fn find_mut<'a, T>(
    values: &'a mut [T],
    id: Option<&str>,
    key: impl Fn(&T) -> &str,
) -> Result<&'a mut T, generated::ErrorCode> {
    let id = id.ok_or(generated::ErrorCode::InvalidArgument)?;
    values
        .iter_mut()
        .find(|value| key(value) == id)
        .ok_or(generated::ErrorCode::NotFound)
}

fn generated_id(prefix: &str, context: &RequestContext) -> String {
    format!(
        "{prefix}-{:02x}{:02x}-{}",
        context.authority.attachment_id[0], context.authority.attachment_id[1], context.request_id
    )
}

fn resource_list(value: Option<&generated::snapshot::Value>) -> generated::ResourceList {
    use generated::snapshot::Value;
    let items = match value {
        Some(Value::Workspaces(value)) => value
            .workspaces
            .iter()
            .map(|item| generated::ResourceRecord {
                id: item.workspace_id.clone(),
                name: item.name.clone(),
                parent_id: None,
                revision: Some(item.ownership_generation),
                active: Some(item.lifecycle == "active" || item.lifecycle == "focused"),
                status: Some(item.lifecycle.clone()),
            })
            .collect(),
        Some(Value::Tabs(value)) => value
            .tabs
            .iter()
            .map(|item| generated::ResourceRecord {
                id: item.tab_id.clone(),
                name: item.name.clone(),
                parent_id: Some(item.workspace_id.clone()),
                revision: None,
                active: Some(item.position == 0),
                status: None,
            })
            .collect(),
        Some(Value::Panes(value)) => value
            .panes
            .iter()
            .map(|item| generated::ResourceRecord {
                id: item.pane_id.clone(),
                name: item.name.clone(),
                parent_id: Some(item.tab_id.clone()),
                revision: Some(item.ownership_generation),
                active: Some(item.status == "focused"),
                status: Some(item.status.clone()),
            })
            .collect(),
        Some(Value::Attention(value)) => value
            .items
            .iter()
            .map(|item| generated::ResourceRecord {
                id: item.attention_id.clone(),
                name: item.summary.clone(),
                parent_id: Some(item.workspace_id.clone()),
                revision: None,
                active: Some(true),
                status: Some(item.level.clone()),
            })
            .collect(),
        _ => Vec::new(),
    };
    generated::ResourceList {
        items,
        next_cursor: None,
    }
}

fn complete_replacement_change(
    domain: Domain,
    value: generated::snapshot::Value,
) -> Result<delta::Change, HandlerFailure> {
    use generated::snapshot::Value;
    Ok(match (domain, value) {
        (Domain::Session, Value::Session(current)) => {
            delta::Change::Session(generated::SessionDelta {
                current: Some(current),
            })
        }
        (Domain::Workspaces, Value::Workspaces(current)) => {
            delta::Change::Workspaces(generated::WorkspaceDelta {
                upserted: current.workspaces,
                worktrees_upserted: current.worktrees,
                ..Default::default()
            })
        }
        (Domain::Tabs, Value::Tabs(current)) => delta::Change::Tabs(generated::TabDelta {
            upserted: current.tabs,
            ..Default::default()
        }),
        (Domain::Panes, Value::Panes(current)) => delta::Change::Panes(generated::PaneDelta {
            upserted: current.panes,
            ..Default::default()
        }),
        (Domain::Terminals, Value::Terminals(current)) => {
            delta::Change::Terminals(generated::TerminalDelta {
                upserted: current.terminals,
                ..Default::default()
            })
        }
        (Domain::Processes, Value::Processes(current)) => {
            delta::Change::Processes(generated::ProcessDelta {
                upserted: current.processes,
                ..Default::default()
            })
        }
        (Domain::Resources, Value::Resources(current)) => {
            delta::Change::Resources(generated::ResourceDelta {
                upserted: current.workspaces,
                ..Default::default()
            })
        }
        (Domain::Lifecycle, Value::Lifecycle(current)) => {
            delta::Change::Lifecycle(generated::LifecycleDelta {
                current: Some(current),
            })
        }
        (Domain::Attention, Value::Attention(current)) => {
            delta::Change::Attention(generated::AttentionDelta {
                upserted: current.items,
                ..Default::default()
            })
        }
        (Domain::PeerCatalog, Value::PeerCatalog(current)) => {
            delta::Change::PeerCatalog(generated::PeerDelta {
                upserted: current.peers,
                ..Default::default()
            })
        }
        (Domain::UpdateStatus, Value::UpdateStatus(current)) => {
            delta::Change::UpdateStatus(generated::UpdateStatusDelta {
                current: Some(current),
            })
        }
        (Domain::PortCatalog, Value::PortCatalog(current)) => {
            delta::Change::PortCatalog(generated::PortCatalogDelta {
                upserted: current.listeners,
                authoritative: current.authoritative,
                complete: current.complete,
                ..Default::default()
            })
        }
        (Domain::Integrations, Value::Integrations(current)) => {
            delta::Change::Integrations(generated::IntegrationDelta {
                upserted: current.integrations,
                ..Default::default()
            })
        }
        (Domain::Plugins, Value::Plugins(current)) => {
            delta::Change::Plugins(generated::PluginDelta {
                upserted: current.plugins,
                ..Default::default()
            })
        }
        (Domain::Agents, Value::Agents(current)) => delta::Change::Agents(generated::AgentDelta {
            upserted: current.agents,
            ..Default::default()
        }),
        (Domain::PresentationEffects, Value::PresentationEffects(current)) => {
            delta::Change::PresentationEffects(generated::PresentationEffectDelta {
                current: Some(current),
            })
        }
        _ => return Err(HandlerFailure(generated::ErrorCode::Internal)),
    })
}

fn fresh_instance_id(current: [u8; 16], attachment_id: [u8; 16], request_id: u64) -> [u8; 16] {
    let mut fresh = current;
    let request = request_id.to_le_bytes();
    for index in 0..16 {
        fresh[index] ^= attachment_id[index] ^ request[index % request.len()];
    }
    if fresh == current || fresh == [0; 16] {
        fresh[0] = fresh[0].wrapping_add(1).max(1);
    }
    fresh
}

const _: () = {
    assert!(MAX_ACTIVE_REQUESTS == 128);
    assert!(MAX_CLIENTS == 32);
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::axis_link_v1::attachment::VerifiedPrincipal;
    use crate::protocol::axis_link_v1::operation::{
        default_api_arguments, default_api_result, ArgumentKind, ResultKind, OPERATIONS,
        OPERATION_COUNT,
    };
    use crate::protocol::axis_link_v1::request::{AuditKind, ManualClock};
    use crate::protocol::axis_link_v1::state::{
        delta_matches, snapshot_matches, ClientProjection, DELTA_RETENTION, DOMAIN_COUNT,
    };
    use ed25519_dalek::{Signer, SigningKey};
    use generated::{envelope, operation_arguments, operation_result, response, snapshot};
    use prost::Message;
    use prost_types::FileDescriptorSet;
    use std::sync::{
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
        Arc, Barrier,
    };
    use std::thread;

    #[test]
    fn session_lifecycle_error_detail_is_bounded_on_utf8_boundary() {
        let completion = ServiceCompletion::detailed_error(
            generated::ErrorCode::Unavailable,
            "é".repeat(MAX_CLIENT_EFFECT_ERROR_DETAIL_BYTES),
        );
        let detail = completion.error.expect("typed error").detail;

        assert!(!detail.is_empty());
        assert!(detail.len() <= MAX_CLIENT_EFFECT_ERROR_DETAIL_BYTES);
    }

    #[derive(Default)]
    struct ExportingMemoryStorage {
        open: BTreeMap<String, Vec<u8>>,
        finalized: BTreeMap<String, PathBuf>,
        next: u64,
        creates: Arc<AtomicUsize>,
    }
    impl StreamStorage for ExportingMemoryStorage {
        fn create(&mut self, _: u64) -> Result<String, super::super::staging::StagingError> {
            self.creates.fetch_add(1, AtomicOrdering::Relaxed);
            self.next += 1;
            let id = format!("artifact-{}", self.next);
            self.open.insert(id.clone(), Vec::new());
            Ok(id)
        }
        fn write(
            &mut self,
            id: &str,
            bytes: &[u8],
        ) -> Result<(), super::super::staging::StagingError> {
            self.open
                .get_mut(id)
                .ok_or(super::super::staging::StagingError::NotFound)?
                .extend_from_slice(bytes);
            Ok(())
        }
        fn finalize(
            &mut self,
            id: &str,
            _: bool,
        ) -> Result<FinalizedObject, super::super::staging::StagingError> {
            let bytes = self
                .open
                .remove(id)
                .ok_or(super::super::staging::StagingError::NotFound)?;
            let path = std::env::temp_dir().join(format!("axis-link-{id}-{}", std::process::id()));
            std::fs::write(&path, bytes).map_err(|_| super::super::staging::StagingError::Io)?;
            self.finalized.insert(id.into(), path);
            Ok(FinalizedObject {
                object_id: id.into(),
            })
        }
        fn abort(&mut self, id: &str) -> Result<(), super::super::staging::StagingError> {
            self.open
                .remove(id)
                .map(|_| ())
                .ok_or(super::super::staging::StagingError::NotFound)
        }
        fn export_path(
            &mut self,
            id: &str,
        ) -> Result<PathBuf, super::super::staging::StagingError> {
            self.finalized
                .get(id)
                .cloned()
                .ok_or(super::super::staging::StagingError::NotFound)
        }
        fn delete_finalized(
            &mut self,
            id: &str,
        ) -> Result<(), super::super::staging::StagingError> {
            let path = self
                .finalized
                .remove(id)
                .ok_or(super::super::staging::StagingError::NotFound)?;
            std::fs::remove_file(path).map_err(|_| super::super::staging::StagingError::Io)
        }
        fn startup_gc(
            &mut self,
            _: u64,
        ) -> Result<super::super::staging::GcReport, super::super::staging::StagingError> {
            Ok(Default::default())
        }
    }

    fn hello(role: Role, client: u8) -> generated::ClientHello {
        generated::ClientHello {
            product: Some(generated::ProductIdentity {
                version: "1.2.3".into(),
                build_id: format!("test-build-{client}"),
                target_triple: "x86_64-unknown-linux-gnu".into(),
                channel: "test".into(),
                protocol_major_min: 1,
                protocol_major_max: 1,
                protocol_minor_max: 0,
            }),
            client_instance_id: vec![client; 16],
            requested_role: role as i32,
            supported_capabilities: (1..=15).collect(),
            presentation_encodings: vec![PresentationEncoding::SemanticCells as i32],
            ..Default::default()
        }
    }

    struct TestRng(u8);
    impl RandomSource for TestRng {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), LifecycleError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    struct TestCleanup;
    impl RuntimeCleanupService for TestCleanup {
        fn abort_stream(&self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
            Ok(())
        }
        fn unsubscribe(&self, _: [u8; 16], _: i32) -> Result<(), LifecycleError> {
            Ok(())
        }
        fn unmap_port(&self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
            Ok(())
        }
        fn cancel_job(&self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
            Ok(())
        }
    }

    fn reviewed_test_verifier() -> UpdateManifestVerifier {
        let key = SigningKey::from_bytes(&[42; 32]);
        UpdateManifestVerifier::new([("release".into(), key.verifying_key().to_bytes())]).unwrap()
    }

    fn runtime_with(
        role: Role,
        id: [u8; 16],
        client: u8,
    ) -> (CanonicalRuntime<ManualClock>, ManualClock) {
        let clock = ManualClock::default();
        let mut runtime = CanonicalRuntime::new([1; 16], [2; 16], clock.clone());
        runtime
            .install_update_manifest_verifier(reviewed_test_verifier())
            .unwrap();
        let verified = VerifiedPrincipal::test_unix(1000);
        runtime
            .services
            .attachments
            .admit(id, verified.clone())
            .unwrap();
        runtime
            .services
            .attachments
            .client_hello(
                id,
                &hello(role, client),
                &verified,
                generated::LinkLimits::default(),
            )
            .unwrap();
        runtime.services.activate_attachment(id, &[]).unwrap();
        runtime.register_cleanup_service(Arc::new(TestCleanup));
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 1,
                principal: verified,
                active_attachment_id: id,
                foreground: true,
            })
            .unwrap();
        (runtime, clock)
    }

    #[test]
    fn production_zero_key_vs_reviewed_test_key_capability_matrix_is_truthful() {
        for (reviewed_keys, expected) in [(false, false), (true, true)] {
            let id = [if reviewed_keys { 3 } else { 4 }; 16];
            let mut runtime = CanonicalRuntime::new([1; 16], [2; 16], ManualClock::default());
            if reviewed_keys {
                runtime
                    .install_update_manifest_verifier(reviewed_test_verifier())
                    .unwrap();
            }
            assert_eq!(
                runtime
                    .services
                    .update_manifest_verifier
                    .has_configured_keys(),
                reviewed_keys
            );
            let verified = VerifiedPrincipal::test_unix(1000);
            runtime.admit_attachment(id, verified.clone()).unwrap();
            runtime
                .negotiate_attachment(
                    id,
                    &hello(Role::FullApp, id[0]),
                    &verified,
                    generated::LinkLimits::default(),
                )
                .unwrap();
            runtime.activate_attachment(id, &[]).unwrap();

            let hello = runtime
                .server_hello(id, generated::ProductIdentity::default())
                .unwrap();
            let diagnostic = runtime.services.available_capabilities();
            for (capability, operation) in [
                (Capability::UpdateStage, OperationCode::OperationUpdateStage),
                (
                    Capability::UpdateActivateRequest,
                    OperationCode::OperationUpdateActivateRequest,
                ),
            ] {
                assert_eq!(
                    hello.granted_capabilities.contains(&(capability as i32)),
                    expected,
                    "reviewed_keys={reviewed_keys} capability={capability:?}"
                );
                assert_eq!(
                    diagnostic.contains(&(capability as i32)),
                    expected,
                    "reviewed_keys={reviewed_keys} diagnostic={capability:?}"
                );
                assert_eq!(
                    runtime
                        .services
                        .attachments
                        .authorize_operation(id, operation)
                        .is_ok(),
                    expected,
                    "reviewed_keys={reviewed_keys} operation={operation:?}"
                );
            }
        }
    }

    #[test]
    fn peer_catalog_projects_two_peers_and_removes_disconnect() {
        let first = [3; 16];
        let second = [4; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, first, 31);
        let verified = VerifiedPrincipal::test_unix(1000);
        runtime.admit_attachment(second, verified.clone()).unwrap();
        runtime
            .negotiate_attachment(
                second,
                &hello(Role::Automation, 32),
                &verified,
                generated::LinkLimits::default(),
            )
            .unwrap();
        runtime.activate_attachment(second, &[]).unwrap();

        let peers = match runtime
            .snapshot(Domain::PeerCatalog)
            .unwrap()
            .value
            .unwrap()
        {
            snapshot::Value::PeerCatalog(value) => value.peers,
            _ => unreachable!(),
        };
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].attachment_id, first);
        assert_eq!(peers[0].client_instance_id, vec![31; 16]);
        assert_eq!(peers[0].product.as_ref().unwrap().build_id, "test-build-31");
        assert!(peers[0]
            .capabilities
            .windows(2)
            .all(|pair| pair[0] < pair[1]));
        assert_eq!(peers[1].attachment_id, second);
        assert_eq!(peers[1].role, Role::Automation as i32);

        runtime.disconnect(first);
        let peers = match runtime
            .snapshot(Domain::PeerCatalog)
            .unwrap()
            .value
            .unwrap()
        {
            snapshot::Value::PeerCatalog(value) => value.peers,
            _ => unreachable!(),
        };
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].attachment_id, second);
    }

    fn install_focused_target(runtime: &mut CanonicalRuntime<ManualClock>, focused: bool) {
        runtime
            .install_initial_snapshots(vec![
                Snapshot {
                    domain: Domain::Session as i32,
                    revision: 1,
                    complete: true,
                    value: Some(snapshot::Value::Session(generated::SessionState {
                        session_id: "test-01".into(),
                        focused_workspace_id: focused.then(|| "workspace".into()),
                        ..Default::default()
                    })),
                },
                Snapshot {
                    domain: Domain::Workspaces as i32,
                    revision: 1,
                    complete: true,
                    value: Some(snapshot::Value::Workspaces(Default::default())),
                },
                Snapshot {
                    domain: Domain::Tabs as i32,
                    revision: 1,
                    complete: true,
                    value: Some(snapshot::Value::Tabs(Default::default())),
                },
                Snapshot {
                    domain: Domain::Panes as i32,
                    revision: 1,
                    complete: true,
                    value: Some(snapshot::Value::Panes(generated::PaneCatalogState {
                        panes: vec![generated::PaneState {
                            pane_id: "pane".into(),
                            tab_id: "tab".into(),
                            workspace_id: "workspace".into(),
                            dimensions: Some(generated::Dimensions {
                                columns: 80,
                                rows: 24,
                                ..Default::default()
                            }),
                            ownership_generation: 7,
                            layout_ownership_generation: 1,
                            outer_rectangle: Some(generated::PaneRectangle {
                                width: 80,
                                height: 24,
                                ..Default::default()
                            }),
                            content_rectangle: Some(generated::PaneRectangle {
                                width: 80,
                                height: 24,
                                ..Default::default()
                            }),
                            focused: true,
                            ..Default::default()
                        }],
                    })),
                },
                Snapshot {
                    domain: Domain::Terminals as i32,
                    revision: 1,
                    complete: true,
                    value: Some(snapshot::Value::Terminals(Default::default())),
                },
                Snapshot {
                    domain: Domain::PortCatalog as i32,
                    revision: 1,
                    complete: true,
                    value: Some(snapshot::Value::PortCatalog(Default::default())),
                },
            ])
            .unwrap();
    }

    #[test]
    fn full_app_claims_focused_target_without_stealing() {
        let id = [91; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 91);
        install_focused_target(&mut runtime, false);
        assert!(!runtime.claim_focused_target_if_available(id).unwrap());

        install_focused_target(&mut runtime, true);
        assert!(runtime.claim_focused_target_if_available(id).unwrap());
        let claimed = runtime
            .target_ownership_for_test("workspace", "pane")
            .unwrap()
            .unwrap();
        assert_eq!(claimed.generation, 7);
        assert_eq!(claimed.active_attachment_id, id);
        assert!(claimed.foreground);
        assert!(runtime.claim_focused_target_if_available(id).unwrap());
        assert_eq!(
            runtime
                .target_ownership_for_test("workspace", "pane")
                .unwrap()
                .unwrap()
                .generation,
            7
        );

        let foreign = [92; 16];
        add_attachment(&mut runtime, Role::FullApp, foreign, 92);
        assert!(!runtime.claim_focused_target_if_available(foreign).unwrap());
        assert_eq!(
            runtime
                .target_ownership_for_test("workspace", "pane")
                .unwrap()
                .unwrap()
                .active_attachment_id,
            id
        );
    }

    #[test]
    fn focused_target_claim_requires_full_app_and_increments_released_generation() {
        let control = [93; 16];
        let (mut runtime, _) = runtime_with(Role::TerminalControl, control, 93);
        install_focused_target(&mut runtime, true);
        assert!(!runtime.claim_focused_target_if_available(control).unwrap());
        assert!(runtime
            .target_ownership_for_test("workspace", "pane")
            .unwrap()
            .is_none());

        let owner = [94; 16];
        add_attachment(&mut runtime, Role::FullApp, owner, 94);
        assert!(runtime.claim_focused_target_if_available(owner).unwrap());
        runtime
            .state
            .lock()
            .unwrap()
            .release_attachment_ownership(owner);
        let replacement = [95; 16];
        add_attachment(&mut runtime, Role::FullApp, replacement, 95);
        assert!(runtime
            .claim_focused_target_if_available(replacement)
            .unwrap());
        let claimed = runtime
            .target_ownership_for_test("workspace", "pane")
            .unwrap()
            .unwrap();
        assert_eq!(claimed.generation, 9);
        assert_eq!(claimed.active_attachment_id, replacement);
        assert!(claimed.foreground);
    }

    #[test]
    fn input_dispatch_translates_projected_generation_for_current_owner_only() {
        let id = [93; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 93);
        install_focused_target(&mut runtime, true);
        assert!(runtime.claim_focused_target_if_available(id).unwrap());
        runtime
            .state
            .lock()
            .unwrap()
            .release_attachment_ownership(id);
        assert!(runtime.claim_focused_target_if_available(id).unwrap());

        let input = |generation| generated::InputBatch {
            pane_id: "pane".into(),
            ownership_generation: generation,
            events: vec![generated::InputEvent {
                event: Some(generated::input_event::Event::Raw(generated::RawInput {
                    data: b"x".to_vec(),
                })),
            }],
        };
        assert!(matches!(
            runtime.dispatch_input_batch(id, input(7)),
            Ok(
                crate::protocol::axis_link_v1::terminal::TerminalDispatch::Input {
                    ownership_generation: 9,
                    ..
                }
            )
        ));
        assert_eq!(
            runtime.dispatch_input_batch(id, input(6)),
            Err(RuntimeError::PermissionDenied)
        );

        let foreign = [94; 16];
        add_attachment(&mut runtime, Role::FullApp, foreign, 94);
        assert_eq!(
            runtime.dispatch_input_batch(foreign, input(7)),
            Err(RuntimeError::PermissionDenied)
        );
    }

    #[test]
    fn full_app_input_dispatch_does_not_require_pane_ownership() {
        let id = [95; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 95);
        let input = generated::InputBatch {
            pane_id: crate::protocol::axis_link_v1::terminal::app_input_target(&id),
            ownership_generation: 1,
            events: vec![generated::InputEvent {
                event: Some(generated::input_event::Event::Raw(generated::RawInput {
                    data: b"enter".to_vec(),
                })),
            }],
        };

        assert!(matches!(
            runtime.dispatch_input_batch(id, input),
            Ok(
                crate::protocol::axis_link_v1::terminal::TerminalDispatch::Input {
                    ownership_generation: 1,
                    ..
                }
            )
        ));
    }

    #[test]
    fn automation_pane_input_claims_arbitrary_unowned_target() {
        let id = [95; 16];
        let (mut runtime, _) = runtime_with(Role::Automation, id, 95);
        install_focused_target(&mut runtime, false);

        let delivered = handle_and_dequeue(&mut runtime, id, pane_input_request(1, 7));
        assert_eq!(
            error_code(&delivered[0].response),
            generated::ErrorCode::Unavailable
        );
        let ownership = runtime
            .target_ownership_for_test("workspace", "pane")
            .unwrap()
            .unwrap();
        assert_eq!(ownership.active_attachment_id, id);
        assert_eq!(ownership.generation, 7);
    }

    #[test]
    fn automation_pane_input_reclaims_released_target_with_diverged_generation() {
        let id = [96; 16];
        let (mut runtime, _) = runtime_with(Role::Automation, id, 96);
        install_focused_target(&mut runtime, false);
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 8,
                principal: VerifiedPrincipal::test_unix(1000),
                active_attachment_id: id,
                foreground: true,
            })
            .unwrap();
        runtime
            .state
            .lock()
            .unwrap()
            .release_attachment_ownership(id);

        let delivered = handle_and_dequeue(&mut runtime, id, pane_input_request(1, 7));
        assert_eq!(
            error_code(&delivered[0].response),
            generated::ErrorCode::Unavailable
        );
        let ownership = runtime
            .target_ownership_for_test("workspace", "pane")
            .unwrap()
            .unwrap();
        assert_eq!(ownership.active_attachment_id, id);
        assert_eq!(ownership.generation, 10);
    }

    #[test]
    fn automation_pane_input_wrong_catalog_generation_is_denied() {
        let id = [97; 16];
        let (mut runtime, _) = runtime_with(Role::Automation, id, 97);
        install_focused_target(&mut runtime, false);
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 8,
                principal: VerifiedPrincipal::test_unix(1000),
                active_attachment_id: id,
                foreground: true,
            })
            .unwrap();
        runtime
            .state
            .lock()
            .unwrap()
            .release_attachment_ownership(id);

        let delivered = handle_and_dequeue(&mut runtime, id, pane_input_request(1, 6));
        assert_eq!(
            error_code(&delivered[0].response),
            generated::ErrorCode::PermissionDenied
        );
        assert_eq!(
            runtime
                .target_ownership_for_test("workspace", "pane")
                .unwrap()
                .unwrap()
                .active_attachment_id,
            [0; 16]
        );
    }

    #[test]
    fn automation_pane_input_never_steals_foreign_active_owner() {
        let id = [98; 16];
        let foreign = [99; 16];
        let (mut runtime, _) = runtime_with(Role::Automation, id, 98);
        install_focused_target(&mut runtime, false);
        runtime
            .state
            .lock()
            .unwrap()
            .release_attachment_ownership(id);
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 3,
                principal: VerifiedPrincipal::test_unix(1000),
                active_attachment_id: foreign,
                foreground: true,
            })
            .unwrap();

        let delivered = handle_and_dequeue(&mut runtime, id, pane_input_request(1, 7));
        assert_eq!(
            error_code(&delivered[0].response),
            generated::ErrorCode::PermissionDenied
        );
        assert_eq!(
            runtime
                .target_ownership_for_test("workspace", "pane")
                .unwrap()
                .unwrap()
                .active_attachment_id,
            foreign
        );
    }

    #[test]
    fn non_automation_pane_input_does_not_claim_released_target() {
        let id = [100; 16];
        let (mut runtime, _) = runtime_with(Role::TerminalControl, id, 100);
        install_focused_target(&mut runtime, false);
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 8,
                principal: VerifiedPrincipal::test_unix(1000),
                active_attachment_id: id,
                foreground: true,
            })
            .unwrap();
        runtime
            .state
            .lock()
            .unwrap()
            .release_attachment_ownership(id);

        let delivered = handle_and_dequeue(&mut runtime, id, pane_input_request(1, 7));
        assert_eq!(
            error_code(&delivered[0].response),
            generated::ErrorCode::PermissionDenied
        );
        assert_eq!(
            runtime
                .target_ownership_for_test("workspace", "pane")
                .unwrap()
                .unwrap()
                .active_attachment_id,
            [0; 16]
        );
    }

    #[test]
    fn writer_assigns_monotonic_ids_after_priority_scheduling() {
        let id = [89; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 89);
        while runtime.writer_dequeue(id).is_some() {}
        let GraphicsPresentation::Baseline(baseline) = graphics_baseline("first") else {
            unreachable!()
        };
        runtime.publish_presentation_baseline(id, baseline).unwrap();
        runtime
            .publish_outbound_body(
                id,
                envelope::Body::PresentationControl(generated::PresentationControl {
                    control: Some(generated::presentation_control::Control::KeybindingConfig(
                        generated::KeybindingConfig {
                            revision: "session-switch".into(),
                        },
                    )),
                }),
            )
            .unwrap();

        let first =
            generated::Envelope::decode(runtime.writer_dequeue(id).unwrap().as_slice()).unwrap();
        let second =
            generated::Envelope::decode(runtime.writer_dequeue(id).unwrap().as_slice()).unwrap();
        assert!(matches!(
            first.body,
            Some(envelope::Body::PresentationControl(_))
        ));
        assert!(matches!(
            second.body,
            Some(envelope::Body::PresentationBaseline(_))
        ));
        assert!(first.message_id < second.message_id);
    }

    #[test]
    fn reconnect_drain_quiesces_presentation_pressure_before_monotonic_control() {
        let id = [90; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 90);
        while runtime.writer_dequeue(id).is_some() {}
        runtime
            .publish_graphics(
                id,
                vec![graphics_blob(
                    "drain-pressure",
                    vec![1; MAX_STREAM_DATA * 2],
                )],
                graphics_baseline("drain-pressure"),
            )
            .unwrap();

        let issue = runtime
            .prepare_reconnect_drain(
                id,
                vec![8; 16],
                "replacement".into(),
                5_000,
                &mut TestRng(7),
            )
            .unwrap();
        let first =
            generated::Envelope::decode(runtime.writer_dequeue(id).unwrap().as_slice()).unwrap();
        let second =
            generated::Envelope::decode(runtime.writer_dequeue(id).unwrap().as_slice()).unwrap();
        assert!(first.message_id < second.message_id);
        assert!(matches!(
            first.body,
            Some(envelope::Body::ReconnectNonceIssue(ref value)) if value == &issue
        ));
        assert!(matches!(
            second.body,
            Some(envelope::Body::Drain(generated::Drain {
                reconnect_required: true,
                destination_server_lineage,
                ..
            })) if destination_server_lineage == vec![8; 16]
        ));
        assert!(runtime.writer_dequeue(id).is_none());
        let attachment = &runtime.services.attachment_runtime[&id];
        assert_eq!(attachment.scheduler.reliable_usage(), (0, 0));
        assert_eq!(attachment.scheduler.reserve_usage(), (0, 0));
        assert_eq!(attachment.stream_bytes_in_flight, 0);
        assert!(runtime.services.pending_graphics.is_empty());
        assert!(runtime.services.ready_graphics.is_empty());
        assert!(runtime
            .services
            .attachments
            .streams_mut(id)
            .unwrap()
            .active_ids()
            .is_empty());
        assert_eq!(
            runtime.dispatch_input_batch(
                id,
                generated::InputBatch {
                    pane_id: "pane".into(),
                    ownership_generation: 1,
                    events: vec![generated::InputEvent {
                        event: Some(generated::input_event::Event::Raw(generated::RawInput {
                            data: b"x".to_vec(),
                        })),
                    }],
                },
            ),
            Err(RuntimeError::FailedPrecondition),
        );

        let observer = [91; 16];
        let (mut observer_runtime, _) = runtime_with(Role::TerminalObserve, observer, 91);
        assert_eq!(
            observer_runtime.prepare_reconnect_drain(
                observer,
                vec![8; 16],
                "replacement".into(),
                5_000,
                &mut TestRng(9),
            ),
            Err(RuntimeError::PermissionDenied),
        );
    }

    #[test]
    fn transferred_reconnect_authority_is_installed_before_activation_and_is_single_use() {
        fn transfer() -> generated::TransferableReconnectNonce {
            generated::TransferableReconnectNonce {
                issue: Some(generated::ReconnectNonceIssue {
                    nonce: vec![7; 32],
                    ttl_ms: 30_000,
                    client_instance_id: vec![9; 16],
                    role: Role::FullApp as i32,
                    session_id: "test-01".into(),
                    destination_server_lineage: vec![1; 16],
                    target_context_id: "handoff".into(),
                }),
                issuer_attachment_id: vec![4; 16],
                principal: Some(TransportPrincipal::unix(1000).proto()),
            }
        }
        fn proof(transfer: &generated::TransferableReconnectNonce) -> generated::ReconnectProof {
            let issue = transfer.issue.as_ref().unwrap();
            generated::ReconnectProof {
                nonce: issue.nonce.clone(),
                session_id: issue.session_id.clone(),
                destination_server_lineage: issue.destination_server_lineage.clone(),
                target_context_id: issue.target_context_id.clone(),
            }
        }
        fn provisional(
            runtime: &mut CanonicalRuntime<ManualClock>,
            id: [u8; 16],
            proof: generated::ReconnectProof,
        ) {
            let verified = VerifiedPrincipal::test_unix(1000);
            runtime.admit_attachment(id, verified.clone()).unwrap();
            let mut value = hello(Role::FullApp, 9);
            value.reconnect = Some(proof);
            runtime
                .negotiate_attachment(id, &value, &verified, generated::LinkLimits::default())
                .unwrap();
        }

        let clock = ManualClock::default();
        let mut runtime = CanonicalRuntime::new([1; 16], [3; 16], clock.clone());
        let authority = transfer();
        let reconnect = proof(&authority);
        assert_eq!(
            runtime.install_transferable_reconnect_nonces(
                std::slice::from_ref(&authority),
                &[2; 16],
                "handoff"
            ),
            Err(RuntimeError::InvalidArgument)
        );
        runtime
            .install_transferable_reconnect_nonces(
                std::slice::from_ref(&authority),
                &[1; 16],
                "handoff",
            )
            .unwrap();
        let first = [10; 16];
        provisional(&mut runtime, first, reconnect.clone());
        let binding = runtime
            .services
            .attachments
            .accept_registered_reconnect(first, &reconnect, clock.now_ms(), &[])
            .unwrap();
        assert_eq!(binding.issuer_attachment_id, [4; 16]);

        let replay = [11; 16];
        provisional(&mut runtime, replay, reconnect.clone());
        assert!(matches!(
            runtime.services.attachments.accept_registered_reconnect(
                replay,
                &reconnect,
                clock.now_ms(),
                &[]
            ),
            Err(LifecycleError::ReconnectRejected)
        ));

        let mut expired = transfer();
        expired.issue.as_mut().unwrap().nonce = vec![8; 32];
        expired.issue.as_mut().unwrap().ttl_ms = 1;
        runtime
            .install_transferable_reconnect_nonces(
                std::slice::from_ref(&expired),
                &[1; 16],
                "handoff",
            )
            .unwrap();
        clock.set(1);
        let expired_id = [12; 16];
        let expired_proof = proof(&expired);
        provisional(&mut runtime, expired_id, expired_proof.clone());
        assert!(matches!(
            runtime.services.attachments.accept_registered_reconnect(
                expired_id,
                &expired_proof,
                clock.now_ms(),
                &[]
            ),
            Err(LifecycleError::ReconnectRejected)
        ));

        for mutate in [
            |value: &mut generated::TransferableReconnectNonce| {
                value.issue.as_mut().unwrap().client_instance_id[0] ^= 1
            },
            |value: &mut generated::TransferableReconnectNonce| {
                value.issue.as_mut().unwrap().role = Role::Automation as i32
            },
            |value: &mut generated::TransferableReconnectNonce| {
                value.issue.as_mut().unwrap().session_id = "wrong".into()
            },
            |value: &mut generated::TransferableReconnectNonce| {
                value.issue.as_mut().unwrap().destination_server_lineage[0] ^= 1
            },
            |value: &mut generated::TransferableReconnectNonce| {
                value.issue.as_mut().unwrap().target_context_id = "wrong".into()
            },
            |value: &mut generated::TransferableReconnectNonce| {
                value.principal = Some(TransportPrincipal::unix(2000).proto())
            },
            |value: &mut generated::TransferableReconnectNonce| {
                value.issuer_attachment_id = vec![0; 16]
            },
        ] {
            let mut wrong = transfer();
            wrong.issue.as_mut().unwrap().nonce[0] ^= 1;
            mutate(&mut wrong);
            let mut candidate = CanonicalRuntime::new([1; 16], [4; 16], ManualClock::default());
            let installed = candidate.install_transferable_reconnect_nonces(
                &[wrong.clone()],
                &[1; 16],
                "handoff",
            );
            if installed.is_ok() {
                let id = [13; 16];
                let mut presented = proof(&wrong);
                presented.session_id = "test-01".into();
                presented.destination_server_lineage = vec![1; 16];
                presented.target_context_id = "handoff".into();
                provisional(&mut candidate, id, presented.clone());
                assert!(candidate
                    .services
                    .attachments
                    .accept_registered_reconnect(id, &presented, 0, &[])
                    .is_err());
            } else {
                assert_eq!(installed, Err(RuntimeError::InvalidArgument));
            }
        }
    }

    fn saturate_attachment_queue(
        runtime: &mut CanonicalRuntime<ManualClock>,
        attachment_id: [u8; 16],
    ) {
        let attachment = runtime
            .services
            .attachment_runtime
            .get_mut(&attachment_id)
            .unwrap();
        attachment.drain_state();
        for request_id in 1..=(super::super::core::MAX_RELIABLE_MESSAGES
            - super::super::core::CONTROL_RESERVE_MESSAGES) as u64
        {
            attachment
                .enqueue_terminal(
                    Response {
                        request_id,
                        committed: true,
                        outcome: Some(response::Outcome::Result(result(
                            OperationCode::OperationPing,
                        ))),
                    },
                    false,
                    0,
                )
                .unwrap();
        }
        for request_id in 1..=super::super::core::CONTROL_RESERVE_MESSAGES as u64 {
            attachment
                .enqueue_terminal(
                    Response {
                        request_id: 10_000 + request_id,
                        committed: false,
                        outcome: Some(response::Outcome::Error(generated::Error {
                            code: generated::ErrorCode::Unavailable as i32,
                            detail: String::new(),
                        })),
                    },
                    true,
                    0,
                )
                .unwrap();
        }
    }

    fn dequeue_responses(
        runtime: &mut CanonicalRuntime<ManualClock>,
        attachment_id: [u8; 16],
    ) -> Vec<Delivery> {
        runtime.poll_responses(attachment_id)
    }

    fn handle_and_dequeue(
        runtime: &mut CanonicalRuntime<ManualClock>,
        attachment_id: [u8; 16],
        request: Request,
    ) -> Vec<Delivery> {
        assert!(matches!(
            runtime.handle_request(attachment_id, request),
            RequestDispatch::Queued { terminal_count: 1 }
        ));
        dequeue_responses(runtime, attachment_id)
    }

    fn doctor_report(
        runtime: &mut CanonicalRuntime<ManualClock>,
        attachment_id: [u8; 16],
        request_id: u64,
    ) -> generated::LinkDoctorReport {
        let delivered = handle_and_dequeue(
            runtime,
            attachment_id,
            request(OperationCode::OperationLinkDoctor, request_id),
        );
        let Some(response::Outcome::Result(generated::OperationResult {
            value: Some(operation_result::Value::LinkDoctor(report)),
            ..
        })) = delivered[0].response.outcome.as_ref()
        else {
            panic!("typed link doctor report")
        };
        report.clone()
    }

    fn link_events_catalog(
        runtime: &mut CanonicalRuntime<ManualClock>,
        attachment_id: [u8; 16],
        request_id: u64,
    ) -> generated::ObservabilityCatalog {
        let delivered = handle_and_dequeue(
            runtime,
            attachment_id,
            request(OperationCode::OperationLinkEvents, request_id),
        );
        let Some(response::Outcome::Result(generated::OperationResult {
            value: Some(operation_result::Value::LinkEvents(catalog)),
            ..
        })) = delivered[0].response.outcome.as_ref()
        else {
            panic!("typed link event catalog")
        };
        catalog.clone()
    }

    fn add_attachment(
        runtime: &mut CanonicalRuntime<ManualClock>,
        role: Role,
        id: [u8; 16],
        client: u8,
    ) {
        runtime.register_cleanup_service(Arc::new(TestCleanup));
        let verified = VerifiedPrincipal::test_unix(1000);
        runtime
            .services
            .attachments
            .admit(id, verified.clone())
            .unwrap();
        runtime
            .services
            .attachments
            .client_hello(
                id,
                &hello(role, client),
                &verified,
                generated::LinkLimits::default(),
            )
            .unwrap();
        runtime.services.activate_attachment(id, &[]).unwrap();
    }

    fn graphics_blob(object_id: &str, bytes: Vec<u8>) -> GraphicsBlob {
        GraphicsBlob {
            purpose: generated::GraphicsBlobPurpose {
                object_id: object_id.into(),
                declared_size: bytes.len() as u64,
                sha256: Sha256::digest(&bytes).to_vec(),
            },
            bytes,
        }
    }

    fn graphics_baseline(object_id: &str) -> GraphicsPresentation {
        GraphicsPresentation::Baseline(generated::PresentationBaseline {
            sequence: 1,
            dimensions: Some(generated::Dimensions {
                columns: 80,
                rows: 24,
                pixel_width: 0,
                pixel_height: 0,
            }),
            encoding: PresentationEncoding::AnsiBytes as i32,
            graphics: vec![generated::GraphicPlacement {
                object_id: object_id.into(),
                width_cells: 1,
                height_cells: 1,
                ..Default::default()
            }],
            content: Some(generated::presentation_baseline::Content::Ansi(Vec::new())),
        })
    }

    fn dequeue_envelope(
        runtime: &mut CanonicalRuntime<ManualClock>,
        attachment_id: [u8; 16],
    ) -> Envelope {
        decode_envelope(
            &runtime
                .writer_dequeue(attachment_id)
                .expect("queued envelope"),
        )
        .unwrap()
    }

    fn dequeue_without_peer_catalog_delta(
        runtime: &mut CanonicalRuntime<ManualClock>,
        attachment_id: [u8; 16],
    ) -> Envelope {
        loop {
            let envelope = dequeue_envelope(runtime, attachment_id);
            if !matches!(
                envelope.body,
                Some(envelope::Body::Delta(generated::Delta {
                    domain,
                    ..
                })) if domain == generated::Domain::PeerCatalog as i32
            ) {
                return envelope;
            }
        }
    }

    #[test]
    fn graphics_open_precedes_presentation_and_credit_bounds_chunks_and_finish() {
        let id = [75; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 75);
        while runtime.writer_dequeue(id).is_some() {}
        let bytes = vec![7; MAX_STREAM_DATA + 3];
        let stream_id = runtime
            .publish_graphics(
                id,
                vec![graphics_blob("graphic", bytes.clone())],
                graphics_baseline("graphic"),
            )
            .unwrap()[0];

        let open = dequeue_without_peer_catalog_delta(&mut runtime, id);
        assert!(matches!(open.body, Some(envelope::Body::StreamOpen(_))));
        assert!(matches!(
            dequeue_envelope(&mut runtime, id).body,
            Some(envelope::Body::PresentationBaseline(_))
        ));

        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Accept(generated::StreamAccept {
                    stream_id,
                    initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                }),
            )
            .unwrap();
        let first = dequeue_without_peer_catalog_delta(&mut runtime, id);
        let second = dequeue_without_peer_catalog_delta(&mut runtime, id);
        let (first, second) = match (first.body, second.body) {
            (Some(envelope::Body::StreamData(first)), Some(envelope::Body::StreamData(second))) => {
                (first, second)
            }
            other => panic!("expected graphics chunks, got {other:?}"),
        };
        assert_eq!((first.offset, first.data.len()), (0, MAX_STREAM_DATA));
        assert_eq!(
            (second.offset, second.data.len()),
            (MAX_STREAM_DATA as u64, 3)
        );
        assert!(matches!(
            dequeue_without_peer_catalog_delta(&mut runtime, id).body,
            Some(envelope::Body::StreamHalfClose(_))
        ));
        match dequeue_without_peer_catalog_delta(&mut runtime, id).body {
            Some(envelope::Body::StreamFinish(finish)) => {
                assert_eq!(finish.final_length, Some(bytes.len() as u64));
                assert_eq!(finish.sha256, Some(Sha256::digest(&bytes).to_vec()));
            }
            other => panic!("expected stream finish, got {other:?}"),
        }
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Complete(generated::StreamComplete { stream_id }),
            )
            .unwrap();
        assert_eq!(
            runtime.services.attachment_runtime[&id].stream_bytes_in_flight,
            0
        );
    }

    #[test]
    fn server_graphics_stream_ids_are_odd_monotonic_and_overflow_does_not_reserve() {
        let id = [76; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 76);
        while runtime.writer_dequeue(id).is_some() {}

        assert_eq!(
            runtime
                .publish_graphics(
                    id,
                    vec![
                        graphics_blob("first", vec![1]),
                        graphics_blob("second", vec![2]),
                    ],
                    graphics_baseline("first"),
                )
                .unwrap(),
            vec![1, 3]
        );
        while runtime.writer_dequeue(id).is_some() {}
        let mut presentation = graphics_baseline("third");
        let GraphicsPresentation::Baseline(value) = &mut presentation else {
            unreachable!()
        };
        value.sequence = 2;
        assert_eq!(
            runtime
                .publish_graphics(id, vec![graphics_blob("third", vec![3])], presentation,)
                .unwrap(),
            vec![5]
        );

        let reserved = runtime.services.attachment_runtime[&id].stream_bytes_in_flight;
        let pending = runtime.services.pending_graphics.len();
        runtime.services.next_graphics_stream_id = u64::MAX;
        assert_eq!(
            runtime.publish_graphics(
                id,
                vec![graphics_blob("overflow", vec![4])],
                graphics_baseline("overflow"),
            ),
            Err(RuntimeError::ResourceExhausted)
        );
        assert_eq!(
            runtime.services.attachment_runtime[&id].stream_bytes_in_flight,
            reserved
        );
        assert_eq!(runtime.services.pending_graphics.len(), pending);
        assert_eq!(runtime.services.next_graphics_stream_id, u64::MAX);
    }

    #[test]
    fn link_full_app_mouse_graphics_graphics_bounds_cleanup() {
        let observer = [76; 16];
        let (mut denied, _) = runtime_with(Role::TerminalObserve, observer, 76);
        assert_eq!(
            denied.publish_graphics(
                observer,
                vec![graphics_blob("denied", vec![1])],
                graphics_baseline("denied"),
            ),
            Err(RuntimeError::PermissionDenied)
        );
        assert_eq!(
            denied.services.attachment_runtime[&observer].stream_bytes_in_flight,
            0
        );

        let id = [77; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 77);
        while runtime.writer_dequeue(id).is_some() {}
        for stream_id in 1..=super::super::stream::MAX_STREAMS_PER_ATTACHMENT as u64 {
            runtime
                .stream_message(
                    id,
                    StreamPeer::Local,
                    StreamMessage::Open(generated::StreamOpen {
                        stream_id,
                        direction: generated::StreamDirection::ServerToClient as i32,
                        initial_credit_bytes: 0,
                        purpose: Some(generated::stream_open::Purpose::GraphicsBlob(
                            graphics_blob(&format!("full-{stream_id}"), vec![1]).purpose,
                        )),
                    }),
                )
                .unwrap();
        }
        while runtime.writer_dequeue(id).is_some() {}
        runtime.services.next_graphics_stream_id =
            super::super::stream::MAX_STREAMS_PER_ATTACHMENT as u64 + 1;
        assert_eq!(
            runtime.publish_graphics(
                id,
                vec![graphics_blob("overflow", vec![1, 2, 3])],
                graphics_baseline("overflow"),
            ),
            Err(RuntimeError::ResourceExhausted)
        );
        assert_eq!(
            runtime.services.attachment_runtime[&id].stream_bytes_in_flight,
            0
        );
        assert!(runtime.services.pending_graphics.is_empty());
    }

    #[test]
    fn link_full_app_mouse_graphics_control_scheduling_stays_ahead_of_graphics_pressure() {
        let id = [78; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 78);
        while runtime.writer_dequeue(id).is_some() {}
        // Stream has weight 2; four credited chunks exceed that bound.
        let stream_id = runtime
            .publish_graphics(
                id,
                vec![graphics_blob("pressure", vec![1; MAX_STREAM_DATA * 4])],
                graphics_baseline("pressure"),
            )
            .unwrap()[0];
        let _ = dequeue_envelope(&mut runtime, id);
        let _ = dequeue_envelope(&mut runtime, id);
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Accept(generated::StreamAccept {
                    stream_id,
                    initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                }),
            )
            .unwrap();
        let scheduler = &mut runtime
            .services
            .attachment_runtime
            .get_mut(&id)
            .unwrap()
            .scheduler;
        for class in [
            QueueClass::Control,
            QueueClass::ResponseState,
            QueueClass::Stream,
            QueueClass::Presentation,
        ] {
            scheduler.remove_class(class);
        }
        for _ in 0..4 {
            runtime.services.pump_ready_graphics(id).unwrap();
        }
        runtime
            .publish_outbound_body(id, envelope::Body::Ping(generated::Ping::default()))
            .unwrap();
        let mut ping_seen = false;
        for _ in 0..=2 {
            match dequeue_envelope(&mut runtime, id).body {
                Some(envelope::Body::StreamData(_)) => {}
                Some(envelope::Body::Ping(_)) => {
                    ping_seen = true;
                    break;
                }
                other => panic!("expected graphics data or Ping, got {other:?}"),
            }
        }
        assert!(
            ping_seen,
            "Ping must follow at most two weighted graphics dequeues"
        );
        assert!(
            runtime.services.attachment_runtime[&id]
                .scheduler
                .reliable_usage()
                .0
                > 0,
            "graphics data remains queued when Ping is selected"
        );
    }

    fn argument(kind: ArgumentKind, operation: OperationCode) -> operation_arguments::Value {
        match kind {
            ArgumentKind::Agent => operation_arguments::Value::Agent(Default::default()),
            ArgumentKind::AgentExplain => {
                operation_arguments::Value::AgentExplain(Default::default())
            }
            ArgumentKind::Api => operation_arguments::Value::Api(default_api_arguments(operation)),
            ArgumentKind::Browser => operation_arguments::Value::Browser(Default::default()),
            ArgumentKind::Clipboard => operation_arguments::Value::Clipboard(Default::default()),
            ArgumentKind::Connection => operation_arguments::Value::Connection(Default::default()),
            ArgumentKind::Empty => operation_arguments::Value::Empty(Default::default()),
            ArgumentKind::EventSubscription => {
                operation_arguments::Value::EventSubscription(Default::default())
            }
            ArgumentKind::Integration => {
                operation_arguments::Value::Integration(Default::default())
            }
            ArgumentKind::Layout => operation_arguments::Value::Layout(Default::default()),
            ArgumentKind::Mutation => operation_arguments::Value::Mutation(Default::default()),
            ArgumentKind::PaneDirectionalResize => {
                operation_arguments::Value::PaneDirectionalResize(Default::default())
            }
            ArgumentKind::PaneFocusDirection => {
                operation_arguments::Value::PaneFocusDirection(Default::default())
            }
            ArgumentKind::PaneInput => operation_arguments::Value::PaneInput(Default::default()),
            ArgumentKind::PaneMove => operation_arguments::Value::PaneMove(Default::default()),
            ArgumentKind::PaneNeighbor => {
                operation_arguments::Value::PaneNeighbor(Default::default())
            }
            ArgumentKind::PaneResize => operation_arguments::Value::PaneResize(Default::default()),
            ArgumentKind::PaneSplit => operation_arguments::Value::PaneSplit(Default::default()),
            ArgumentKind::Plugin => operation_arguments::Value::Plugin(Default::default()),
            ArgumentKind::Port => operation_arguments::Value::Port(Default::default()),
            ArgumentKind::Ratio => operation_arguments::Value::Ratio(Default::default()),
            ArgumentKind::Selector => operation_arguments::Value::Selector(Default::default()),
            ArgumentKind::Update => operation_arguments::Value::Update(Default::default()),
            ArgumentKind::Wait => operation_arguments::Value::Wait(Default::default()),
            ArgumentKind::WorkspaceCandidates => {
                operation_arguments::Value::WorkspaceCandidates(Default::default())
            }
            ArgumentKind::Worktree => operation_arguments::Value::Worktree(Default::default()),
            ArgumentKind::WorktreeList => {
                operation_arguments::Value::WorktreeList(Default::default())
            }
        }
    }

    fn result_value(kind: ResultKind, operation: OperationCode) -> operation_result::Value {
        match kind {
            ResultKind::Agent => operation_result::Value::Agent(Default::default()),
            ResultKind::AgentExplain => operation_result::Value::AgentExplain(Default::default()),
            ResultKind::Api => operation_result::Value::Api(default_api_result(operation)),
            ResultKind::AgentManifestReload => {
                operation_result::Value::AgentManifestReload(Default::default())
            }
            ResultKind::AgentManifestStatus => {
                operation_result::Value::AgentManifestStatus(Default::default())
            }
            ResultKind::ClipboardOffer => {
                operation_result::Value::ClipboardOffer(Default::default())
            }
            ResultKind::ConfigReload => operation_result::Value::ConfigReload(Default::default()),
            ResultKind::Empty => operation_result::Value::Empty(Default::default()),
            ResultKind::LinkCapabilities => {
                operation_result::Value::LinkCapabilities(Default::default())
            }
            ResultKind::LinkDoctor => operation_result::Value::LinkDoctor(Default::default()),
            ResultKind::LinkDomains => operation_result::Value::LinkDomains(Default::default()),
            ResultKind::LinkEvents => operation_result::Value::LinkEvents(Default::default()),
            ResultKind::LinkInspection => {
                operation_result::Value::LinkInspection(Default::default())
            }
            ResultKind::LinkPeers => operation_result::Value::LinkPeers(Default::default()),
            ResultKind::LinkStreams => operation_result::Value::LinkStreams(Default::default()),
            ResultKind::Pane => operation_result::Value::Pane(Default::default()),
            ResultKind::PaneEdges => operation_result::Value::PaneEdges(Default::default()),
            ResultKind::PaneFocusDirection => {
                operation_result::Value::PaneFocusDirection(Default::default())
            }
            ResultKind::PaneLayout => operation_result::Value::PaneLayout(Default::default()),
            ResultKind::PaneNeighbor => operation_result::Value::PaneNeighbor(Default::default()),
            ResultKind::PaneResize => operation_result::Value::PaneResize(Default::default()),
            ResultKind::Plugin => operation_result::Value::Plugin(Default::default()),
            ResultKind::PortCatalog => operation_result::Value::PortCatalog(Default::default()),
            ResultKind::PortMappings => operation_result::Value::PortMappings(Default::default()),
            ResultKind::Resources => operation_result::Value::Resources(Default::default()),
            ResultKind::Session => operation_result::Value::Session(Default::default()),
            ResultKind::SessionCatalog => {
                operation_result::Value::SessionCatalog(Default::default())
            }
            ResultKind::SessionInspect => {
                operation_result::Value::SessionInspect(Default::default())
            }
            ResultKind::SessionList => operation_result::Value::SessionList(Default::default()),
            ResultKind::StagedObject => operation_result::Value::StagedObject(Default::default()),
            ResultKind::Tab => operation_result::Value::Tab(Default::default()),
            ResultKind::Text => operation_result::Value::Text(Default::default()),
            ResultKind::UpdateTransaction => {
                operation_result::Value::UpdateTransaction(Default::default())
            }
            ResultKind::Workspace => operation_result::Value::Workspace(Default::default()),
            ResultKind::WorkspaceCandidates => {
                operation_result::Value::WorkspaceCandidates(Default::default())
            }
            ResultKind::WorkspaceResources => {
                operation_result::Value::WorkspaceResources(Default::default())
            }
            ResultKind::Worktree => operation_result::Value::Worktree(Default::default()),
            ResultKind::WorktreeList => operation_result::Value::WorktreeList(Default::default()),
        }
    }

    fn request(operation: OperationCode, id: u64) -> Request {
        let meta = metadata(operation).unwrap();
        Request {
            request_id: id,
            operation: operation as i32,
            deadline_ms: meta.max_deadline_ms,
            idempotency_key: None,
            arguments: Some(generated::OperationArguments {
                value: Some(argument(meta.argument, operation)),
            }),
        }
    }

    fn exact_query_request(operation: OperationCode, id: u64) -> Request {
        let mut request = request(operation, id);
        request.arguments = Some(generated::OperationArguments {
            value: Some(match operation {
                OperationCode::OperationAgentExplain => {
                    operation_arguments::Value::AgentExplain(generated::AgentExplainArguments {
                        target: "pane".into(),
                    })
                }
                OperationCode::OperationPaneEdges | OperationCode::OperationPaneLayout => {
                    operation_arguments::Value::Selector(generated::ResourceSelector {
                        pane_id: Some("pane".into()),
                        ..Default::default()
                    })
                }
                OperationCode::OperationPaneNeighbor => {
                    operation_arguments::Value::PaneNeighbor(generated::PaneNeighborArguments {
                        target: Some(generated::ResourceSelector {
                            pane_id: Some("pane".into()),
                            ..Default::default()
                        }),
                        direction: generated::Direction::Left.into(),
                    })
                }
                OperationCode::OperationWorkspaceCandidates => {
                    operation_arguments::Value::WorkspaceCandidates(Default::default())
                }
                OperationCode::OperationWorkspaceResources => {
                    operation_arguments::Value::Selector(generated::ResourceSelector {
                        workspace_id: Some("workspace".into()),
                        ..Default::default()
                    })
                }
                OperationCode::OperationWorktreeList => {
                    operation_arguments::Value::WorktreeList(Default::default())
                }
                _ => panic!("not an exact amended query"),
            }),
        });
        request
    }

    fn pane_input_request(request_id: u64, generation: u64) -> Request {
        let mut request = request(OperationCode::OperationPaneSendText, request_id);
        let mut api = default_api_arguments(OperationCode::OperationPaneSendText);
        api.value = Some(generated::api_operation_arguments::Value::PaneSendText(
            generated::ApiRequestPaneSendTextParams {
                pane_id: Some("pane".into()),
                text: Some("input".into()),
            },
        ));
        api.authority = Some(generated::ApiOperationAuthority {
            workspace_id: None,
            pane_id: Some("pane".into()),
            ownership_generation: Some(generation),
            ..Default::default()
        });
        request.arguments = Some(generated::OperationArguments {
            value: Some(operation_arguments::Value::Api(api)),
        });
        request
    }

    fn browser_arguments(id: Vec<u8>) -> generated::OperationArguments {
        let mut api = default_api_arguments(OperationCode::OperationBrowserOpen);
        api.value = Some(generated::api_operation_arguments::Value::BrowserOpen(
            generated::ApiRequestBrowserOpenParams {
                pane_id: Some("pane".into()),
                url: Some("https://example.invalid".into()),
            },
        ));
        api.authority = Some(generated::ApiOperationAuthority {
            workspace_id: Some("workspace".into()),
            tab_id: None,
            pane_id: Some("pane".into()),
            ownership_generation: Some(1),
            target_attachment_id: Some(id),
        });
        generated::OperationArguments {
            value: Some(operation_arguments::Value::Api(api)),
        }
    }

    fn owner_effect_arguments(
        operation: OperationCode,
        target_attachment_id: Option<Vec<u8>>,
    ) -> generated::OperationArguments {
        use generated::api_operation_arguments::Value;

        let mut api = default_api_arguments(operation);
        api.value = Some(match operation {
            OperationCode::OperationClientWindowTitleSet => {
                Value::ClientWindowTitleSet(generated::ApiRequestClientWindowTitleSetParams {
                    title: Some("title".into()),
                })
            }
            OperationCode::OperationClientWindowTitleClear => {
                Value::ClientWindowTitleClear(generated::ApiRequestEmptyParams {})
            }
            OperationCode::OperationNotificationShow => {
                Value::NotificationShow(generated::ApiRequestNotificationShowParams {
                    title: Some("notice".into()),
                    ..Default::default()
                })
            }
            _ => panic!("not an owner-routed effect"),
        });
        api.authority = Some(generated::ApiOperationAuthority {
            workspace_id: Some("workspace".into()),
            pane_id: Some("pane".into()),
            ownership_generation: Some(7),
            target_attachment_id,
            ..Default::default()
        });
        generated::OperationArguments {
            value: Some(operation_arguments::Value::Api(api)),
        }
    }

    fn valid_layout() -> generated::PaneLayoutState {
        let rectangle = generated::PaneRectangle {
            x: 0,
            y: 0,
            width: 80,
            height: 24,
        };
        let pane = generated::PaneLayoutLeaf {
            pane_id: "pane".into(),
            outer_rectangle: Some(rectangle),
            order: 0,
            focused: true,
            content_rectangle: Some(rectangle),
            path: Vec::new(),
        };
        generated::PaneLayoutState {
            workspace_id: "workspace".into(),
            tab_id: "tab".into(),
            ownership_generation: 1,
            zoomed: false,
            focused_pane_id: pane.pane_id.clone(),
            outer_area: Some(rectangle),
            root: Some(generated::PaneLayoutNode {
                value: Some(generated::pane_layout_node::Value::Pane(pane.clone())),
            }),
            panes: vec![pane],
            splits: Vec::new(),
            content_area: Some(rectangle),
            zoomed_pane_id: None,
        }
    }

    fn result(operation: OperationCode) -> generated::OperationResult {
        let meta = metadata(operation).unwrap();
        let value = match meta.result {
            ResultKind::AgentExplain => {
                operation_result::Value::AgentExplain(generated::AgentExplainResult {
                    state: generated::AgentDetectionState::Unknown.into(),
                    ..Default::default()
                })
            }
            ResultKind::PaneLayout => {
                operation_result::Value::PaneLayout(generated::PaneLayoutResult {
                    layout: Some(valid_layout()),
                })
            }
            ResultKind::PaneNeighbor => {
                operation_result::Value::PaneNeighbor(generated::PaneNeighborResult {
                    pane_id: "pane".into(),
                    direction: generated::Direction::Left.into(),
                    neighbor_pane_id: None,
                    layout: Some(valid_layout()),
                })
            }
            ResultKind::PaneEdges => {
                operation_result::Value::PaneEdges(generated::PaneEdgesResult {
                    pane_id: "pane".into(),
                    left: true,
                    right: true,
                    up: true,
                    down: true,
                    layout: Some(valid_layout()),
                })
            }
            ResultKind::PaneFocusDirection => {
                operation_result::Value::PaneFocusDirection(generated::PaneFocusDirectionResult {
                    changed: false,
                    reason: None,
                    source_pane_id: "pane".into(),
                    focused_pane_id: Some("pane".into()),
                    layout: Some(valid_layout()),
                })
            }
            ResultKind::PaneResize => {
                operation_result::Value::PaneResize(generated::PaneResizeResult {
                    changed: false,
                    reason: None,
                    pane_id: "pane".into(),
                    focused_pane_id: "pane".into(),
                    layout: Some(valid_layout()),
                })
            }
            ResultKind::WorktreeList => {
                operation_result::Value::WorktreeList(generated::WorktreeListResult {
                    source: Some(generated::WorktreeSourceInfo {
                        repo_key: "repo".into(),
                        repo_name: "repo".into(),
                        repo_root: "/repo".into(),
                        source_checkout_path: "/repo".into(),
                        source_workspace_id: Some("workspace".into()),
                    }),
                    worktrees: Vec::new(),
                })
            }
            ResultKind::WorkspaceResources => {
                operation_result::Value::WorkspaceResources(generated::WorkspaceResourcesResult {
                    workspace_id: "workspace".into(),
                    lifecycle: Some(generated::WorkspaceLifecycleRecord {
                        phase: generated::WorkspaceLifecyclePhase::Active.into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
            }
            _ => result_value(meta.result, operation),
        };
        generated::OperationResult {
            code: meta.result_code as i32,
            value: Some(value),
        }
    }

    fn error_code(response: &Response) -> generated::ErrorCode {
        let Some(response::Outcome::Error(error)) = response.outcome.as_ref() else {
            panic!("expected error")
        };
        generated::ErrorCode::try_from(error.code).unwrap()
    }

    fn value(domain: Domain, marker: u64) -> snapshot::Value {
        match domain {
            Domain::Session => snapshot::Value::Session(generated::SessionState {
                session_id: "session".into(),
                ownership_generation: marker,
                ..Default::default()
            }),
            Domain::Workspaces => snapshot::Value::Workspaces(Default::default()),
            Domain::Tabs => snapshot::Value::Tabs(Default::default()),
            Domain::Panes => snapshot::Value::Panes(Default::default()),
            Domain::Terminals => snapshot::Value::Terminals(Default::default()),
            Domain::Processes => snapshot::Value::Processes(Default::default()),
            Domain::Resources => snapshot::Value::Resources(Default::default()),
            Domain::Lifecycle => snapshot::Value::Lifecycle(Default::default()),
            Domain::Attention => snapshot::Value::Attention(Default::default()),
            Domain::PeerCatalog => snapshot::Value::PeerCatalog(Default::default()),
            Domain::UpdateStatus => snapshot::Value::UpdateStatus(Default::default()),
            Domain::PortCatalog => snapshot::Value::PortCatalog(Default::default()),
            Domain::Integrations => snapshot::Value::Integrations(Default::default()),
            Domain::Plugins => snapshot::Value::Plugins(Default::default()),
            Domain::Agents => snapshot::Value::Agents(Default::default()),
            Domain::PresentationEffects => snapshot::Value::PresentationEffects(Default::default()),
            Domain::Unspecified => panic!("not a domain"),
        }
    }

    fn change(domain: Domain, marker: u64) -> delta::Change {
        match domain {
            Domain::Session => delta::Change::Session(generated::SessionDelta {
                current: Some(generated::SessionState {
                    session_id: "session".into(),
                    ownership_generation: marker,
                    ..Default::default()
                }),
            }),
            Domain::Workspaces => delta::Change::Workspaces(Default::default()),
            Domain::Tabs => delta::Change::Tabs(Default::default()),
            Domain::Panes => delta::Change::Panes(Default::default()),
            Domain::Terminals => delta::Change::Terminals(Default::default()),
            Domain::Processes => delta::Change::Processes(Default::default()),
            Domain::Resources => delta::Change::Resources(Default::default()),
            Domain::Lifecycle => delta::Change::Lifecycle(generated::LifecycleDelta {
                current: Some(Default::default()),
            }),
            Domain::Attention => delta::Change::Attention(Default::default()),
            Domain::PeerCatalog => delta::Change::PeerCatalog(Default::default()),
            Domain::UpdateStatus => delta::Change::UpdateStatus(generated::UpdateStatusDelta {
                current: Some(Default::default()),
            }),
            Domain::PortCatalog => delta::Change::PortCatalog(Default::default()),
            Domain::Integrations => delta::Change::Integrations(Default::default()),
            Domain::Plugins => delta::Change::Plugins(Default::default()),
            Domain::Agents => delta::Change::Agents(Default::default()),
            Domain::PresentationEffects => {
                delta::Change::PresentationEffects(generated::PresentationEffectDelta {
                    current: Some(Default::default()),
                })
            }
            Domain::Unspecified => panic!("not a domain"),
        }
    }

    #[test]
    fn registry_is_exactly_the_ratified_120_operations_and_descriptor() {
        assert_eq!(OPERATION_COUNT, 120);
        let contract: serde_json::Value =
            serde_json::from_str(include_str!("../../../proto/axis_link_v1_contract.json"))
                .unwrap();
        let rows = contract["operations"].as_array().unwrap();
        assert_eq!(rows.len(), OPERATION_COUNT);
        let descriptor = FileDescriptorSet::decode(
            include_bytes!("../../../proto/generated/axis_link_v1_descriptor.bin").as_slice(),
        )
        .unwrap();
        let operation_enum = descriptor
            .file
            .iter()
            .find(|file| file.name.as_deref() == Some("axis_link_v1.proto"))
            .unwrap()
            .enum_type
            .iter()
            .find(|enumeration| enumeration.name.as_deref() == Some("OperationCode"))
            .unwrap();
        assert_eq!(operation_enum.value.len(), OPERATION_COUNT + 1);
        let mut seen = BTreeSet::new();
        for (row, meta) in rows.iter().zip(OPERATIONS.iter()) {
            assert!(seen.insert(meta.operation));
            assert_eq!(row["name"], meta.operation.as_str_name());
            assert_eq!(row["capability"], meta.capability.as_str_name());
            assert_eq!(row["domain"], meta.domain.as_str_name());
            assert_eq!(row["result"], meta.result_code.as_str_name());
            assert_eq!(row["idempotent"], meta.idempotent);
            assert_eq!(row["deadline_ms"], meta.max_deadline_ms);
            assert_eq!(row["commit_point"], meta.commit.contract_text());
            assert_eq!(
                row["mutation_policy"],
                match meta.mutation {
                    MutationPolicy::Required => "required",
                    MutationPolicy::Optional => "optional",
                    MutationPolicy::Forbidden => "forbidden",
                },
                "{} mutation policy drift",
                meta.operation.as_str_name()
            );
            assert_eq!(row["arguments"], meta.argument.contract_text());
            assert_eq!(row["result_value"], meta.result.contract_text());
            assert_eq!(
                row["argument_fields"],
                serde_json::json!(meta.argument_fields())
            );
            let allowed_errors: Vec<_> = meta
                .allowed_errors()
                .iter()
                .map(generated::ErrorCode::as_str_name)
                .collect();
            assert_eq!(row["allowed_errors"], serde_json::json!(allowed_errors));
            assert_eq!(row["handoff"], meta.handoff().contract_text());
            let roles: Vec<_> = meta.roles.iter().map(Role::as_str_name).collect();
            assert_eq!(row["roles"], serde_json::json!(roles));
            assert!(meta
                .argument
                .matches(Some(&argument(meta.argument, meta.operation))));
            let operation_result = result(meta.operation);
            assert!(
                super::super::operation::validate_result(meta, &operation_result),
                "invalid generated result for {}",
                meta.operation.as_str_name()
            );
            assert_eq!(metadata(meta.operation), Some(meta));
        }
    }

    #[test]
    fn registry_authorization_and_handler_mapping_are_total() {
        for role in [
            Role::FullApp,
            Role::TerminalControl,
            Role::TerminalObserve,
            Role::Automation,
        ] {
            let id = [role as u8; 16];
            let (runtime, _) = runtime_with(role, id, role as u8);
            let attachment = runtime.services.attachments.attachment(&id).unwrap();
            for meta in &OPERATIONS {
                assert_eq!(
                    attachment.authorize_operation(meta.operation).is_ok(),
                    meta.roles.contains(&role),
                    "{} {role:?}",
                    meta.operation.as_str_name()
                );
            }
        }
    }

    #[test]
    fn link_streams_reports_authoritative_local_counters() {
        let id = [49; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 49);
        while runtime.writer_dequeue(id).is_some() {}
        let stream_id = runtime
            .publish_graphics(
                id,
                vec![graphics_blob("observability", b"abc".to_vec())],
                graphics_baseline("observability"),
            )
            .unwrap()[0];
        let _ = dequeue_without_peer_catalog_delta(&mut runtime, id);
        let _ = dequeue_envelope(&mut runtime, id);
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Accept(generated::StreamAccept {
                    stream_id,
                    initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                }),
            )
            .unwrap();
        let _ = dequeue_without_peer_catalog_delta(&mut runtime, id);
        let delivered = handle_and_dequeue(
            &mut runtime,
            id,
            request(OperationCode::OperationLinkStreams, 1),
        );
        let Some(response::Outcome::Result(generated::OperationResult {
            value: Some(operation_result::Value::LinkStreams(catalog)),
            ..
        })) = delivered[0].response.outcome.as_ref()
        else {
            panic!("typed link stream catalog")
        };
        assert_eq!(catalog.streams.len(), 1);
        let stream = &catalog.streams[0];
        assert_eq!(stream.stream_id, stream_id);
        assert_eq!(stream.bytes_sent, 3);
        assert_eq!(stream.bytes_received, 0);
        assert_eq!(
            stream.credit_available,
            super::super::stream::DEFAULT_STREAM_CREDIT - 3
        );
    }

    #[test]
    fn link_events_preserves_record_time_and_origin_and_redacts_runtime_audit() {
        let id = [50; 16];
        let (mut runtime, clock) = runtime_with(Role::FullApp, id, 50);
        runtime.services.audit_for(
            Some(id),
            RuntimeAudit::SensitiveEffect {
                request_id: 91,
                operation: OperationCode::OperationBrowserOpen,
                context: SensitiveAuditContext {
                    principal_ref: [0xa1; 32],
                    workspace_id: "clipboard=file browser=https://secret/?q=x#f env=TOKEN nonce=N artifact=A args=R".into(),
                    pane_id: "secret-pane".into(),
                    ownership_generation: 77,
                    target_attachment_id: [0xb2; 16],
                    capability: Capability::BrowserOpen,
                },
                outcome: SensitiveAuditOutcome::Denied(
                    generated::ErrorCode::PermissionDenied,
                ),
            },
        );
        clock.advance(7);
        runtime.services.audit(RuntimeAudit::TerminalInputRejected {
            pane_id: "second-secret-pane".into(),
            ownership_generation: 88,
        });
        let delivered = handle_and_dequeue(
            &mut runtime,
            id,
            request(OperationCode::OperationLinkEvents, 1),
        );
        let Some(response::Outcome::Result(generated::OperationResult {
            value: Some(operation_result::Value::LinkEvents(catalog)),
            ..
        })) = delivered[0].response.outcome.as_ref()
        else {
            panic!("typed link event catalog")
        };
        assert_eq!(catalog.events.len(), 2);
        assert_eq!(catalog.events[0].timestamp_unix_millis, 0);
        assert_eq!(catalog.events[0].attachment_id, id);
        assert_eq!(catalog.events[0].outcome, "sensitive_effect_denied");
        assert_eq!(catalog.events[1].timestamp_unix_millis, 7);
        assert!(catalog.events[1].attachment_id.is_empty());
        let encoded = serde_json::to_string(&catalog).unwrap();
        for canary in [
            "secret-pane",
            "clipboard",
            "https://secret/?q=x#f",
            "TOKEN",
            "nonce=N",
            "artifact=A",
            "args=R",
        ] {
            assert!(!encoded.contains(canary), "leaked {canary}");
        }
    }

    #[test]
    fn link_events_redacts_actual_sensitive_operation_paths() {
        use generated::stream_open::Purpose;

        let id = [59; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 59);
        install_focused_target(&mut runtime, true);
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 7,
                principal: VerifiedPrincipal::test_unix(1000),
                active_attachment_id: id,
                foreground: true,
            })
            .unwrap();

        let clipboard = "CANARY_CLIPBOARD_SECRET";
        runtime
            .begin_server_client_effect(
                id,
                generated::client_effect::Effect::Clipboard(generated::ClipboardRequest {
                    media_class: generated::ClipboardMediaClass::Text as i32,
                    offer: Some(generated::ClipboardOffer {
                        text: Some(clipboard.into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                Capability::ClipboardWriteText,
            )
            .unwrap();
        let browser = "https://example.invalid/path?CANARY_BROWSER_QUERY#CANARY_BROWSER_FRAGMENT";
        runtime
            .begin_server_client_effect(
                id,
                generated::client_effect::Effect::BrowserOpen(generated::BrowserTarget {
                    url: browser.into(),
                    workspace_id: "workspace".into(),
                    pane_id: "pane".into(),
                    ownership_generation: 7,
                    target_attachment_id: id.to_vec(),
                }),
                Capability::BrowserOpen,
            )
            .unwrap();

        let nonce_issue = runtime
            .issue_reconnect_nonce(
                id,
                vec![9; 16],
                "CANARY_NONCE_CONTEXT".into(),
                &mut TestRng(8),
            )
            .unwrap();
        let nonce_json = serde_json::to_value(&nonce_issue).unwrap();
        let nonce = nonce_json["nonce"].as_str().unwrap().to_owned();

        let artifact = b"CANARY_ARTIFACT_BYTES";
        runtime
            .install_stream_storage(Box::new(ExportingMemoryStorage::default()))
            .unwrap();
        transfer_artifact(&mut runtime, id, 1, "CANARY_ARTIFACT_ID", artifact, 1);

        let file_media_type = "application/x-canary-file-secret";
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 200,
                    direction: generated::StreamDirection::ServerToClient as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::FileObject(generated::FileObjectPurpose {
                        object_id: "f".repeat(64),
                        media_type: file_media_type.into(),
                        declared_size: 1,
                        sha256: Sha256::digest(b"f").to_vec(),
                    })),
                }),
            )
            .unwrap();

        let mut start = request(OperationCode::OperationAgentStart, 700);
        let mut api = default_api_arguments(OperationCode::OperationAgentStart);
        api.value = Some(generated::api_operation_arguments::Value::AgentStart(
            generated::ApiRequestAgentStartParams {
                argv: vec!["CANARY_ARG_SECRET".into()],
                env: [("CANARY_ENV_KEY".into(), "CANARY_ENV_VALUE".into())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        ));
        start.arguments = Some(generated::OperationArguments {
            value: Some(operation_arguments::Value::Api(api)),
        });
        let _ = runtime.handle_request(id, start);
        while runtime.writer_dequeue(id).is_some() {}

        let catalog = link_events_catalog(&mut runtime, id, 701);
        let encoded = serde_json::to_string(&catalog).unwrap();
        for canary in [
            clipboard,
            browser,
            "CANARY_BROWSER_QUERY",
            "CANARY_BROWSER_FRAGMENT",
            "CANARY_NONCE_CONTEXT",
            nonce.as_str(),
            "CANARY_ARTIFACT_BYTES",
            "CANARY_ARTIFACT_ID",
            file_media_type,
            "CANARY_ARG_SECRET",
            "CANARY_ENV_KEY",
            "CANARY_ENV_VALUE",
            "CAPABILITY_CLIPBOARD_WRITE_TEXT",
        ] {
            assert!(!encoded.contains(canary), "leaked {canary}");
        }
    }

    #[test]
    fn link_doctor_reports_healthy_and_bounded_accounting_failures() {
        let id = [51; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 51);
        let delivered = handle_and_dequeue(
            &mut runtime,
            id,
            request(OperationCode::OperationLinkDoctor, 1),
        );
        let Some(response::Outcome::Result(generated::OperationResult {
            value: Some(operation_result::Value::LinkDoctor(report)),
            ..
        })) = delivered[0].response.outcome.as_ref()
        else {
            panic!("typed link doctor report")
        };
        assert!(report.healthy);
        assert!(report.failures.is_empty());

        runtime
            .services
            .attachment_runtime
            .get_mut(&id)
            .unwrap()
            .staged_bytes = MAX_STAGED_BYTES_PER_ATTACHMENT + 1;
        runtime.services.aggregate_staged_bytes = MAX_STAGED_BYTES_PER_ATTACHMENT + 1;
        runtime.services.aggregate_staged_objects = 1;
        let delivered = handle_and_dequeue(
            &mut runtime,
            id,
            request(OperationCode::OperationLinkDoctor, 2),
        );
        let Some(response::Outcome::Result(generated::OperationResult {
            value: Some(operation_result::Value::LinkDoctor(report)),
            ..
        })) = delivered[0].response.outcome.as_ref()
        else {
            panic!("typed link doctor report")
        };
        assert!(!report.healthy);
        assert!(report.failures.iter().any(|failure| {
            failure.code == generated::ErrorCode::ResourceExhausted as i32
                && failure.detail == "attachment staged byte bound exceeded"
        }));
        assert!(report
            .failures
            .iter()
            .any(|failure| failure.detail == "server accounting drift"));
    }

    #[test]
    fn link_doctor_accepts_draining_and_nonce_backed_provisional_attachments() {
        let id = [52; 16];
        let monitor = [57; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 52);
        add_attachment(&mut runtime, Role::FullApp, monitor, 57);
        let issue = runtime
            .issue_reconnect_nonce(id, vec![9; 16], "next".into(), &mut TestRng(1))
            .unwrap();
        runtime.services.attachments.drain_for_test(id).unwrap();
        runtime
            .services
            .attachment_runtime
            .get_mut(&id)
            .unwrap()
            .drain_state();
        let report = doctor_report(&mut runtime, monitor, 1);
        assert!(report.healthy, "{:?}", report.failures);

        let provisional_id = [53; 16];
        let verified = VerifiedPrincipal::test_unix(1000);
        runtime
            .admit_attachment(provisional_id, verified.clone())
            .unwrap();
        let mut value = hello(Role::FullApp, 53);
        value.reconnect = Some(generated::ReconnectProof {
            nonce: issue.nonce,
            session_id: issue.session_id,
            destination_server_lineage: issue.destination_server_lineage,
            target_context_id: issue.target_context_id,
        });
        runtime
            .negotiate_attachment(
                provisional_id,
                &value,
                &verified,
                generated::LinkLimits::default(),
            )
            .unwrap();
        let report = doctor_report(&mut runtime, monitor, 2);
        assert!(report.healthy, "{:?}", report.failures);

        runtime.services.attachments.nonces.clear();
        let report = doctor_report(&mut runtime, monitor, 3);
        assert!(report.failures.iter().any(|failure| {
            failure.detail == "provisional attachment missing reconnect authority"
        }));
    }

    #[test]
    fn link_doctor_reports_identity_nonce_and_cleanup_failures() {
        let id = [54; 16];
        let drift = [55; 16];
        let (mut runtime, clock) = runtime_with(Role::FullApp, id, 54);
        add_attachment(&mut runtime, Role::TerminalObserve, drift, 55);
        let drift_runtime = runtime.services.attachment_runtime.remove(&drift).unwrap();
        let report = doctor_report(&mut runtime, id, 1);
        assert!(report
            .failures
            .iter()
            .any(|failure| failure.detail == "attachment manager record missing runtime"));

        runtime.services.attachments.close_at(drift, clock.now_ms());
        runtime
            .services
            .attachment_runtime
            .insert(drift, drift_runtime);
        runtime
            .issue_reconnect_nonce(id, vec![9; 16], "next".into(), &mut TestRng(2))
            .unwrap();
        clock.advance(RECONNECT_TTL.as_millis() as u64);
        runtime
            .services
            .attachments
            .inject_cleanup_diagnostics_for_test(id, true, true);
        let report = doctor_report(&mut runtime, id, 2);
        for detail in [
            "attachment runtime missing manager record",
            "expired reconnect nonce retained",
            "attachment cleanup pending",
            "attachment cleanup forced",
        ] {
            assert!(
                report
                    .failures
                    .iter()
                    .any(|failure| failure.detail == detail),
                "missing {detail}"
            );
        }
        runtime
            .services
            .attachments
            .clear_cleanup_diagnostics_for_test();
    }

    #[test]
    fn link_doctor_accepts_unactivated_update_sequences() {
        let id = [57; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 57);
        let mut snapshots: Vec<_> = {
            let state = runtime.services.state.lock().unwrap();
            DOMAINS
                .into_iter()
                .map(|domain| state.snapshot(domain).unwrap())
                .collect()
        };
        let update = snapshots
            .iter_mut()
            .find(|snapshot| snapshot.domain == Domain::UpdateStatus as i32)
            .unwrap();
        update.value = Some(snapshot::Value::UpdateStatus(
            generated::UpdateStatusState {
                active: None,
                activated_sequences: vec![
                    generated::ActivatedSequence {
                        channel: "stable".into(),
                        highest_sequence: 0,
                    },
                    generated::ActivatedSequence {
                        channel: "preview".into(),
                        highest_sequence: 0,
                    },
                ],
            },
        ));
        let server_instance_id = runtime.services.state.lock().unwrap().server_instance_id();
        *runtime.services.state.lock().unwrap() =
            RuntimeState::from_snapshots(server_instance_id, snapshots).unwrap();

        let report = doctor_report(&mut runtime, id, 1);
        assert!(report.healthy, "unexpected failures: {:?}", report.failures);
    }

    #[test]
    fn link_doctor_rejects_malformed_update_status() {
        let id = [56; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 56);
        let mut snapshots: Vec<_> = {
            let state = runtime.services.state.lock().unwrap();
            DOMAINS
                .into_iter()
                .map(|domain| state.snapshot(domain).unwrap())
                .collect()
        };
        let update = snapshots
            .iter_mut()
            .find(|snapshot| snapshot.domain == Domain::UpdateStatus as i32)
            .unwrap();
        update.value = Some(snapshot::Value::UpdateStatus(
            generated::UpdateStatusState {
                active: Some(generated::UpdateTransaction {
                    phase: generated::UpdatePhase::Owned as i32,
                    participant_attachment_ids: vec![vec![0; 16], vec![0; 16]],
                    ..Default::default()
                }),
                activated_sequences: vec![
                    generated::ActivatedSequence {
                        channel: String::new(),
                        highest_sequence: 0,
                    },
                    generated::ActivatedSequence {
                        channel: String::new(),
                        highest_sequence: 0,
                    },
                ],
            },
        ));
        let server_instance_id = runtime.services.state.lock().unwrap().server_instance_id();
        *runtime.services.state.lock().unwrap() =
            RuntimeState::from_snapshots(server_instance_id, snapshots).unwrap();
        let report = doctor_report(&mut runtime, id, 1);
        for detail in [
            "active update transaction id empty",
            "active update signed manifest missing",
            "active update participant id invalid",
            "active update runnable verification missing",
            "owned update owner flags invalid",
            "activated update sequence invalid",
        ] {
            assert!(
                report
                    .failures
                    .iter()
                    .any(|failure| failure.detail == detail),
                "missing {detail}"
            );
        }
    }

    #[test]
    fn attachment_record_is_single_lifecycle_authority_without_client_presentation() {
        let id = [47; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 47);
        runtime.services.assert_lifecycle_indexes(id);

        let _ = handle_and_dequeue(&mut runtime, id, request(OperationCode::OperationPing, 1));
        runtime.services.assert_lifecycle_indexes(id);
        assert_eq!(runtime.disconnect(id), 0);
        assert!(!runtime.services.attachment_runtime.contains_key(&id));
    }

    #[test]
    fn writer_dequeue_is_the_only_terminal_delivery_and_releases_accounting() {
        struct Effect;
        impl OperationService for Effect {
            fn handle_browser_open(
                &self,
                _: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationBrowserOpen,
                )))
            }
        }

        let id = [48; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 48);
        runtime.register_operation_service(Arc::new(Effect));
        runtime
            .services
            .attachment_runtime
            .get_mut(&id)
            .unwrap()
            .drain_state();
        let mut browser = request(OperationCode::OperationBrowserOpen, 1);
        browser.arguments = Some(browser_arguments(id.to_vec()));
        assert_eq!(
            runtime.handle_request(id, browser),
            RequestDispatch::Queued { terminal_count: 1 }
        );
        let attachment = runtime.services.attachment_runtime.get(&id).unwrap();
        assert_eq!(attachment.scheduler.reliable_usage().0, 1);
        assert_eq!(attachment.scheduler.reserve_usage().0, 0);

        let bytes = runtime.writer_dequeue(id).expect("queued terminal frame");
        let envelope = decode_envelope(&bytes).unwrap();
        assert!(matches!(
            envelope.body,
            Some(generated::envelope::Body::Response(Response {
                committed: true,
                ..
            }))
        ));
        assert_eq!(
            runtime
                .services
                .attachment_runtime
                .get(&id)
                .unwrap()
                .scheduler
                .reliable_usage(),
            (0, 0)
        );
    }

    #[test]
    fn scheduled_operation_is_pending_revalidated_and_completed_once() {
        struct Scheduled;
        impl OperationService for Scheduled {
            fn handle_agent_list(
                &self,
                context: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::scheduled(OperationKey {
                    attachment_id: context.authority.attachment_id,
                    request_id: context.request_id,
                }))
            }

            fn handle_browser_open(
                &self,
                context: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::scheduled(OperationKey {
                    attachment_id: context.authority.attachment_id,
                    request_id: context.request_id,
                }))
            }
        }

        let id = [50; 16];
        let key = OperationKey {
            attachment_id: id,
            request_id: 1,
        };
        let (mut runtime, clock) = runtime_with(Role::FullApp, id, 50);
        runtime.register_operation_service(Arc::new(Scheduled));

        assert_eq!(
            runtime.handle_request(id, request(OperationCode::OperationAgentList, 1)),
            RequestDispatch::Pending
        );
        assert_eq!(runtime.validate_scheduled_operation(key), Ok(()));
        assert_eq!(
            runtime.complete_operation(
                key,
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationAgentList
                )))
            ),
            1
        );
        assert_eq!(
            runtime.complete_operation(key, Err(generated::ErrorCode::Internal)),
            0
        );
        assert_eq!(dequeue_responses(&mut runtime, id).len(), 1);

        let cancelled = OperationKey {
            attachment_id: id,
            request_id: 2,
        };
        assert_eq!(
            runtime.handle_request(id, request(OperationCode::OperationAgentList, 2)),
            RequestDispatch::Pending
        );
        assert_eq!(runtime.cancel_request(id, 2), 1);
        assert_eq!(
            runtime.validate_scheduled_operation(cancelled),
            Err(generated::ErrorCode::Cancelled)
        );
        assert_eq!(
            runtime.complete_operation(
                cancelled,
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationAgentList
                )))
            ),
            0
        );

        let expired = OperationKey {
            attachment_id: id,
            request_id: 3,
        };
        assert_eq!(
            runtime.handle_request(id, request(OperationCode::OperationAgentList, 3)),
            RequestDispatch::Pending
        );
        clock.advance(
            metadata(OperationCode::OperationAgentList)
                .expect("registered operation")
                .max_deadline_ms
                .into(),
        );
        assert_eq!(
            runtime.validate_scheduled_operation(expired),
            Err(generated::ErrorCode::DeadlineExceeded)
        );

        let (mut runtime, _) = runtime_with(Role::FullApp, id, 51);
        runtime.register_operation_service(Arc::new(Scheduled));
        let sensitive = OperationKey {
            attachment_id: id,
            request_id: 4,
        };
        let mut browser = request(OperationCode::OperationBrowserOpen, 4);
        browser.arguments = Some(browser_arguments(id.to_vec()));
        assert_eq!(
            runtime.handle_request(id, browser),
            RequestDispatch::Pending
        );
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 2,
                principal: VerifiedPrincipal::test_unix(1000),
                active_attachment_id: id,
                foreground: true,
            })
            .unwrap();
        assert_eq!(
            runtime.validate_scheduled_operation(sensitive),
            Err(generated::ErrorCode::PermissionDenied)
        );
    }

    #[test]
    fn temporal_wait_cancel_and_deadline_release_resources_exactly_once() {
        struct Scheduled;
        impl OperationService for Scheduled {
            fn handle_events_wait(
                &self,
                context: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::scheduled(OperationKey {
                    attachment_id: context.authority.attachment_id,
                    request_id: context.request_id,
                }))
            }
        }

        let id = [49; 16];
        let (mut runtime, clock) = runtime_with(Role::FullApp, id, 49);
        runtime.register_operation_service(Arc::new(Scheduled));
        let wait_request = |request_id| {
            let mut request = request(OperationCode::OperationEventsWait, request_id);
            request.arguments = Some(generated::OperationArguments {
                value: Some(operation_arguments::Value::Api(
                    generated::ApiOperationArguments {
                        value: Some(generated::api_operation_arguments::Value::EventsWait(
                            generated::ApiRequestEventsWaitParams {
                                match_event: Some(generated::ApiRequestEventMatch {
                                    value: Some(
                                        generated::api_request_event_match::Value::PaneExited(
                                            generated::ApiRequestEventMatchPaneExited {
                                                pane_id: Some("pane".into()),
                                            },
                                        ),
                                    ),
                                }),
                                timeout_ms: Some(30_000),
                            },
                        )),
                        authority: None,
                    },
                )),
            });
            request
        };

        let first = OperationKey {
            attachment_id: id,
            request_id: 1,
        };
        assert_eq!(
            runtime.handle_request(id, wait_request(1)),
            RequestDispatch::Pending
        );
        let (_, cancelled_receiver) = runtime.begin_event_wait(first, Domain::Panes).unwrap();
        assert_eq!(runtime.services.pending_event_waits.len(), 1);
        assert_eq!(runtime.cancel_request(id, 1), 1);
        assert!(runtime.services.pending_event_waits.is_empty());
        assert_eq!(
            cancelled_receiver.recv_until(Instant::now() + std::time::Duration::from_secs(1)),
            Err(generated::ErrorCode::Cancelled)
        );
        let cancelled = dequeue_responses(&mut runtime, id);
        assert!(matches!(
            cancelled.as_slice(),
            [Delivery { response, .. }]
                if error_code(response) == generated::ErrorCode::Cancelled
        ));
        assert_eq!(runtime.cancel_request(id, 1), 0);
        assert!(dequeue_responses(&mut runtime, id).is_empty());

        let second = OperationKey {
            attachment_id: id,
            request_id: 2,
        };
        assert_eq!(
            runtime.handle_request(id, wait_request(2)),
            RequestDispatch::Pending
        );
        let (_, deadline_receiver) = runtime.begin_event_wait(second, Domain::Panes).unwrap();
        assert_eq!(runtime.services.pending_event_waits.len(), 1);
        clock.advance(30_000);
        assert_eq!(runtime.poll_timers(), 1);
        assert!(runtime.services.pending_event_waits.is_empty());
        assert_eq!(
            deadline_receiver.recv_until(Instant::now() + std::time::Duration::from_secs(1)),
            Err(generated::ErrorCode::Cancelled)
        );
        let expired = dequeue_responses(&mut runtime, id);
        assert!(matches!(
            expired.as_slice(),
            [Delivery { response, .. }]
                if error_code(response) == generated::ErrorCode::DeadlineExceeded
        ));
        assert_eq!(
            runtime.complete_operation(second, Err(generated::ErrorCode::Internal)),
            0
        );
        assert!(dequeue_responses(&mut runtime, id).is_empty());
    }

    #[test]
    fn clipboard_effect_results_require_the_exact_offer_class_and_capability() {
        let text = generated::ClipboardOffer {
            text: Some(String::new()),
            ..Default::default()
        };
        assert!(clipboard_result_valid(
            OperationCode::OperationClipboardReadText,
            Capability::ClipboardReadText,
            &text
        ));
        assert!(clipboard_result_valid(
            OperationCode::OperationClipboardContentRequestText,
            Capability::ClipboardReadText,
            &text
        ));
        assert!(!clipboard_result_valid(
            OperationCode::OperationClipboardReadText,
            Capability::ClipboardReadMedia,
            &text
        ));

        let media = generated::ClipboardOffer {
            object_id: "a".repeat(64),
            media_type: "image/webp".into(),
            declared_size: 1,
            sha256: vec![3; 32],
            text: None,
        };
        assert!(clipboard_result_valid(
            OperationCode::OperationClipboardReadMedia,
            Capability::ClipboardReadMedia,
            &media
        ));
        assert!(clipboard_result_valid(
            OperationCode::OperationClipboardContentRequestMedia,
            Capability::ClipboardReadMedia,
            &media
        ));
        assert!(!clipboard_result_valid(
            OperationCode::OperationClipboardReadText,
            Capability::ClipboardReadText,
            &media
        ));
    }

    #[test]
    fn owner_routed_title_and_notification_report_no_exact_foreground_owner() {
        struct Scheduled;
        impl OperationService for Scheduled {
            fn handle_operation(
                &self,
                context: &RequestContext,
                _: OperationCode,
                _: generated::OperationArguments,
            ) -> ServiceDispatch {
                Ok(ServiceCompletion::scheduled(OperationKey {
                    attachment_id: context.authority.attachment_id,
                    request_id: context.request_id,
                }))
            }
        }

        let id = [48; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 48);
        install_focused_target(&mut runtime, true);
        runtime.register_operation_service(Arc::new(Scheduled));

        let title_key = OperationKey {
            attachment_id: id,
            request_id: 1,
        };
        let mut title = request(OperationCode::OperationClientWindowTitleSet, 1);
        title.arguments = Some(owner_effect_arguments(
            OperationCode::OperationClientWindowTitleSet,
            None,
        ));
        assert_eq!(runtime.handle_request(id, title), RequestDispatch::Pending);
        assert_eq!(
            runtime.owner_effect_target(title_key, "workspace", "pane", 7, None),
            Ok(None)
        );
        assert_eq!(
            runtime.complete_operation(title_key, Err(generated::ErrorCode::PermissionDenied)),
            1
        );
        let _ = dequeue_responses(&mut runtime, id);

        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 7,
                principal: VerifiedPrincipal::test_unix(1000),
                active_attachment_id: id,
                foreground: false,
            })
            .unwrap();
        let notification_key = OperationKey {
            attachment_id: id,
            request_id: 2,
        };
        let mut notification = request(OperationCode::OperationNotificationShow, 2);
        notification.arguments = Some(owner_effect_arguments(
            OperationCode::OperationNotificationShow,
            Some(id.to_vec()),
        ));
        assert_eq!(
            runtime.handle_request(id, notification),
            RequestDispatch::Pending
        );
        assert_eq!(
            runtime.owner_effect_target(notification_key, "workspace", "pane", 7, Some(id)),
            Ok(None)
        );
    }

    #[test]
    fn title_and_notification_succeed_only_after_exact_client_effect_completion() {
        struct Scheduled;
        impl OperationService for Scheduled {
            fn handle_operation(
                &self,
                context: &RequestContext,
                _: OperationCode,
                _: generated::OperationArguments,
            ) -> ServiceDispatch {
                Ok(ServiceCompletion::scheduled(OperationKey {
                    attachment_id: context.authority.attachment_id,
                    request_id: context.request_id,
                }))
            }
        }

        let id = [47; 16];
        let other = [49; 16];
        let principal = VerifiedPrincipal::test_unix(1000);
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 47);
        install_focused_target(&mut runtime, true);
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 7,
                principal: principal.clone(),
                active_attachment_id: id,
                foreground: true,
            })
            .unwrap();
        runtime.register_operation_service(Arc::new(Scheduled));

        for (request_id, operation, effect) in [
            (
                1,
                OperationCode::OperationClientWindowTitleSet,
                generated::client_effect::Effect::WindowTitle(generated::WindowTitle {
                    title: Some("title".into()),
                }),
            ),
            (
                2,
                OperationCode::OperationNotificationShow,
                generated::client_effect::Effect::Notification(generated::Notification {
                    title: "notice".into(),
                    body: String::new(),
                    level: "none".into(),
                }),
            ),
        ] {
            let key = OperationKey {
                attachment_id: id,
                request_id,
            };
            let mut request = request(operation, request_id);
            request.arguments = Some(owner_effect_arguments(operation, Some(id.to_vec())));
            assert_eq!(
                runtime.handle_request(id, request),
                RequestDispatch::Pending
            );
            runtime
                .begin_client_effect(
                    key,
                    generated::ClientEffect {
                        request_id,
                        initiating_principal: Some(principal.proto()),
                        workspace_id: "workspace".into(),
                        pane_id: "pane".into(),
                        ownership_generation: 7,
                        target_attachment_id: id.to_vec(),
                        required_capability: Capability::RuntimeMutate as i32,
                        effect: Some(effect),
                    },
                    ServiceCompletion::result(result(operation)),
                )
                .unwrap();
            assert!(dequeue_responses(&mut runtime, id).is_empty());
            let completion = generated::ClientEffectResult {
                request_id,
                outcome: Some(generated::client_effect_result::Outcome::Success(
                    generated::EmptyResult {},
                )),
            };
            assert_eq!(runtime.complete_client_effect(other, completion.clone()), 0);
            assert!(dequeue_responses(&mut runtime, id).is_empty());
            assert_eq!(runtime.complete_client_effect(id, completion), 1);
            assert_eq!(dequeue_responses(&mut runtime, id).len(), 1);
        }
    }

    #[test]
    fn client_effect_is_exactly_correlated_and_enqueue_is_the_commit_fence() {
        struct Scheduled;
        impl OperationService for Scheduled {
            fn handle_browser_open(
                &self,
                context: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::scheduled(OperationKey {
                    attachment_id: context.authority.attachment_id,
                    request_id: context.request_id,
                }))
            }
        }

        let id = [51; 16];
        let other = [52; 16];
        let key = OperationKey {
            attachment_id: id,
            request_id: 1,
        };
        let (mut runtime, clock) = runtime_with(Role::FullApp, id, 51);
        runtime.register_operation_service(Arc::new(Scheduled));
        let mut browser_request = request(OperationCode::OperationBrowserOpen, 1);
        browser_request.arguments = Some(browser_arguments(id.to_vec()));
        assert_eq!(
            runtime.handle_request(id, browser_request),
            RequestDispatch::Pending
        );
        let principal = runtime
            .services
            .attachments
            .verified_principal(&id)
            .unwrap()
            .proto();
        let effect = generated::ClientEffect {
            request_id: 1,
            initiating_principal: Some(principal),
            workspace_id: "workspace".into(),
            pane_id: "pane".into(),
            ownership_generation: 1,
            target_attachment_id: id.to_vec(),
            required_capability: Capability::BrowserOpen as i32,
            effect: Some(generated::client_effect::Effect::BrowserOpen(
                generated::BrowserTarget {
                    url: "https://example.invalid".into(),
                    workspace_id: "workspace".into(),
                    pane_id: "pane".into(),
                    ownership_generation: 1,
                    target_attachment_id: id.to_vec(),
                },
            )),
        };
        runtime
            .begin_client_effect(
                key,
                effect.clone(),
                ServiceCompletion::result(result(OperationCode::OperationBrowserOpen)),
            )
            .unwrap();
        let outbound = (0..32)
            .find_map(|_| {
                let bytes = runtime.writer_dequeue(id)?;
                let envelope = decode_envelope(&bytes).ok()?;
                matches!(
                    envelope.body.as_ref(),
                    Some(generated::envelope::Body::ClientEffect(_))
                )
                .then_some(envelope)
            })
            .expect("client effect was not scheduled for the attachment");
        assert!(matches!(
            outbound.body,
            Some(generated::envelope::Body::ClientEffect(_))
        ));
        let success = generated::ClientEffectResult {
            request_id: 1,
            outcome: Some(generated::client_effect_result::Outcome::Success(
                generated::EmptyResult {},
            )),
        };
        assert_eq!(runtime.complete_client_effect(other, success.clone()), 0);
        assert_eq!(runtime.complete_client_effect(id, success.clone()), 1);
        assert_eq!(runtime.complete_client_effect(id, success), 0);
        assert_eq!(dequeue_responses(&mut runtime, id).len(), 1);

        let mut cancelled = request(OperationCode::OperationBrowserOpen, 2);
        cancelled.arguments = Some(browser_arguments(id.to_vec()));
        assert_eq!(
            runtime.handle_request(id, cancelled),
            RequestDispatch::Pending
        );
        let mut cancelled_effect = effect;
        cancelled_effect.request_id = 2;
        runtime
            .begin_client_effect(
                OperationKey {
                    attachment_id: id,
                    request_id: 2,
                },
                cancelled_effect,
                ServiceCompletion::result(result(OperationCode::OperationBrowserOpen)),
            )
            .unwrap();
        assert_eq!(runtime.cancel_request(id, 2), 0);
        assert_eq!(runtime.services.pending_client_effects.len(), 1);
        assert_eq!(runtime.services.client_effect_correlations.len(), 1);
        assert!(runtime.operation_pending(OperationKey {
            attachment_id: id,
            request_id: 2,
        }));
        clock.advance(60_000);
        runtime.poll_timers();
        assert!(runtime.operation_pending(OperationKey {
            attachment_id: id,
            request_id: 2,
        }));
        assert_eq!(
            runtime.complete_client_effect(
                id,
                generated::ClientEffectResult {
                    request_id: 2,
                    outcome: Some(generated::client_effect_result::Outcome::Success(
                        generated::EmptyResult {},
                    )),
                },
            ),
            1
        );
        assert!(runtime.services.pending_client_effects.is_empty());
        assert!(runtime.services.client_effect_correlations.is_empty());
        assert!(!runtime.operation_pending(OperationKey {
            attachment_id: id,
            request_id: 2,
        }));
    }

    #[test]
    fn link_client_effect_owner_correlation() {
        struct Scheduled;
        impl OperationService for Scheduled {
            fn handle_browser_open(
                &self,
                context: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::scheduled(OperationKey {
                    attachment_id: context.authority.attachment_id,
                    request_id: context.request_id,
                }))
            }
        }

        let requester = [53; 16];
        let owner = [54; 16];
        let principal = VerifiedPrincipal::test_unix(1000);
        let (mut runtime, _) = runtime_with(Role::Automation, requester, 53);
        install_focused_target(&mut runtime, true);
        runtime
            .services
            .attachments
            .admit(owner, principal.clone())
            .unwrap();
        runtime
            .services
            .attachments
            .client_hello(
                owner,
                &hello(Role::FullApp, 54),
                &principal,
                generated::LinkLimits::default(),
            )
            .unwrap();
        runtime.services.activate_attachment(owner, &[]).unwrap();
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 2,
                principal: principal.clone(),
                active_attachment_id: owner,
                foreground: true,
            })
            .unwrap();
        runtime.register_operation_service(Arc::new(Scheduled));

        let key = OperationKey {
            attachment_id: requester,
            request_id: 1,
        };
        let mut browser = request(OperationCode::OperationBrowserOpen, 1);
        browser.arguments = Some(browser_arguments(Vec::new()));
        if let Some(operation_arguments::Value::Api(arguments)) = browser
            .arguments
            .as_mut()
            .and_then(|value| value.value.as_mut())
        {
            let authority = arguments.authority.as_mut().unwrap();
            authority.target_attachment_id = None;
            authority.ownership_generation = Some(2);
        }
        assert!(super::super::operation::validate_arguments(
            metadata(OperationCode::OperationBrowserOpen).unwrap(),
            browser.arguments.as_ref().unwrap(),
        ));
        let dispatch = runtime.handle_request(requester, browser);
        assert_eq!(
            dispatch,
            RequestDispatch::Pending,
            "{:?}",
            dequeue_responses(&mut runtime, requester)
        );
        let negotiated = runtime
            .services
            .attachments
            .attachment(&owner)
            .unwrap()
            .negotiated()
            .unwrap();
        assert_eq!(Role::try_from(negotiated.role).ok(), Some(Role::FullApp));
        assert!(negotiated
            .capabilities
            .contains(&(Capability::BrowserOpen as i32)));
        assert_eq!(runtime.validate_scheduled_operation(key), Ok(()));
        assert_eq!(
            runtime
                .target_ownership_for_test("workspace", "pane")
                .unwrap()
                .unwrap()
                .generation,
            2
        );
        assert_eq!(
            runtime.owner_effect_target(key, "workspace", "pane", 2, None),
            Ok(Some((owner, 7)))
        );

        let effect = generated::ClientEffect {
            request_id: 1,
            initiating_principal: Some(principal.proto()),
            workspace_id: "workspace".into(),
            pane_id: "pane".into(),
            ownership_generation: 7,
            target_attachment_id: owner.to_vec(),
            required_capability: Capability::BrowserOpen as i32,
            effect: Some(generated::client_effect::Effect::BrowserOpen(
                generated::BrowserTarget {
                    url: "http://127.0.0.1/owner?canary=redacted#fragment".into(),
                    workspace_id: "workspace".into(),
                    pane_id: "pane".into(),
                    ownership_generation: 7,
                    target_attachment_id: owner.to_vec(),
                },
            )),
        };
        while runtime.writer_dequeue(requester).is_some() {}
        while runtime.writer_dequeue(owner).is_some() {}
        runtime
            .begin_client_effect(
                key,
                effect,
                ServiceCompletion::result(result(OperationCode::OperationBrowserOpen)),
            )
            .unwrap();
        assert!(runtime.writer_dequeue(requester).is_none());
        let outbound = (0..32)
            .find_map(|_| {
                let envelope = decode_envelope(&runtime.writer_dequeue(owner)?).ok()?;
                match envelope.body {
                    Some(generated::envelope::Body::ClientEffect(effect)) => Some(effect),
                    _ => None,
                }
            })
            .unwrap();
        assert_eq!(outbound.target_attachment_id, owner);
        assert_ne!(outbound.request_id, key.request_id);
        let completion = generated::ClientEffectResult {
            request_id: outbound.request_id,
            outcome: Some(generated::client_effect_result::Outcome::Success(
                generated::EmptyResult {},
            )),
        };
        assert_eq!(
            runtime.complete_client_effect(requester, completion.clone()),
            0
        );
        assert_eq!(runtime.complete_client_effect(owner, completion.clone()), 1);
        assert_eq!(runtime.complete_client_effect(owner, completion), 0);
        assert_eq!(dequeue_responses(&mut runtime, requester).len(), 1);
        assert!(runtime.services.client_effect_correlations.is_empty());
        let diagnostics = runtime
            .services
            .audit
            .lock()
            .unwrap()
            .iter()
            .map(observability_event)
            .collect::<Vec<_>>();
        assert!(!format!("{diagnostics:?}").contains("canary=redacted"));

        let mut retry = request(OperationCode::OperationBrowserOpen, 2);
        retry.arguments = Some(browser_arguments(Vec::new()));
        if let Some(operation_arguments::Value::Api(arguments)) = retry
            .arguments
            .as_mut()
            .and_then(|value| value.value.as_mut())
        {
            let authority = arguments.authority.as_mut().unwrap();
            authority.target_attachment_id = None;
            authority.ownership_generation = Some(2);
        }
        assert_eq!(
            runtime.handle_request(requester, retry),
            RequestDispatch::Pending
        );
        runtime
            .begin_client_effect(
                OperationKey {
                    attachment_id: requester,
                    request_id: 2,
                },
                generated::ClientEffect {
                    request_id: 2,
                    initiating_principal: Some(principal.proto()),
                    workspace_id: "workspace".into(),
                    pane_id: "pane".into(),
                    ownership_generation: 7,
                    target_attachment_id: owner.to_vec(),
                    required_capability: Capability::BrowserOpen as i32,
                    effect: Some(generated::client_effect::Effect::BrowserOpen(
                        generated::BrowserTarget {
                            url: "https://example.invalid".into(),
                            workspace_id: "workspace".into(),
                            pane_id: "pane".into(),
                            ownership_generation: 7,
                            target_attachment_id: owner.to_vec(),
                        },
                    )),
                },
                ServiceCompletion::result(result(OperationCode::OperationBrowserOpen)),
            )
            .unwrap();
        runtime.services.hard_close_without_drain(owner);
        let disconnected = dequeue_responses(&mut runtime, requester);
        assert!(matches!(
            disconnected.as_slice(),
            [Delivery { response, .. }]
                if matches!(response.outcome,
                    Some(generated::response::Outcome::Error(ref error))
                        if error.code == generated::ErrorCode::Unavailable as i32)
        ));
    }

    #[test]
    fn link_client_effect_owner_correlation_title_once() {
        let id = [44; 16];
        let other = [45; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 44);
        install_focused_target(&mut runtime, true);
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 7,
                principal: VerifiedPrincipal::test_unix(1000),
                active_attachment_id: id,
                foreground: true,
            })
            .unwrap();

        let first = runtime
            .begin_server_client_effect(
                id,
                generated::client_effect::Effect::WindowTitle(generated::WindowTitle {
                    title: Some("first".into()),
                }),
                Capability::RuntimeMutate,
            )
            .unwrap();
        assert!(first >= SERVER_EFFECT_REQUEST_ID_START);
        let coalesced = runtime
            .begin_server_client_effect(
                id,
                generated::client_effect::Effect::WindowTitle(generated::WindowTitle {
                    title: Some("latest".into()),
                }),
                Capability::RuntimeMutate,
            )
            .unwrap();
        assert_eq!(coalesced, first);
        assert!(matches!(
            runtime.prepare_request(
                id,
                Request {
                    request_id: first,
                    operation: OperationCode::OperationPing as i32,
                    deadline_ms: 1_000,
                    ..Default::default()
                }
            ),
            PrepareRequestOutcome::Pending
        ));

        let mut effect = None;
        while let Some(bytes) = runtime.writer_dequeue(id) {
            let envelope = decode_envelope(&bytes).unwrap();
            if let Some(generated::envelope::Body::ClientEffect(value)) = envelope.body {
                effect = Some(value);
                break;
            }
        }
        let effect = effect.expect("server effect");
        assert_eq!(effect.request_id, first);
        assert_eq!(effect.workspace_id, "workspace");
        assert_eq!(effect.pane_id, "pane");
        assert_eq!(effect.ownership_generation, 7);
        assert_eq!(effect.target_attachment_id, id);
        assert_eq!(
            effect.initiating_principal,
            Some(VerifiedPrincipal::test_unix(1000).proto())
        );

        let success = generated::ClientEffectResult {
            request_id: first,
            outcome: Some(generated::client_effect_result::Outcome::Success(
                generated::EmptyResult {},
            )),
        };
        assert_eq!(runtime.complete_client_effect(other, success.clone()), 0);
        assert_eq!(runtime.complete_client_effect(id, success.clone()), 1);
        assert_eq!(runtime.complete_client_effect(id, success), 0);
        assert_eq!(runtime.services.pending_server_client_effects.len(), 1);
        assert_ne!(
            runtime
                .services
                .pending_server_client_effects
                .keys()
                .next()
                .unwrap()
                .request_id,
            first
        );
        assert_eq!(runtime.disconnect(id), 0);
        assert!(runtime.services.pending_server_client_effects.is_empty());
    }

    #[test]
    fn link_client_effect_owner_correlation_notification_validation() {
        let id = [46; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 46);
        install_focused_target(&mut runtime, true);
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 9,
                principal: VerifiedPrincipal::test_unix(1000),
                active_attachment_id: id,
                foreground: true,
            })
            .unwrap();
        let clipboard = generated::client_effect::Effect::Clipboard(generated::ClipboardRequest {
            media_class: generated::ClipboardMediaClass::Text as i32,
            offer: Some(generated::ClipboardOffer {
                text: Some("copy".into()),
                ..Default::default()
            }),
            ..Default::default()
        });
        assert_eq!(
            runtime.begin_server_client_effect(id, clipboard.clone(), Capability::RuntimeMutate),
            Err(generated::ErrorCode::InvalidArgument)
        );
        assert_eq!(
            runtime.begin_server_client_effect(
                id,
                generated::client_effect::Effect::Notification(generated::Notification {
                    title: "unsafe\u{7}".into(),
                    body: String::new(),
                    level: "system".into(),
                }),
                Capability::RuntimeMutate,
            ),
            Err(generated::ErrorCode::InvalidArgument)
        );
        let request_id = runtime
            .begin_server_client_effect(id, clipboard, Capability::ClipboardWriteText)
            .unwrap();
        let effect = (0..32)
            .find_map(|_| {
                let envelope = decode_envelope(&runtime.writer_dequeue(id)?).ok()?;
                match envelope.body {
                    Some(generated::envelope::Body::ClientEffect(effect))
                        if effect.request_id == request_id =>
                    {
                        Some(effect)
                    }
                    _ => None,
                }
            })
            .expect("clipboard effect");
        let Some(generated::client_effect::Effect::Clipboard(request)) = effect.effect else {
            panic!("clipboard effect body")
        };
        assert_eq!(request.workspace_id, "workspace");
        assert_eq!(request.pane_id, "pane");
        assert_eq!(request.ownership_generation, 7);
        assert_eq!(request.target_attachment_id, id);
        assert_eq!(
            runtime.complete_client_effect(
                id,
                generated::ClientEffectResult {
                    request_id,
                    outcome: Some(generated::client_effect_result::Outcome::Success(
                        generated::EmptyResult {},
                    )),
                },
            ),
            1
        );

        let read_id = runtime
            .begin_server_client_effect(
                id,
                generated::client_effect::Effect::Clipboard(generated::ClipboardRequest {
                    media_class: generated::ClipboardMediaClass::Text as i32,
                    ..Default::default()
                }),
                Capability::ClipboardReadText,
            )
            .unwrap();
        assert_eq!(
            runtime.complete_client_effect(
                id,
                generated::ClientEffectResult {
                    request_id: read_id,
                    outcome: Some(generated::client_effect_result::Outcome::ClipboardOffer(
                        generated::ClipboardOffer {
                            text: Some("paste".into()),
                            ..Default::default()
                        },
                    )),
                },
            ),
            1
        );
        assert_eq!(
            runtime.take_server_clipboard_text(),
            Some(ServerClipboardTextCompletion {
                attachment_id: id,
                text: "paste".into(),
            })
        );

        let browser_id = runtime
            .begin_server_client_effect(
                id,
                generated::client_effect::Effect::BrowserOpen(generated::BrowserTarget {
                    url: "https://example.invalid".into(),
                    workspace_id: "workspace".into(),
                    pane_id: "pane".into(),
                    ownership_generation: 7,
                    target_attachment_id: id.to_vec(),
                }),
                Capability::BrowserOpen,
            )
            .unwrap();
        assert_eq!(
            runtime.complete_client_effect(
                id,
                generated::ClientEffectResult {
                    request_id: browser_id,
                    outcome: Some(generated::client_effect_result::Outcome::Success(
                        generated::EmptyResult {},
                    )),
                },
            ),
            1
        );
    }

    #[test]
    fn request_validation_quota_cancel_deadline_disconnect_and_commit_races() {
        let id = [3; 16];
        let (mut runtime, clock) = runtime_with(Role::FullApp, id, 3);
        let unsupported = Request {
            request_id: 1,
            operation: 999,
            deadline_ms: 1,
            ..Default::default()
        };
        let BeginOutcome::Terminal(response) = runtime.services.begin_request(id, &unsupported)
        else {
            panic!("unsupported")
        };
        assert_eq!(
            error_code(&response),
            generated::ErrorCode::UnsupportedOperation
        );

        let mut invalid = request(OperationCode::OperationPing, 2);
        invalid.arguments = Some(generated::OperationArguments {
            value: Some(operation_arguments::Value::Agent(Default::default())),
        });
        let BeginOutcome::Terminal(response) = runtime.services.begin_request(id, &invalid) else {
            panic!("invalid")
        };
        assert_eq!(error_code(&response), generated::ErrorCode::InvalidArgument);

        let first = request(OperationCode::OperationPing, 3);
        assert!(matches!(
            runtime.services.begin_request(id, &first),
            BeginOutcome::Execute { .. }
        ));
        assert_eq!(
            runtime.services.begin_request(id, &first),
            BeginOutcome::DuplicateIgnored
        );
        assert_eq!(runtime.services.cancel_request(id, 3), 1);
        let cancelled = dequeue_responses(&mut runtime, id);
        assert_eq!(
            error_code(&cancelled[0].response),
            generated::ErrorCode::Cancelled
        );
        assert_eq!(runtime.services.cancel_request(id, 3), 0);

        let deadline = request(OperationCode::OperationPing, 4);
        assert!(matches!(
            runtime.services.begin_request(id, &deadline),
            BeginOutcome::Execute { .. }
        ));
        clock.advance(5_000);
        assert_eq!(runtime.services.cancel_request(id, 4), 1);
        let expired = dequeue_responses(&mut runtime, id);
        assert_eq!(
            error_code(&expired[0].response),
            generated::ErrorCode::DeadlineExceeded
        );

        let committed = request(OperationCode::OperationPing, 5);
        runtime.services.begin_request(id, &committed);
        assert!(runtime.services.mark_request_committed(id, 5));
        assert_eq!(runtime.services.cancel_request(id, 5), 0);
        let finished = runtime
            .services
            .finish_request(id, 5, result(OperationCode::OperationPing));
        assert_eq!(finished.len(), 1);
        assert!(finished[0].response.committed);

        for request_id in 10..10 + MAX_ACTIVE_REQUESTS as u64 {
            assert!(matches!(
                runtime
                    .services
                    .begin_request(id, &request(OperationCode::OperationPing, request_id)),
                BeginOutcome::Execute { .. }
            ));
        }
        let BeginOutcome::Terminal(response) = runtime
            .services
            .begin_request(id, &request(OperationCode::OperationPing, 10_000))
        else {
            panic!("quota")
        };
        assert_eq!(
            error_code(&response),
            generated::ErrorCode::ResourceExhausted
        );
        assert_eq!(runtime.services.disconnect(id), MAX_ACTIVE_REQUESTS);
        assert_eq!(runtime.services.request_active_count(id), 0);
    }

    #[test]
    fn request_deadline_caps_permissions_and_non_idempotent_keys_are_exact() {
        let id = [4; 16];
        let (mut runtime, _) = runtime_with(Role::TerminalObserve, id, 4);
        let mut denied = request(OperationCode::OperationBrowserOpen, 1);
        denied.arguments = Some(browser_arguments(id.to_vec()));
        let BeginOutcome::Terminal(response) = runtime.services.begin_request(id, &denied) else {
            panic!("permission")
        };
        assert_eq!(
            error_code(&response),
            generated::ErrorCode::PermissionDenied
        );

        let id = [5; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 5);
        let mut browser = request(OperationCode::OperationBrowserOpen, 2);
        browser.deadline_ms = 30_000;
        let BeginOutcome::Terminal(response) = runtime.services.begin_request(id, &browser) else {
            panic!("deadline cap")
        };
        assert_eq!(error_code(&response), generated::ErrorCode::InvalidArgument);
        let mut mutation = request(OperationCode::OperationPaneClose, 3);
        mutation.idempotency_key = Some(vec![1]);
        let BeginOutcome::Terminal(response) = runtime.services.begin_request(id, &mutation) else {
            panic!("non-idempotent")
        };
        assert_eq!(error_code(&response), generated::ErrorCode::InvalidArgument);
    }

    #[test]
    fn concurrent_idempotency_executes_once_replays_and_detects_collisions() {
        let clock = ManualClock::default();
        let mut runtime = CanonicalRuntime::new([1; 16], [2; 16], clock.clone());
        let first_id = [6; 16];
        let second_id = [7; 16];
        add_attachment(&mut runtime, Role::FullApp, first_id, 6);
        add_attachment(&mut runtime, Role::FullApp, second_id, 7);
        let mut first = request(OperationCode::OperationPing, 1);
        first.idempotency_key = Some(vec![9]);
        let mut second = first.clone();
        second.request_id = 2;
        assert!(matches!(
            runtime.services.begin_request(first_id, &first),
            BeginOutcome::Execute { .. }
        ));
        assert_eq!(
            runtime.services.begin_request(second_id, &second),
            BeginOutcome::Waiting
        );
        runtime.services.mark_request_committed(first_id, 1);
        let deliveries =
            runtime
                .services
                .finish_request(first_id, 1, result(OperationCode::OperationPing));
        assert_eq!(deliveries.len(), 2);
        assert!(deliveries
            .iter()
            .all(|delivery| delivery.response.committed));

        let mut replay = first.clone();
        replay.request_id = 3;
        let BeginOutcome::Terminal(response) = runtime.services.begin_request(first_id, &replay)
        else {
            panic!("replay")
        };
        assert!(response.committed);
        let mut collision = replay.clone();
        collision.request_id = 4;
        collision.arguments = Some(generated::OperationArguments {
            value: Some(operation_arguments::Value::Empty(Default::default())),
        });
        // Ping has the same empty payload, so use a typed target field for collision.
        let agent_get = |target: &str| {
            let mut api = default_api_arguments(OperationCode::OperationAgentGet);
            api.value = Some(generated::api_operation_arguments::Value::AgentGet(
                generated::ApiRequestAgentTarget {
                    target: Some(target.into()),
                },
            ));
            generated::OperationArguments {
                value: Some(operation_arguments::Value::Api(api)),
            }
        };
        let mut original = request(OperationCode::OperationAgentGet, 5);
        original.idempotency_key = Some(vec![8]);
        original.arguments = Some(agent_get("agent-a"));
        runtime.services.begin_request(first_id, &original);
        let mut conflicting = original.clone();
        conflicting.request_id = 6;
        conflicting.arguments = Some(agent_get("agent-b"));
        let BeginOutcome::Terminal(response) =
            runtime.services.begin_request(second_id, &conflicting)
        else {
            panic!("collision")
        };
        assert_eq!(error_code(&response), generated::ErrorCode::Conflict);

        clock.advance(600_000);
        let mut expired = replay;
        expired.request_id = 7;
        assert!(matches!(
            runtime.services.begin_request(first_id, &expired),
            BeginOutcome::Execute { .. }
        ));
        let fresh = CanonicalRuntime::new([9; 16], [2; 16], ManualClock::default());
        assert_eq!(fresh.services.idempotency_len(), 0);
    }

    #[test]
    fn cancelling_one_idempotency_waiter_does_not_cancel_shared_execution() {
        let mut runtime = CanonicalRuntime::new([1; 16], [2; 16], ManualClock::default());
        let executor = [12; 16];
        let waiter = [13; 16];
        add_attachment(&mut runtime, Role::FullApp, executor, 12);
        add_attachment(&mut runtime, Role::FullApp, waiter, 13);
        let mut first = request(OperationCode::OperationPing, 10);
        first.idempotency_key = Some(vec![42]);
        let mut second = first.clone();
        second.request_id = 11;
        assert!(matches!(
            runtime.services.begin_request(executor, &first),
            BeginOutcome::Execute { .. }
        ));
        assert_eq!(
            runtime.services.begin_request(waiter, &second),
            BeginOutcome::Waiting
        );
        assert_eq!(runtime.services.cancel_request(executor, 10), 1);
        let cancelled = dequeue_responses(&mut runtime, executor);
        assert_eq!(cancelled.len(), 1);
        assert_eq!(
            error_code(&cancelled[0].response),
            generated::ErrorCode::Cancelled
        );
        assert!(runtime.services.mark_request_committed(executor, 10));
        let completed =
            runtime
                .services
                .finish_request(executor, 10, result(OperationCode::OperationPing));
        assert_eq!(completed.len(), 1);
        assert_eq!(completed[0].attachment_id, waiter);
        assert_eq!(completed[0].response.request_id, 11);
        assert!(completed[0].response.committed);
    }

    #[test]
    fn canonical_runtime_transfers_shared_execution_after_executor_cancel_and_disconnect() {
        struct SharedQuery {
            entered: Arc<Barrier>,
            release: Arc<Barrier>,
        }
        impl OperationService for SharedQuery {
            fn handle_agent_list(
                &self,
                context: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                self.entered.wait();
                self.release.wait();
                context.commit.commit()?;
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationAgentList,
                )))
            }
        }

        let executor = [49; 16];
        let waiter = [50; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, executor, 49);
        add_attachment(&mut runtime, Role::FullApp, waiter, 50);
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        runtime.register_operation_service(Arc::new(SharedQuery {
            entered: entered.clone(),
            release: release.clone(),
        }));

        let mut first = request(OperationCode::OperationAgentList, 1);
        first.idempotency_key = Some(vec![77]);
        let PrepareRequestOutcome::Execute(prepared) =
            runtime.prepare_request(executor, first.clone())
        else {
            panic!("executor must own the shared execution")
        };
        entered.wait();
        let mut second = first;
        second.request_id = 2;
        assert!(matches!(
            runtime.prepare_request(waiter, second),
            PrepareRequestOutcome::Pending
        ));
        runtime.services.assert_lifecycle_indexes(executor);
        runtime.services.assert_lifecycle_indexes(waiter);

        assert_eq!(runtime.cancel_request(executor, 1), 1);
        assert!(!prepared.context().cancellation.is_cancelled());
        let cancelled = dequeue_responses(&mut runtime, executor);
        assert_eq!(cancelled.len(), 1);
        assert_eq!(
            error_code(&cancelled[0].response),
            generated::ErrorCode::Cancelled
        );
        runtime.services.assert_lifecycle_indexes(executor);
        runtime.services.assert_lifecycle_indexes(waiter);
        assert_eq!(runtime.disconnect(executor), 0);

        assert_eq!(runtime.cancel_request(waiter, 2), 1);
        assert!(prepared.context().cancellation.is_cancelled());
        assert_eq!(runtime.services.pending_requests.len(), 0);
        let final_cancel = dequeue_responses(&mut runtime, waiter);
        assert_eq!(final_cancel.len(), 1);
        assert_eq!(
            error_code(&final_cancel[0].response),
            generated::ErrorCode::Cancelled
        );

        // The handler may still return after cancellation; its completion is ignored and audited.
        release.wait();
        assert_eq!(runtime.commit_request(prepared), 0);
        assert_eq!(runtime.services.pending_requests.len(), 0);
        assert!(runtime
            .services
            .requests
            .lock()
            .unwrap()
            .audit_events()
            .iter()
            .any(|event| event.kind == super::super::request::AuditKind::LateHandlerResult));
        assert!(dequeue_responses(&mut runtime, waiter).is_empty());
        runtime.services.assert_lifecycle_indexes(waiter);

        let fresh = CanonicalRuntime::new([9; 16], [2; 16], ManualClock::default());
        assert_eq!(fresh.services.idempotency_len(), 0);
    }

    #[test]
    fn all_closed_domains_accept_only_matching_values_and_deltas() {
        assert_eq!(DOMAINS.len(), DOMAIN_COUNT);
        for domain in DOMAINS {
            assert!(snapshot_matches(domain, Some(&value(domain, 1))));
            assert!(delta_matches(domain, Some(&change(domain, 2))));
            let mismatch = if domain == Domain::Session {
                value(Domain::Workspaces, 1)
            } else {
                value(Domain::Session, 1)
            };
            let mismatch_delta = if domain == Domain::Session {
                change(Domain::Workspaces, 2)
            } else {
                change(Domain::Session, 2)
            };
            assert!(!snapshot_matches(domain, Some(&mismatch)));
            assert!(!delta_matches(domain, Some(&mismatch_delta)));
        }
    }

    #[test]
    fn retention_is_exactly_512_then_gap_requires_resync() {
        let mut state = RuntimeState::empty([1; 16], "session");
        for revision in 2..=DELTA_RETENTION as u64 + 2 {
            state
                .publish(
                    Domain::Session,
                    value(Domain::Session, revision),
                    change(Domain::Session, revision),
                    [2; 16],
                )
                .unwrap();
        }
        assert_eq!(
            state.retained_len(Domain::Session).unwrap(),
            DELTA_RETENTION
        );
        assert!(
            state.retained_bytes(Domain::Session).unwrap()
                <= super::super::state::MAX_DELTA_BYTES_PER_DOMAIN
        );
        assert!(matches!(
            state.resume(Domain::Session, 1).unwrap(),
            Resume::Resync(_)
        ));
        let Resume::Deltas(deltas) = state.resume(Domain::Session, 2).unwrap() else {
            panic!("retained")
        };
        assert_eq!(deltas.len(), DELTA_RETENTION);
        assert_eq!(deltas.first().unwrap().revision, 3);
    }

    #[test]
    fn projection_gap_is_atomic_and_two_clients_converge_via_snapshot() {
        let state = RuntimeState::empty([1; 16], "session");
        let snapshot = state.snapshot(Domain::Session).unwrap();
        let mut first = ClientProjection::default();
        let mut second = ClientProjection::default();
        first.apply_snapshot([1; 16], snapshot.clone()).unwrap();
        second.apply_snapshot([1; 16], snapshot).unwrap();
        let delta = Delta {
            domain: Domain::Session as i32,
            revision: 2,
            change: Some(change(Domain::Session, 2)),
        };
        first.apply_delta(delta).unwrap();
        assert_eq!(first.revision(Domain::Session), Some(2));
        assert_eq!(second.revision(Domain::Session), Some(1));
        let gap = Delta {
            domain: Domain::Session as i32,
            revision: 4,
            change: Some(change(Domain::Session, 4)),
        };
        assert_eq!(first.apply_delta(gap), Err(StateError::InvalidRevision));
        assert_eq!(first.revision(Domain::Session), Some(2));
        assert!(first.needs_resync(Domain::Session));
        let complete = Snapshot {
            domain: Domain::Session as i32,
            revision: 4,
            complete: true,
            value: Some(value(Domain::Session, 4)),
        };
        first.apply_snapshot([1; 16], complete.clone()).unwrap();
        second.apply_snapshot([1; 16], complete).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn subscription_fence_orders_concurrent_mutation_and_clients_are_independent() {
        let first_id = [8; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, first_id, 8);
        let second_id = [9; 16];
        add_attachment(&mut runtime, Role::FullApp, second_id, 9);
        runtime.services.unsubscribe(first_id, Domain::Session);
        runtime.services.unsubscribe(second_id, Domain::Session);
        runtime
            .services
            .attachment_runtime
            .get_mut(&first_id)
            .unwrap()
            .drain_state();
        runtime
            .services
            .attachment_runtime
            .get_mut(&second_id)
            .unwrap()
            .drain_state();
        let snapshot = runtime
            .services
            .subscribe(first_id, Domain::Session)
            .unwrap();
        assert_eq!(snapshot.revision, 1);
        runtime
            .services
            .publish_state(
                Domain::Session,
                value(Domain::Session, 2),
                change(Domain::Session, 2),
                [2; 16],
            )
            .unwrap();
        let first_events = runtime
            .services
            .attachment_runtime
            .get_mut(&first_id)
            .unwrap()
            .drain_state();
        let second_events = runtime
            .services
            .attachment_runtime
            .get_mut(&second_id)
            .unwrap()
            .drain_state();
        assert!(first_events
            .iter()
            .any(|event| matches!(event, StateDelivery::Delta(delta) if delta.revision == 2)));
        assert!(!second_events
            .iter()
            .any(|event| matches!(event, StateDelivery::Delta(delta) if delta.revision == 2)));
        runtime
            .services
            .subscribe(second_id, Domain::Session)
            .unwrap();
        assert_eq!(
            runtime.services.attachment_runtime[&first_id].subscription_cursors[&Domain::Session],
            2
        );
        assert_eq!(
            runtime.services.attachment_runtime[&second_id].subscription_cursors[&Domain::Session],
            2
        );
    }

    #[test]
    fn real_subscription_and_publication_threads_linearize_at_one_fence() {
        let id = [27; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 27);
        runtime.services.unsubscribe(id, Domain::Session);
        runtime
            .services
            .attachment_runtime
            .get_mut(&id)
            .unwrap()
            .drain_state();
        let runtime = Arc::new(Mutex::new(runtime));
        let barrier = Arc::new(Barrier::new(3));
        let subscriber_runtime = runtime.clone();
        let subscriber_barrier = barrier.clone();
        let subscriber = thread::spawn(move || {
            subscriber_barrier.wait();
            subscriber_runtime
                .lock()
                .unwrap()
                .services
                .subscribe(id, Domain::Session)
                .unwrap()
        });
        let publisher_runtime = runtime.clone();
        let publisher_barrier = barrier.clone();
        let publisher = thread::spawn(move || {
            publisher_barrier.wait();
            publisher_runtime
                .lock()
                .unwrap()
                .publish_state(
                    Domain::Session,
                    value(Domain::Session, 2),
                    change(Domain::Session, 2),
                    [2; 16],
                )
                .unwrap()
        });
        barrier.wait();
        let snapshot = subscriber.join().unwrap();
        publisher.join().unwrap();
        let mut runtime = runtime.lock().unwrap();
        let events = runtime
            .services
            .attachment_runtime
            .get_mut(&id)
            .unwrap()
            .drain_state();
        match snapshot.revision {
            1 => {
                assert!(events.iter().any(
                    |event| matches!(event, StateDelivery::Delta(delta) if delta.revision == 2)
                ))
            }
            2 => assert!(events.is_empty()),
            revision => panic!("nonlinear snapshot revision {revision}"),
        }
    }

    #[test]
    fn state_lock_is_the_atomic_subscription_fence() {
        let handle = RuntimeStateHandle::new(RuntimeState::empty([1; 16], "session"));
        let barrier = Arc::new(Barrier::new(2));
        let writer_handle = handle.clone();
        let writer_barrier = barrier.clone();
        let guard = handle.lock().unwrap();
        let writer = thread::spawn(move || {
            writer_barrier.wait();
            writer_handle
                .lock()
                .unwrap()
                .publish(
                    Domain::Session,
                    value(Domain::Session, 2),
                    change(Domain::Session, 2),
                    [2; 16],
                )
                .unwrap();
        });
        barrier.wait();
        let snapshot = guard.snapshot(Domain::Session).unwrap();
        assert_eq!(snapshot.revision, 1);
        drop(guard);
        writer.join().unwrap();
        assert_eq!(handle.lock().unwrap().revision(Domain::Session).unwrap(), 2);
    }

    #[test]
    fn revision_overflow_rotates_identity_and_forces_full_snapshots() {
        let id = [10; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 10);
        let second_id = [11; 16];
        add_attachment(&mut runtime, Role::FullApp, second_id, 11);
        let mut cached = request(OperationCode::OperationPing, 88);
        cached.idempotency_key = Some(vec![88]);
        assert!(matches!(
            runtime.services.begin_request(id, &cached),
            BeginOutcome::Execute { .. }
        ));
        assert_eq!(runtime.services.idempotency_len(), 1);
        for attachment_id in [id, second_id] {
            runtime
                .services
                .attachment_runtime
                .get_mut(&attachment_id)
                .unwrap()
                .drain_state();
        }
        runtime
            .services
            .publish_state(
                Domain::Workspaces,
                snapshot::Value::Workspaces(generated::WorkspaceCatalogState {
                    workspaces: vec![generated::WorkspaceState {
                        workspace_id: "preserved".into(),
                        name: "preserved".into(),
                        lifecycle: "active".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                delta::Change::Workspaces(generated::WorkspaceDelta {
                    upserted: vec![generated::WorkspaceState {
                        workspace_id: "preserved".into(),
                        name: "preserved".into(),
                        lifecycle: "active".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                [8; 16],
            )
            .unwrap();
        runtime
            .state
            .lock()
            .unwrap()
            .set_revision_for_test(Domain::Session, u64::MAX);
        let outcome = runtime
            .services
            .publish_state(
                Domain::Session,
                value(Domain::Session, 9),
                change(Domain::Session, 9),
                [9; 16],
            )
            .unwrap();
        assert_eq!(
            outcome,
            PublishOutcome::InstanceRotated {
                server_instance_id: [9; 16]
            }
        );
        let state = runtime.state.lock().unwrap();
        assert_eq!(state.server_instance_id(), [9; 16]);
        assert_eq!(runtime.services.idempotency_len(), 0);
        assert_eq!(runtime.services.request_active_count(id), 0);
        assert!(DOMAINS
            .into_iter()
            .all(|domain| state.revision(domain).unwrap() == 1));
        let Some(snapshot::Value::Session(session)) =
            state.snapshot(Domain::Session).unwrap().value
        else {
            panic!("session snapshot")
        };
        assert_eq!(session.ownership_generation, 9);
        let Some(snapshot::Value::Workspaces(workspaces)) =
            state.snapshot(Domain::Workspaces).unwrap().value
        else {
            panic!("workspace snapshot")
        };
        assert_eq!(workspaces.workspaces[0].workspace_id, "preserved");
        drop(state);
        for attachment_id in [id, second_id] {
            assert_eq!(
                runtime
                    .services
                    .attachments
                    .attachment(&attachment_id)
                    .unwrap()
                    .server_instance_id,
                [9; 16]
            );
            assert!(runtime
                .services
                .attachment_runtime
                .get_mut(&attachment_id)
                .unwrap()
                .drain_state()
                .iter()
                .any(|event| matches!(event, StateDelivery::Snapshot(_))));
        }
    }

    #[test]
    fn handler_table_and_per_row_validation_are_exhaustive() {
        let handlers = OperationHandlers;
        let registered: Vec<_> = handlers.operations().collect();
        assert_eq!(registered.len(), OPERATION_COUNT);
        assert_eq!(
            registered.iter().copied().collect::<BTreeSet<_>>().len(),
            OPERATION_COUNT
        );
        assert_eq!(
            registered,
            OPERATIONS
                .iter()
                .map(|metadata| metadata.operation)
                .collect::<Vec<_>>()
        );
        let paths = OPERATIONS
            .iter()
            .map(|metadata| handlers.path(metadata.operation).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(paths.len(), OPERATION_COUNT);
        assert!(!paths.contains(&HandlerPath::StateMutation));
        assert!(paths.contains(&HandlerPath::ExactService));
        assert_eq!(
            OPERATIONS
                .iter()
                .filter_map(|metadata| {
                    (handlers.path(metadata.operation) == Some(HandlerPath::RuntimeQuery))
                        .then_some(metadata.operation)
                })
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([
                OperationCode::OperationLinkPeers,
                OperationCode::OperationLinkInspect,
                OperationCode::OperationLinkCapabilities,
                OperationCode::OperationLinkDomains,
                OperationCode::OperationLinkStreams,
                OperationCode::OperationLinkEvents,
                OperationCode::OperationLinkDoctor,
            ])
        );
        for operation in [
            OperationCode::OperationAgentExplain,
            OperationCode::OperationPaneEdges,
            OperationCode::OperationPaneLayout,
            OperationCode::OperationPaneNeighbor,
            OperationCode::OperationWorkspaceCandidates,
            OperationCode::OperationWorkspaceResources,
            OperationCode::OperationWorktreeList,
        ] {
            assert_eq!(handlers.path(operation), Some(HandlerPath::ExactService));
        }
        assert_eq!(
            handlers.path(OperationCode::OperationBrowserOpen),
            Some(HandlerPath::ExactService)
        );
        assert_eq!(
            handlers.path(OperationCode::OperationTabCreate),
            Some(HandlerPath::ExactService)
        );
        assert_eq!(
            handlers.path(OperationCode::OperationWorkspaceRename),
            Some(HandlerPath::ExactService)
        );
        assert_eq!(
            handlers.path(OperationCode::OperationWorkspaceList),
            Some(HandlerPath::ExactService)
        );
        for metadata in &OPERATIONS {
            let default = generated::OperationArguments {
                value: Some(argument(metadata.argument, metadata.operation)),
            };
            let required = metadata.required_fields();
            if metadata.argument != ArgumentKind::Api {
                if required.all.is_empty() && required.any.is_empty() {
                    assert!(
                        validate_arguments(metadata, &default),
                        "default should be complete for {}",
                        metadata.operation.as_str_name()
                    );
                } else {
                    assert!(
                        !validate_arguments(metadata, &default),
                        "missing fields accepted for {}",
                        metadata.operation.as_str_name()
                    );
                }
            }
            let wrong = generated::OperationArguments {
                value: Some(if metadata.argument == ArgumentKind::Empty {
                    operation_arguments::Value::Agent(Default::default())
                } else {
                    operation_arguments::Value::Empty(Default::default())
                }),
            };
            assert!(
                !validate_arguments(metadata, &wrong),
                "wrong argument arm accepted for {}",
                metadata.operation.as_str_name()
            );

            let mut wrong_code = result(metadata.operation);
            wrong_code.code = generated::ResultCode::ResultUnspecified as i32;
            assert!(
                !validate_result(metadata, &wrong_code),
                "wrong result code accepted for {}",
                metadata.operation.as_str_name()
            );
            let wrong_value = generated::OperationResult {
                code: metadata.result_code as i32,
                value: Some(if metadata.result == ResultKind::Empty {
                    operation_result::Value::Text(generated::TextResult {
                        text: "wrong".into(),
                    })
                } else {
                    operation_result::Value::Empty(Default::default())
                }),
            };
            assert!(
                !validate_result(metadata, &wrong_value),
                "wrong result arm accepted for {}",
                metadata.operation.as_str_name()
            );
        }

        let id = [26; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 26);
        let ping = handle_and_dequeue(&mut runtime, id, request(OperationCode::OperationPing, 1));
        assert_eq!(ping.len(), 1);
        assert_eq!(
            error_code(&ping[0].response),
            generated::ErrorCode::Unavailable
        );
        assert!(!ping[0].response.committed);

        let create = request(OperationCode::OperationTabCreate, 2);
        let unavailable_create = handle_and_dequeue(&mut runtime, id, create);
        assert_eq!(unavailable_create.len(), 1);
        assert_eq!(
            error_code(&unavailable_create[0].response),
            generated::ErrorCode::Unavailable
        );
        assert_eq!(runtime.snapshot(Domain::Tabs).unwrap().revision, 1);

        let workspace = generated::WorkspaceState {
            workspace_id: "workspace".into(),
            name: "before".into(),
            lifecycle: "active".into(),
            ..Default::default()
        };
        runtime
            .publish_state(
                Domain::Workspaces,
                snapshot::Value::Workspaces(generated::WorkspaceCatalogState {
                    workspaces: vec![workspace.clone()],
                    ..Default::default()
                }),
                delta::Change::Workspaces(generated::WorkspaceDelta {
                    upserted: vec![workspace],
                    ..Default::default()
                }),
                [9; 16],
            )
            .unwrap();
        let mut rename = request(OperationCode::OperationWorkspaceRename, 3);
        let mut rename_api = default_api_arguments(OperationCode::OperationWorkspaceRename);
        rename_api.value = Some(generated::api_operation_arguments::Value::WorkspaceRename(
            generated::ApiRequestWorkspaceRenameParams {
                workspace_id: Some("workspace".into()),
                label: Some("after".into()),
            },
        ));
        rename.arguments = Some(generated::OperationArguments {
            value: Some(operation_arguments::Value::Api(rename_api)),
        });
        let unavailable_rename = handle_and_dequeue(&mut runtime, id, rename);
        assert_eq!(unavailable_rename.len(), 1);
        assert_eq!(
            error_code(&unavailable_rename[0].response),
            generated::ErrorCode::Unavailable
        );
        assert_eq!(runtime.snapshot(Domain::Workspaces).unwrap().revision, 2);

        let mut browser = request(OperationCode::OperationBrowserOpen, 5);
        browser.arguments = Some(browser_arguments(id.to_vec()));
        let mut registered_browser = browser.clone();
        registered_browser.request_id = 6;
        let unavailable = handle_and_dequeue(&mut runtime, id, browser);
        assert_eq!(unavailable.len(), 1);
        assert_eq!(
            error_code(&unavailable[0].response),
            generated::ErrorCode::Unavailable
        );
        assert!(!unavailable[0].response.committed);

        struct Effect;
        impl OperationService for Effect {
            fn handle_browser_open(
                &self,
                _: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationBrowserOpen,
                )))
            }
        }
        runtime.register_operation_service(Arc::new(Effect));
        let delivered = handle_and_dequeue(&mut runtime, id, registered_browser);
        assert_eq!(delivered.len(), 1);
        assert!(delivered[0].response.committed);
        assert!(runtime.runtime_audit().iter().any(|event| matches!(
            event,
            RuntimeAudit::SensitiveEffect {
                request_id: 6,
                operation: OperationCode::OperationBrowserOpen,
                context,
                outcome: SensitiveAuditOutcome::Succeeded,
            } if context.workspace_id == "workspace"
                && context.pane_id == "pane"
                && context.ownership_generation == 1
                && context.target_attachment_id == id
                && context.capability == Capability::BrowserOpen
                && context.principal_ref != [0; 32]
        )));

        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 2,
                principal: VerifiedPrincipal::test_unix(1000),
                active_attachment_id: id,
                foreground: false,
            })
            .unwrap();
        let mut background = request(OperationCode::OperationBrowserOpen, 7);
        let mut arguments = browser_arguments(id.to_vec());
        let Some(operation_arguments::Value::Api(api)) = arguments.value.as_mut() else {
            panic!("browser arguments")
        };
        api.authority.as_mut().unwrap().ownership_generation = Some(2);
        background.arguments = Some(arguments);
        let denied = handle_and_dequeue(&mut runtime, id, background);
        assert_eq!(denied.len(), 1);
        assert_eq!(
            error_code(&denied[0].response),
            generated::ErrorCode::PermissionDenied
        );
        assert!(runtime.runtime_audit().iter().any(|event| matches!(
            event,
            RuntimeAudit::SensitiveEffect {
                request_id: 7,
                operation: OperationCode::OperationBrowserOpen,
                context,
                outcome: SensitiveAuditOutcome::Denied(generated::ErrorCode::PermissionDenied),
            } if context.workspace_id == "workspace"
                && context.pane_id == "pane"
                && context.ownership_generation == 2
                && context.target_attachment_id == id
                && context.capability == Capability::BrowserOpen
                && context.principal_ref != [0; 32]
        )));

        let observer = [52; 16];
        add_attachment(&mut runtime, Role::TerminalObserve, observer, 52);
        runtime
            .set_target_ownership(TargetOwnership {
                workspace_id: "workspace".into(),
                pane_id: "pane".into(),
                generation: 3,
                principal: VerifiedPrincipal::test_unix(52),
                active_attachment_id: observer,
                foreground: true,
            })
            .unwrap();
        let mut role_denied = request(OperationCode::OperationBrowserOpen, 8);
        let mut arguments = browser_arguments(observer.to_vec());
        let Some(operation_arguments::Value::Api(api)) = arguments.value.as_mut() else {
            panic!("browser arguments")
        };
        api.authority.as_mut().unwrap().ownership_generation = Some(3);
        role_denied.arguments = Some(arguments);
        let denied = handle_and_dequeue(&mut runtime, observer, role_denied);
        assert_eq!(
            error_code(&denied[0].response),
            generated::ErrorCode::PermissionDenied
        );
        assert!(runtime.runtime_audit().iter().any(|event| matches!(
            event,
            RuntimeAudit::SensitiveEffect {
                request_id: 8,
                context,
                outcome: SensitiveAuditOutcome::Denied(generated::ErrorCode::PermissionDenied),
                ..
            } if context.ownership_generation == 3
                && context.target_attachment_id == observer
                && context.capability == Capability::BrowserOpen
                && context.principal_ref != [0; 32]
        )));
    }

    #[test]
    fn amended_companion_queries_require_exact_services_and_validate_results() {
        struct ExactQueries;
        impl OperationService for ExactQueries {
            fn handle_agent_explain(
                &self,
                _: &RequestContext,
                _: generated::AgentExplainArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationAgentExplain,
                )))
            }
            fn handle_pane_edges(
                &self,
                _: &RequestContext,
                _: generated::ResourceSelector,
            ) -> ServiceResult {
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationPaneEdges,
                )))
            }
            fn handle_pane_layout(
                &self,
                _: &RequestContext,
                _: generated::ResourceSelector,
            ) -> ServiceResult {
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationPaneLayout,
                )))
            }
            fn handle_pane_neighbor(
                &self,
                _: &RequestContext,
                _: generated::PaneNeighborArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationPaneNeighbor,
                )))
            }
            fn handle_workspace_candidates(
                &self,
                _: &RequestContext,
                _: generated::WorkspaceCandidatesArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationWorkspaceCandidates,
                )))
            }
            fn handle_workspace_resources(
                &self,
                _: &RequestContext,
                _: generated::ResourceSelector,
            ) -> ServiceResult {
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationWorkspaceResources,
                )))
            }
            fn handle_worktree_list(
                &self,
                _: &RequestContext,
                _: generated::WorktreeListArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationWorktreeList,
                )))
            }
        }

        let id = [31; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 31);
        let operations = [
            OperationCode::OperationAgentExplain,
            OperationCode::OperationPaneEdges,
            OperationCode::OperationPaneLayout,
            OperationCode::OperationPaneNeighbor,
            OperationCode::OperationWorkspaceCandidates,
            OperationCode::OperationWorkspaceResources,
            OperationCode::OperationWorktreeList,
        ];
        for (index, operation) in operations.into_iter().enumerate() {
            let delivered = handle_and_dequeue(
                &mut runtime,
                id,
                exact_query_request(operation, index as u64 + 1),
            );
            assert_eq!(delivered.len(), 1);
            assert_eq!(
                error_code(&delivered[0].response),
                generated::ErrorCode::Unavailable
            );
        }

        runtime.register_operation_service(Arc::new(ExactQueries));
        for (index, operation) in operations.into_iter().enumerate() {
            let delivered = handle_and_dequeue(
                &mut runtime,
                id,
                exact_query_request(operation, index as u64 + 20),
            );
            assert_eq!(delivered.len(), 1);
            assert!(delivered[0].response.committed);
        }

        let mut invalid = result(OperationCode::OperationPaneNeighbor);
        let Some(operation_result::Value::PaneNeighbor(neighbor)) = invalid.value.as_mut() else {
            panic!("pane neighbor result")
        };
        neighbor.neighbor_pane_id = Some("pane".into());
        assert!(!validate_result(
            metadata(OperationCode::OperationPaneNeighbor).unwrap(),
            &invalid
        ));
        assert!(!validate_result(
            metadata(OperationCode::OperationWorktreeList).unwrap(),
            &generated::OperationResult {
                code: generated::ResultCode::ResultWorktreeList.into(),
                value: Some(operation_result::Value::WorktreeList(Default::default())),
            }
        ));
        assert!(!validate_result(
            metadata(OperationCode::OperationWorkspaceResources).unwrap(),
            &generated::OperationResult {
                code: generated::ResultCode::ResultWorkspaceResources.into(),
                value: Some(operation_result::Value::WorkspaceResources(
                    Default::default()
                )),
            }
        ));
    }

    #[test]
    fn commit_rejects_malicious_service_mutation_policy_violations() {
        struct Malicious;
        impl OperationService for Malicious {
            fn handle_agent_list(
                &self,
                _: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion {
                    result: result(OperationCode::OperationAgentList),
                    mutation: Some(RuntimeMutation {
                        domain: Domain::Agents,
                        value: value(Domain::Agents, 2),
                        change: change(Domain::Agents, 2),
                    }),
                    error: None,
                    scheduled: None,
                    owner_reconciled: false,
                })
            }

            fn handle_agent_focus(
                &self,
                context: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                if context.request_id == 4 {
                    return Ok(ServiceCompletion::result(result(
                        OperationCode::OperationAgentFocus,
                    )));
                }
                if context.request_id == 5 {
                    let mut completion =
                        ServiceCompletion::result(result(OperationCode::OperationAgentFocus));
                    completion.mark_owner_reconciled();
                    return Ok(completion);
                }
                let mutation = if context.request_id == 2 {
                    RuntimeMutation {
                        domain: Domain::Panes,
                        value: value(Domain::Panes, 2),
                        change: change(Domain::Panes, 2),
                    }
                } else {
                    RuntimeMutation {
                        domain: Domain::Agents,
                        value: value(Domain::Agents, 2),
                        change: change(Domain::Session, 2),
                    }
                };
                Ok(ServiceCompletion {
                    result: result(OperationCode::OperationAgentFocus),
                    mutation: Some(mutation),
                    error: None,
                    scheduled: None,
                    owner_reconciled: false,
                })
            }
        }

        let id = [51; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 51);
        runtime.register_operation_service(Arc::new(Malicious));
        for (request_id, operation) in [
            (1, OperationCode::OperationAgentList),
            (2, OperationCode::OperationAgentFocus),
            (3, OperationCode::OperationAgentFocus),
            (4, OperationCode::OperationAgentFocus),
            (5, OperationCode::OperationAgentFocus),
        ] {
            let mut request = request(operation, request_id);
            if operation == OperationCode::OperationAgentFocus {
                let mut api = default_api_arguments(operation);
                api.value = Some(generated::api_operation_arguments::Value::AgentFocus(
                    generated::ApiRequestAgentTarget {
                        target: Some("agent".into()),
                    },
                ));
                request.arguments = Some(generated::OperationArguments {
                    value: Some(operation_arguments::Value::Api(api)),
                });
            }
            let delivered = handle_and_dequeue(&mut runtime, id, request);
            assert_eq!(delivered.len(), 1);
            if request_id == 5 {
                assert!(delivered[0].response.committed);
            } else {
                assert_eq!(
                    error_code(&delivered[0].response),
                    generated::ErrorCode::Internal,
                    "{}",
                    operation.as_str_name()
                );
                assert!(!delivered[0].response.committed);
            }
        }
        assert_eq!(runtime.snapshot(Domain::Agents).unwrap().revision, 1);
        assert_eq!(runtime.snapshot(Domain::Panes).unwrap().revision, 1);
    }

    #[test]
    fn owner_reconciled_completion_is_only_valid_for_required_fenced_results() {
        let required = metadata(OperationCode::OperationAgentFocus).unwrap();
        let forbidden = metadata(OperationCode::OperationAgentList).unwrap();

        assert!(validate_mutation_policy(required, None, true).is_ok());
        assert_eq!(
            validate_mutation_policy(required, None, false),
            Err(HandlerFailure(generated::ErrorCode::Internal))
        );
        assert_eq!(
            validate_mutation_policy(forbidden, None, true),
            Err(HandlerFailure(generated::ErrorCode::Internal))
        );
        let mutation = RuntimeMutation {
            domain: required.domain,
            value: value(required.domain, 2),
            change: change(required.domain, 2),
        };
        assert_eq!(
            validate_mutation_policy(required, Some(&mutation), true),
            Err(HandlerFailure(generated::ErrorCode::Internal))
        );
    }

    #[test]
    fn prepared_service_jobs_interleave_cancel_commit_deadline_and_disconnect() {
        struct BarrierEffect {
            entered: Arc<Barrier>,
            committed: Option<Arc<Barrier>>,
            release: Arc<Barrier>,
        }
        impl OperationService for BarrierEffect {
            fn handle_browser_open(
                &self,
                context: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                self.entered.wait();
                if let Some(committed) = &self.committed {
                    context.commit.commit()?;
                    committed.wait();
                }
                self.release.wait();
                if self.committed.is_none() {
                    context.commit.commit()?;
                }
                Ok(ServiceCompletion::result(result(
                    OperationCode::OperationBrowserOpen,
                )))
            }
        }
        fn browser(id: [u8; 16], request_id: u64) -> Request {
            let mut request = request(OperationCode::OperationBrowserOpen, request_id);
            request.arguments = Some(browser_arguments(id.to_vec()));
            request
        }
        fn make_prepared(
            runtime: &mut CanonicalRuntime<ManualClock>,
            id: [u8; 16],
            request_id: u64,
            committed: bool,
        ) -> (Box<PreparedRequest>, Arc<Barrier>, Option<Arc<Barrier>>) {
            let entered = Arc::new(Barrier::new(2));
            let release = Arc::new(Barrier::new(2));
            let committed_barrier = committed.then(|| Arc::new(Barrier::new(2)));
            runtime.register_operation_service(Arc::new(BarrierEffect {
                entered: entered.clone(),
                committed: committed_barrier.clone(),
                release: release.clone(),
            }));
            let PrepareRequestOutcome::Execute(prepared) =
                runtime.prepare_request(id, browser(id, request_id))
            else {
                panic!("prepared service job")
            };
            entered.wait();
            (prepared, release, committed_barrier)
        }

        let id = [40; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 40);
        let (prepared, release, _) = make_prepared(&mut runtime, id, 1, false);
        assert_eq!(runtime.cancel_request(id, 1), 1);
        assert_eq!(
            error_code(&dequeue_responses(&mut runtime, id)[0].response),
            generated::ErrorCode::Cancelled
        );
        assert!(prepared.context().cancellation.is_cancelled());
        release.wait();
        assert_eq!(runtime.commit_request(prepared), 0);

        let id = [41; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 41);
        let (prepared, release, committed) = make_prepared(&mut runtime, id, 2, true);
        committed.unwrap().wait();
        assert_eq!(runtime.cancel_request(id, 2), 0);
        assert!(!prepared.context().cancellation.is_cancelled());
        release.wait();
        assert_eq!(runtime.commit_request(prepared), 1);
        let delivered = dequeue_responses(&mut runtime, id);
        assert_eq!(delivered.len(), 1);
        assert!(delivered[0].response.committed);

        let id = [42; 16];
        let (mut runtime, clock) = runtime_with(Role::FullApp, id, 42);
        let (prepared, release, _) = make_prepared(&mut runtime, id, 3, false);
        clock.advance(u64::from(
            metadata(OperationCode::OperationBrowserOpen)
                .unwrap()
                .max_deadline_ms,
        ));
        assert_eq!(runtime.poll_timers(), 1);
        let expired = dequeue_responses(&mut runtime, id);
        assert_eq!(
            error_code(&expired[0].response),
            generated::ErrorCode::DeadlineExceeded
        );
        release.wait();
        assert_eq!(runtime.commit_request(prepared), 0);

        let id = [43; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 43);
        let (prepared, release, _) = make_prepared(&mut runtime, id, 4, false);
        assert_eq!(runtime.disconnect(id), 1);
        release.wait();
        assert_eq!(runtime.commit_request(prepared), 0);
    }

    #[test]
    fn cleanup_registry_retries_and_audits_only_successful_backing_calls() {
        #[derive(Default)]
        struct CleanupProbe {
            fail_stream_once: AtomicBool,
            calls: Mutex<Vec<String>>,
        }
        impl RuntimeCleanupService for CleanupProbe {
            fn abort_stream(&self, _: [u8; 16], stream_id: u64) -> Result<(), LifecycleError> {
                self.calls
                    .lock()
                    .unwrap()
                    .push(format!("stream:{stream_id}"));
                if self.fail_stream_once.swap(false, Ordering::AcqRel) {
                    Err(LifecycleError::Unavailable)
                } else {
                    Ok(())
                }
            }
            fn unsubscribe(&self, _: [u8; 16], domain: i32) -> Result<(), LifecycleError> {
                self.calls
                    .lock()
                    .unwrap()
                    .push(format!("subscription:{domain}"));
                Ok(())
            }
            fn unmap_port(&self, _: [u8; 16], mapping_id: u64) -> Result<(), LifecycleError> {
                self.calls
                    .lock()
                    .unwrap()
                    .push(format!("port:{mapping_id}"));
                Ok(())
            }
            fn cancel_job(&self, _: [u8; 16], request_id: u64) -> Result<(), LifecycleError> {
                self.calls.lock().unwrap().push(format!("job:{request_id}"));
                Ok(())
            }
        }

        let id = [44; 16];
        let (mut runtime, clock) = runtime_with(Role::FullApp, id, 44);
        let cleanup = Arc::new(CleanupProbe {
            fail_stream_once: AtomicBool::new(true),
            calls: Mutex::new(Vec::new()),
        });
        runtime.register_cleanup_service(cleanup.clone());
        runtime.services.attachments.register_stream(id, 7).unwrap();
        runtime.services.attachments.register_port(id, 8).unwrap();
        assert!(matches!(
            runtime
                .services
                .begin_request(id, &request(OperationCode::OperationPing, 9)),
            BeginOutcome::Execute { .. }
        ));
        runtime.disconnect(id);
        assert!(!runtime
            .runtime_audit()
            .contains(&RuntimeAudit::StreamAborted(7)));
        clock.advance(1_000);
        runtime.poll_timers();
        assert!(runtime
            .runtime_audit()
            .contains(&RuntimeAudit::StreamAborted(7)));
        let calls = cleanup.calls.lock().unwrap();
        assert!(calls.contains(&"job:9".into()));
        assert!(calls.contains(&"port:8".into()));
        assert_eq!(calls.iter().filter(|call| *call == "stream:7").count(), 2);
        drop(calls);

        struct FailingJobs(Mutex<usize>);
        impl RuntimeCleanupService for FailingJobs {
            fn abort_stream(&self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
                Ok(())
            }
            fn unsubscribe(&self, _: [u8; 16], _: i32) -> Result<(), LifecycleError> {
                Ok(())
            }
            fn unmap_port(&self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
                Ok(())
            }
            fn cancel_job(&self, _: [u8; 16], _: u64) -> Result<(), LifecycleError> {
                *self.0.lock().unwrap() += 1;
                Err(LifecycleError::Unavailable)
            }
        }
        let id = [45; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 45);
        let failing = Arc::new(FailingJobs(Mutex::new(0)));
        runtime.register_cleanup_service(failing.clone());
        assert!(matches!(
            runtime
                .services
                .begin_request(id, &request(OperationCode::OperationPing, 10)),
            BeginOutcome::Execute { .. }
        ));
        assert_eq!(runtime.cancel_request(id, 10), 0);
        assert_eq!(runtime.poll_timers(), 0);
        assert_eq!(runtime.poll_timers(), 1);
        let forced = dequeue_responses(&mut runtime, id);
        assert_eq!(forced.len(), 1);
        assert_eq!(
            error_code(&forced[0].response),
            generated::ErrorCode::Cancelled
        );
        assert_eq!(*failing.0.lock().unwrap(), 3);
        assert_eq!(runtime.cancel_request(id, 10), 0);
        assert_eq!(*failing.0.lock().unwrap(), 3);
        assert!(runtime
            .runtime_audit()
            .contains(&RuntimeAudit::Forced(ForcedCleanup::Request(10))));
    }

    #[test]
    fn threads_race_on_one_idempotency_execution() {
        let seed_id = [20; 16];
        let (seed, _) = runtime_with(Role::FullApp, seed_id, 20);
        let principal = seed
            .services
            .attachments
            .authorize_operation(seed_id, OperationCode::OperationPing)
            .unwrap();
        let clock = Arc::new(ManualClock::default());
        let engine = Arc::new(Mutex::new(RequestEngine::new([1; 16], clock)));
        let barrier = Arc::new(Barrier::new(3));
        let mut handles = Vec::new();
        for (attachment_id, request_id) in [([21; 16], 1), ([22; 16], 2)] {
            let engine = engine.clone();
            let barrier = barrier.clone();
            let principal = principal.clone();
            handles.push(thread::spawn(move || {
                let mut request = request(OperationCode::OperationPing, request_id);
                request.idempotency_key = Some(vec![7]);
                barrier.wait();
                let outcome = engine
                    .lock()
                    .unwrap()
                    .begin(attachment_id, principal, &request);
                (attachment_id, request_id, outcome)
            }));
        }
        barrier.wait();
        let raced: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert_eq!(
            raced
                .iter()
                .filter(|(_, _, outcome)| matches!(outcome, BeginOutcome::Execute { .. }))
                .count(),
            1
        );
        assert_eq!(
            raced
                .iter()
                .filter(|(_, _, outcome)| matches!(outcome, BeginOutcome::Waiting))
                .count(),
            1
        );
        let (executor_attachment, executor_request, _) = raced
            .iter()
            .find(|(_, _, outcome)| matches!(outcome, BeginOutcome::Execute { .. }))
            .unwrap();
        let deliveries = engine.lock().unwrap().finish(
            *executor_attachment,
            *executor_request,
            result(OperationCode::OperationPing),
        );
        assert_eq!(deliveries.len(), 2);

        let bounded = Arc::new(ManualClock::default());
        let mut bounded_engine = RequestEngine::new([1; 16], bounded);
        for index in 0..super::super::request::MAX_IDEMPOTENCY_PER_PRINCIPAL {
            let attachment_id = [(30 + index / MAX_ACTIVE_REQUESTS) as u8; 16];
            let mut request = request(
                OperationCode::OperationPing,
                (index % MAX_ACTIVE_REQUESTS + 1) as u64,
            );
            request.idempotency_key = Some((index as u64).to_le_bytes().to_vec());
            assert!(matches!(
                bounded_engine.begin(attachment_id, principal.clone(), &request),
                BeginOutcome::Execute { .. }
            ));
        }
        let mut overflow = request(OperationCode::OperationPing, 1);
        overflow.idempotency_key = Some(vec![0xff; 8]);
        let BeginOutcome::Terminal(response) = bounded_engine.begin([99; 16], principal, &overflow)
        else {
            panic!("principal idempotency bound")
        };
        assert_eq!(
            error_code(&response),
            generated::ErrorCode::ResourceExhausted
        );
        assert_eq!(
            super::super::request::MAX_IDEMPOTENCY_SERVER,
            super::super::core::MAX_CLIENTS * super::super::request::MAX_IDEMPOTENCY_PER_PRINCIPAL
        );
    }

    #[test]
    fn terminal_rejections_timers_and_forbidden_handler_errors_are_bounded() {
        let id = [23; 16];
        let (mut runtime, clock) = runtime_with(Role::FullApp, id, 23);
        let unsupported = Request {
            request_id: 1,
            operation: 999,
            deadline_ms: 1,
            ..Default::default()
        };
        assert!(matches!(
            runtime.services.begin_request(id, &unsupported),
            BeginOutcome::Terminal(_)
        ));
        assert_eq!(
            runtime.services.begin_request(id, &unsupported),
            BeginOutcome::DuplicateIgnored
        );

        let invalid = Request {
            request_id: 2,
            operation: OperationCode::OperationPing as i32,
            deadline_ms: 5_000,
            arguments: Some(generated::OperationArguments {
                value: Some(operation_arguments::Value::Agent(Default::default())),
            }),
            ..Default::default()
        };
        assert!(matches!(
            runtime.services.begin_request(id, &invalid),
            BeginOutcome::Terminal(_)
        ));
        assert_eq!(
            runtime.services.begin_request(id, &invalid),
            BeginOutcome::DuplicateIgnored
        );

        let forbidden = request(OperationCode::OperationPing, 3);
        assert!(matches!(
            runtime.services.begin_request(id, &forbidden),
            BeginOutcome::Execute { .. }
        ));
        let failed = runtime
            .services
            .fail_request(id, 3, generated::ErrorCode::ProtocolViolation);
        assert_eq!(
            error_code(&failed[0].response),
            generated::ErrorCode::Internal
        );

        let committed = request(OperationCode::OperationPing, 4);
        runtime.services.begin_request(id, &committed);
        runtime.services.mark_request_committed(id, 4);
        clock.advance(5_000);
        assert_eq!(runtime.services.poll_timers(), 0);
        assert!(runtime
            .services
            .requests
            .lock()
            .unwrap()
            .audit_events()
            .iter()
            .any(|event| event.request_id == 4 && event.kind == AuditKind::LateDeadline));
        runtime
            .services
            .finish_request(id, 4, result(OperationCode::OperationPing));

        let mut cached = request(OperationCode::OperationPing, 5);
        cached.idempotency_key = Some(vec![5]);
        runtime.services.begin_request(id, &cached);
        runtime
            .services
            .finish_request(id, 5, result(OperationCode::OperationPing));
        clock.advance(super::super::request::IDEMPOTENCY_TTL_MS);
        runtime.services.poll_timers();

        let cleanup = request(OperationCode::OperationPing, 6);
        runtime.services.begin_request(id, &cleanup);
        assert_eq!(runtime.services.request_active_count(id), 1);
        runtime.services.attachments.close_at(id, clock.now_ms());
        assert_eq!(runtime.services.request_active_count(id), 0);
        assert!(runtime
            .services
            .runtime_audit()
            .contains(&RuntimeAudit::RequestCancelled(6)));

        let requests = runtime.services.requests.lock().unwrap();
        assert!(requests
            .audit_events()
            .iter()
            .any(|event| event.request_id == 5 && event.kind == AuditKind::IdempotencyEvicted));
        assert!(requests.tombstone_count(id) <= super::super::request::MAX_REQUEST_TOMBSTONES);
    }

    #[test]
    fn projection_materializes_typed_deltas_and_domain_coalescing_resyncs_each_domain() {
        let mut projection = ClientProjection::default();
        projection
            .apply_snapshot(
                [1; 16],
                Snapshot {
                    domain: Domain::Workspaces as i32,
                    revision: 1,
                    complete: true,
                    value: Some(snapshot::Value::Workspaces(Default::default())),
                },
            )
            .unwrap();
        projection
            .apply_delta(Delta {
                domain: Domain::Workspaces as i32,
                revision: 2,
                change: Some(delta::Change::Workspaces(generated::WorkspaceDelta {
                    upserted: vec![generated::WorkspaceState {
                        workspace_id: "workspace".into(),
                        name: "first".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                })),
            })
            .unwrap();
        let Some(snapshot::Value::Workspaces(workspaces)) = projection.value(Domain::Workspaces)
        else {
            panic!("typed projection")
        };
        assert_eq!(workspaces.workspaces[0].name, "first");
        projection
            .apply_delta(Delta {
                domain: Domain::Workspaces as i32,
                revision: 3,
                change: Some(delta::Change::Workspaces(generated::WorkspaceDelta {
                    removed_ids: vec!["workspace".into()],
                    ..Default::default()
                })),
            })
            .unwrap();
        let Some(snapshot::Value::Workspaces(workspaces)) = projection.value(Domain::Workspaces)
        else {
            panic!("typed projection")
        };
        assert!(workspaces.workspaces.is_empty());

        let id = [24; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 24);
        runtime
            .services
            .publish_state(
                Domain::Session,
                value(Domain::Session, 2),
                change(Domain::Session, 2),
                [2; 16],
            )
            .unwrap();
        runtime
            .services
            .publish_state(
                Domain::Panes,
                value(Domain::Panes, 2),
                change(Domain::Panes, 2),
                [2; 16],
            )
            .unwrap();
        let events = runtime
            .services
            .attachment_runtime
            .get_mut(&id)
            .unwrap()
            .drain_state();
        for domain in [Domain::Session, Domain::Panes] {
            assert!(events.iter().any(|event| {
                matches!(event, StateDelivery::Resync(resync) if resync.domain == domain as i32)
            }));
        }
    }

    #[test]
    fn semantic_payload_bounds_reject_oversized_strings_repeated_fields_and_snapshots() {
        let pane_metadata = metadata(OperationCode::OperationPaneGet).unwrap();
        let oversized = generated::OperationArguments {
            value: Some(operation_arguments::Value::Selector(
                generated::ResourceSelector {
                    pane_id: Some("x".repeat(4_097)),
                    ..Default::default()
                },
            )),
        };
        assert!(!validate_arguments(pane_metadata, &oversized));

        let events = generated::OperationArguments {
            value: Some(operation_arguments::Value::EventSubscription(
                generated::EventSubscription {
                    domains: vec![Domain::Session as i32; 65],
                    ..Default::default()
                },
            )),
        };
        assert!(!validate_arguments(
            metadata(OperationCode::OperationEventsSubscribe).unwrap(),
            &events
        ));

        let mut state = RuntimeState::empty([1; 16], "session");
        let oversized_state = generated::WorkspaceCatalogState {
            workspaces: (0..65)
                .map(|index| generated::WorkspaceState {
                    workspace_id: format!("workspace-{index}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(
            state.publish(
                Domain::Workspaces,
                snapshot::Value::Workspaces(oversized_state),
                delta::Change::Workspaces(Default::default()),
                [2; 16],
            ),
            Err(StateError::PayloadMismatch)
        );
        assert_eq!(state.revision(Domain::Workspaces).unwrap(), 1);
    }

    #[test]
    fn api_runtime_validator_rejects_empty_required_groups() {
        for operation in [
            OperationCode::OperationAgentStart,
            OperationCode::OperationLayoutApply,
            OperationCode::OperationLayoutSetSplitRatio,
        ] {
            let arguments = generated::OperationArguments {
                value: Some(operation_arguments::Value::Api(default_api_arguments(
                    operation,
                ))),
            };
            assert!(
                !validate_arguments(metadata(operation).unwrap(), &arguments),
                "empty {} request passed recursive semantic validation",
                operation.as_str_name()
            );
        }
    }

    #[test]
    fn semantic_predicate_table_rejects_wrong_lengths_empty_ids_and_duplicates() {
        let id = [1; 16];
        let browser = browser_arguments;
        assert!(validate_arguments(
            metadata(OperationCode::OperationBrowserOpen).unwrap(),
            &browser(id.to_vec())
        ));
        for invalid in [vec![1; 15], vec![0; 16]] {
            assert!(!validate_arguments(
                metadata(OperationCode::OperationBrowserOpen).unwrap(),
                &browser(invalid)
            ));
        }

        let listener = |listener_id| generated::OperationArguments {
            value: Some(operation_arguments::Value::Port(generated::PortOperation {
                action: Some(generated::port_operation::Action::ListenerId(listener_id)),
            })),
        };
        for invalid in [vec![1; 31], vec![0; 32]] {
            assert!(!validate_arguments(
                metadata(OperationCode::OperationPortUnpublish).unwrap(),
                &listener(invalid)
            ));
        }

        let clipboard = |object_id: &str, digest: Vec<u8>| generated::OperationArguments {
            value: Some(operation_arguments::Value::Clipboard(
                generated::ClipboardRequest {
                    media_class: generated::ClipboardMediaClass::Text as i32,
                    object_id: Some(object_id.into()),
                    offer: Some(generated::ClipboardOffer {
                        object_id: object_id.into(),
                        media_type: "text/plain".into(),
                        declared_size: 1,
                        sha256: digest,
                        text: None,
                    }),
                    workspace_id: "workspace".into(),
                    pane_id: "pane".into(),
                    ownership_generation: 1,
                    target_attachment_id: id.to_vec(),
                },
            )),
        };
        for invalid in [clipboard("", vec![1; 32]), clipboard("object", vec![1; 31])] {
            assert!(!validate_arguments(
                metadata(OperationCode::OperationClipboardWriteText).unwrap(),
                &invalid
            ));
        }

        let duplicate_domains = generated::OperationArguments {
            value: Some(operation_arguments::Value::EventSubscription(
                generated::EventSubscription {
                    domains: vec![Domain::Session as i32, Domain::Session as i32],
                    ..Default::default()
                },
            )),
        };
        assert!(!validate_arguments(
            metadata(OperationCode::OperationEventsSubscribe).unwrap(),
            &duplicate_domains
        ));
        let duplicate_nodes = generated::OperationArguments {
            value: Some(operation_arguments::Value::Layout(generated::LayoutSpec {
                workspace_id: "workspace".into(),
                nodes: vec![
                    generated::LayoutNode {
                        node_id: "same".into(),
                        ..Default::default()
                    },
                    generated::LayoutNode {
                        node_id: "same".into(),
                        ..Default::default()
                    },
                ],
            })),
        };
        assert!(!validate_arguments(
            metadata(OperationCode::OperationLayoutApply).unwrap(),
            &duplicate_nodes
        ));

        let peer = generated::PeerState {
            attachment_id: vec![1; 16],
            client_instance_id: vec![2; 16],
            ..Default::default()
        };
        let snapshot = |peers| Snapshot {
            domain: Domain::PeerCatalog as i32,
            revision: 1,
            complete: true,
            value: Some(snapshot::Value::PeerCatalog(generated::PeerCatalogState {
                peers,
            })),
        };
        assert!(super::super::state::validate_snapshot(&snapshot(vec![peer.clone()])).is_ok());
        for peers in [
            vec![generated::PeerState {
                attachment_id: vec![1; 15],
                ..peer.clone()
            }],
            vec![generated::PeerState {
                client_instance_id: vec![0; 16],
                ..peer.clone()
            }],
            vec![peer.clone(), peer],
        ] {
            assert!(super::super::state::validate_snapshot(&snapshot(peers)).is_err());
        }

        let listener = generated::PortRecord {
            listener_id: vec![3; 32],
            local_address: "127.0.0.1".into(),
            ..Default::default()
        };
        let port_snapshot = |listeners| Snapshot {
            domain: Domain::PortCatalog as i32,
            revision: 1,
            complete: true,
            value: Some(snapshot::Value::PortCatalog(generated::PortCatalogState {
                listeners,
                ..Default::default()
            })),
        };
        assert!(
            super::super::state::validate_snapshot(&port_snapshot(vec![listener.clone()])).is_ok()
        );
        assert!(super::super::state::validate_snapshot(&port_snapshot(vec![
            listener.clone(),
            listener
        ]))
        .is_err());
    }

    #[test]
    fn link_runtime_deadline_cleanup() {
        let id = [25; 16];
        let (mut runtime, clock) = runtime_with(Role::FullApp, id, 25);
        let healthy = [26; 16];
        let verified = VerifiedPrincipal::test_unix(1000);
        runtime.admit_attachment(healthy, verified.clone()).unwrap();
        runtime
            .negotiate_attachment(
                healthy,
                &hello(Role::FullApp, 26),
                &verified,
                generated::LinkLimits::default(),
            )
            .unwrap();
        runtime.activate_attachment(healthy, &[]).unwrap();
        runtime.services.reserve_inbound(id, 10).unwrap();
        runtime.services.release_inbound(id, 10).unwrap();
        runtime.reserve_stream_bytes(id, 10).unwrap();
        assert_eq!(runtime.aggregate_usage().0, 10);
        runtime.release_stream_bytes(id, 10).unwrap();
        assert_eq!(
            runtime.services.release_inbound(id, 1),
            Err(RuntimeError::InvalidArgument)
        );
        runtime.services.reserve_staged_object(id, "one").unwrap();
        assert_eq!(
            runtime.services.reserve_staged_object(id, "one"),
            Err(RuntimeError::ResourceExhausted)
        );
        runtime
            .services
            .reserve_staged_bytes(id, "one", 10)
            .unwrap();
        assert_eq!(runtime.services.aggregate_usage(), (0, 10, 1));
        runtime.services.release_staged_object(id, "one").unwrap();
        assert_eq!(runtime.services.aggregate_usage(), (0, 0, 0));

        let graphics_bytes = 17;
        let graphics_stream = runtime
            .publish_graphics(
                id,
                vec![graphics_blob("deadline-cleanup", vec![7; graphics_bytes])],
                graphics_baseline("deadline-cleanup"),
            )
            .unwrap()[0];
        runtime
            .services
            .credit_graphics(id, graphics_stream, 1)
            .unwrap();
        assert_eq!(runtime.services.aggregate_usage().0, graphics_bytes);
        assert_eq!(runtime.services.pending_graphics.len(), 1);
        assert_eq!(runtime.services.ready_graphics.len(), 1);

        let runtime_attachment = runtime.services.attachment_runtime.get_mut(&id).unwrap();
        runtime_attachment.drain_state();
        for message_id in 1..=(super::super::core::MAX_RELIABLE_MESSAGES
            - super::super::core::CONTROL_RESERVE_MESSAGES)
        {
            runtime_attachment
                .enqueue_reliable(
                    Envelope {
                        message_id: message_id as u64,
                        ..Default::default()
                    },
                    clock.now_ms(),
                )
                .unwrap();
        }
        assert_eq!(
            runtime_attachment.enqueue_reliable(Envelope::default(), clock.now_ms()),
            Err(RuntimeError::ResourceExhausted)
        );
        clock.advance(30_000);
        runtime.services.poll_timers();
        assert!(!runtime.services.attachment_runtime.contains_key(&id));
        assert_eq!(runtime.services.aggregate_usage().0, 0);
        assert!(runtime.services.pending_graphics.is_empty());
        assert!(runtime.services.ready_graphics.is_empty());
        runtime.services.poll_timers();
        assert_eq!(runtime.services.aggregate_usage().0, 0);
        assert_eq!(runtime.attachment_role(healthy), Ok(Role::FullApp));
        assert!(runtime.claim_or_owned_target(healthy, "pane").is_ok());

        let hard_close_id = [46; 16];
        let (mut hard_close, _) = runtime_with(Role::FullApp, hard_close_id, 46);
        let attachment = hard_close
            .services
            .attachment_runtime
            .get_mut(&hard_close_id)
            .unwrap();
        attachment.drain_state();
        for request_id in 1..=(super::super::core::MAX_RELIABLE_MESSAGES
            - super::super::core::CONTROL_RESERVE_MESSAGES) as u64
        {
            attachment
                .enqueue_terminal(
                    Response {
                        request_id,
                        committed: true,
                        outcome: Some(response::Outcome::Result(result(
                            OperationCode::OperationPing,
                        ))),
                    },
                    false,
                    0,
                )
                .unwrap();
        }
        for request_id in 1..=super::super::core::CONTROL_RESERVE_MESSAGES as u64 {
            attachment
                .enqueue_terminal(
                    Response {
                        request_id: 1_000 + request_id,
                        committed: false,
                        outcome: Some(response::Outcome::Error(generated::Error {
                            code: generated::ErrorCode::Unavailable as i32,
                            detail: String::new(),
                        })),
                    },
                    true,
                    0,
                )
                .unwrap();
        }
        assert_eq!(
            attachment.scheduler.reliable_usage(),
            (
                super::super::core::MAX_RELIABLE_MESSAGES,
                attachment.scheduler.reliable_usage().1
            )
        );
        assert_eq!(
            attachment.scheduler.reserve_usage().0,
            super::super::core::CONTROL_RESERVE_MESSAGES
        );
        assert_eq!(
            hard_close
                .handle_request(hard_close_id, request(OperationCode::OperationPing, 10_000),),
            RequestDispatch::AttachmentClosed
        );
        assert!(!hard_close
            .services
            .attachment_runtime
            .contains_key(&hard_close_id));
    }

    fn signed_artifact(
        payload: &[u8],
        sender: &str,
        sequence: u64,
    ) -> (generated::ArtifactPurpose, UpdateManifestVerifier) {
        let key = SigningKey::from_bytes(&[42; 32]);
        let now = unix_time_seconds();
        let manifest = generated::UpdateManifest {
            format_version: 1,
            key_id: "release".into(),
            channel: generated::UpdateChannel::Stable as i32,
            version: "test".into(),
            build_id: "test-build".into(),
            protocol_major_min: 1,
            protocol_major_max: 1,
            protocol_minor_max: 0,
            target_triple: crate::build_info::TARGET_TRIPLE.into(),
            size: payload.len() as u64,
            sha256: Sha256::digest(payload).to_vec(),
            created_unix_seconds: now.saturating_sub(1),
            expires_unix_seconds: now + 60,
            anti_rollback_sequence: sequence,
            target_os: target_os() as i32,
            target_arch: target_arch() as i32,
        };
        let bytes = manifest.encode_to_vec();
        let mut message = b"AXIS-UPDATE-MANIFEST-V1\0".to_vec();
        message.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        message.extend_from_slice(&bytes);
        let signed = generated::SignedUpdateManifest {
            manifest_protobuf: bytes,
            signatures: vec![generated::UpdateSignature {
                key_id: "release".into(),
                signature: key.sign(&message).to_bytes().to_vec(),
            }],
        };
        (
            generated::ArtifactPurpose {
                object_id: sender.into(),
                signed_manifest: Some(signed),
            },
            UpdateManifestVerifier::new([("release".into(), key.verifying_key().to_bytes())])
                .unwrap(),
        )
    }

    fn transfer_artifact(
        runtime: &mut CanonicalRuntime<ManualClock>,
        id: [u8; 16],
        stream_id: u64,
        sender: &str,
        payload: &[u8],
        sequence: u64,
    ) -> StreamDispatch {
        use generated::stream_open::Purpose;
        let (purpose, verifier) = signed_artifact(payload, sender, sequence);
        if runtime.services.pending_artifacts.is_empty()
            && runtime.services.finalized_artifacts.is_empty()
        {
            runtime.install_update_manifest_verifier(verifier).unwrap();
        }
        let opened = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id,
                    direction: generated::StreamDirection::ClientToServer as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::Artifact(purpose)),
                }),
            )
            .unwrap();
        assert_eq!(opened.outbound_queued, 1);
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Data(generated::StreamData {
                    stream_id,
                    offset: 0,
                    data: payload.to_vec(),
                }),
            )
            .unwrap();
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id,
                    final_length: Some(payload.len() as u64),
                    sha256: Some(Sha256::digest(payload).to_vec()),
                }),
            )
            .unwrap()
    }

    #[test]
    fn inbound_artifact_accepts_completes_claims_and_releases_with_exact_ownership() {
        let id = [71; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 71);
        runtime
            .install_stream_storage(Box::new(ExportingMemoryStorage::default()))
            .unwrap();
        while runtime.writer_dequeue(id).is_some() {}
        let completed = transfer_artifact(&mut runtime, id, 71, "sender-a", b"artifact-a", 1);
        let receiver = completed.finalized.unwrap().object_id;
        assert_ne!(receiver, "sender-a");
        assert_eq!(
            runtime.claim_finalized_artifact([72; 16], generated::UpdateChannel::Stable),
            Err(RuntimeError::FailedPrecondition)
        );
        let claimed = runtime
            .claim_finalized_artifact(id, generated::UpdateChannel::Stable)
            .unwrap();
        assert_eq!(claimed.receiver_object_id, receiver);
        assert_eq!(claimed.sender_object_id, "sender-a");
        assert_eq!(claimed.identity.object_id, "sender-a");
        assert_eq!(
            claimed.identity.channel,
            generated::UpdateChannel::Stable as i32
        );
        assert_eq!(claimed.identity.anti_rollback_sequence, 1);
        assert_eq!(
            claimed.identity.artifact_sha256,
            Sha256::digest(b"artifact-a").to_vec()
        );
        assert_eq!(claimed.declared_size, 10);
        assert_eq!(claimed.sha256, Sha256::digest(b"artifact-a").to_vec());
        assert!(claimed.export_path.exists());
        assert_eq!(
            runtime.claim_finalized_artifact(id, generated::UpdateChannel::Stable),
            Err(RuntimeError::FailedPrecondition)
        );
        runtime.release_finalized_artifact(id, &receiver).unwrap();
        assert!(!claimed.export_path.exists());
        let bodies = std::iter::from_fn(|| runtime.writer_dequeue(id))
            .filter_map(|bytes| decode_envelope(&bytes).ok()?.body)
            .collect::<Vec<_>>();
        assert!(bodies.iter().any(|body| matches!(body, generated::envelope::Body::StreamAccept(value) if value.stream_id == 71)));
        assert!(bodies.iter().any(|body| matches!(body, generated::envelope::Body::StreamComplete(value) if value.stream_id == 71)));
    }

    #[test]
    fn inbound_artifact_bad_signature_aborts_before_storage_or_credit_without_disconnect() {
        use generated::stream_open::Purpose;

        let id = [72; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 72);
        let storage = ExportingMemoryStorage::default();
        let creates = storage.creates.clone();
        runtime.install_stream_storage(Box::new(storage)).unwrap();
        while runtime.writer_dequeue(id).is_some() {}
        let (mut purpose, verifier) = signed_artifact(b"artifact", "sender", 1);
        runtime.install_update_manifest_verifier(verifier).unwrap();
        purpose.signed_manifest.as_mut().unwrap().signatures[0].signature[0] ^= 1;

        let rejected = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 1,
                    direction: generated::StreamDirection::ClientToServer as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::Artifact(purpose)),
                }),
            )
            .unwrap();

        assert_eq!(rejected.outbound_queued, 1);
        assert_eq!(creates.load(AtomicOrdering::Relaxed), 0);
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
        assert!(runtime.services.pending_artifacts.is_empty());
        assert!(runtime.services.attachment_runtime.contains_key(&id));
        let bodies = std::iter::from_fn(|| runtime.writer_dequeue(id))
            .filter_map(|bytes| decode_envelope(&bytes).ok()?.body)
            .collect::<Vec<_>>();
        assert_eq!(
            bodies
                .iter()
                .filter(|body| matches!(body, generated::envelope::Body::StreamAbort(_)))
                .count(),
            1
        );
        assert!(!bodies
            .iter()
            .any(|body| matches!(body, generated::envelope::Body::StreamAccept(_))));
    }

    #[test]
    fn inbound_artifact_fails_closed_for_ambiguity_policy_refresh_digest_and_disconnect() {
        use generated::stream_open::Purpose;
        let id = [73; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 73);
        runtime
            .install_stream_storage(Box::new(ExportingMemoryStorage::default()))
            .unwrap();
        transfer_artifact(&mut runtime, id, 1, "sender-1", b"one", 1);
        transfer_artifact(&mut runtime, id, 2, "sender-2", b"two", 2);
        assert_eq!(
            runtime.claim_finalized_artifact(id, generated::UpdateChannel::Stable),
            Err(RuntimeError::FailedPrecondition)
        );

        let status = generated::UpdateStatusState {
            activated_sequences: vec![generated::ActivatedSequence {
                channel: "stable".into(),
                highest_sequence: 10,
            }],
            ..Default::default()
        };
        runtime
            .state
            .lock()
            .unwrap()
            .publish(
                Domain::UpdateStatus,
                snapshot::Value::UpdateStatus(status.clone()),
                delta::Change::UpdateStatus(generated::UpdateStatusDelta {
                    current: Some(status),
                }),
                [99; 16],
            )
            .unwrap();
        let (rollback, _) = signed_artifact(b"old", "sender-old", 10);
        let rejected = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 3,
                    direction: generated::StreamDirection::ClientToServer as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::Artifact(rollback)),
                }),
            )
            .unwrap();
        assert_eq!(rejected.outbound_queued, 1);
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));

        let (bad, _) = signed_artifact(b"good", "sender-bad", 11);
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 4,
                    direction: generated::StreamDirection::ClientToServer as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::Artifact(bad)),
                }),
            )
            .unwrap();
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Data(generated::StreamData {
                    stream_id: 4,
                    offset: 0,
                    data: b"evil".to_vec(),
                }),
            )
            .unwrap();
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id: 4,
                    final_length: Some(4),
                    sha256: Some(Sha256::digest(b"evil").to_vec()),
                }),
            )
            .unwrap();
        assert!(!runtime.services.pending_artifacts.contains_key(&(id, 4)));
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
        assert!(runtime.services.attachment_runtime.contains_key(&id));
        runtime.disconnect(id);
        assert!(runtime.services.finalized_artifacts.is_empty());
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
    }

    #[test]
    fn generic_stream_api_stages_finalizes_and_disconnects_without_leaks() {
        use generated::stream_open::Purpose;

        let id = [61; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 61);
        while runtime.writer_dequeue(id).is_some() {}
        let payload = b"\x89PNG\r\n\x1a\ncanonical fragmented blob";
        let open = generated::StreamOpen {
            stream_id: 7,
            direction: generated::StreamDirection::ClientToServer as i32,
            initial_credit_bytes: 0,
            purpose: Some(Purpose::ClipboardBlob(generated::ClipboardBlobPurpose {
                object_id: "a".repeat(64),
                media_type: "image/png".into(),
                declared_size: payload.len() as u64,
                sha256: Sha256::digest(payload).to_vec(),
            })),
        };
        let opened = runtime
            .stream_message(id, StreamPeer::Remote, StreamMessage::Open(open))
            .unwrap();
        assert_eq!(opened.outbound_queued, 1);
        for (offset, chunk) in [
            (0, &payload[..3]),
            (3, &payload[3..13]),
            (13, &payload[13..]),
        ] {
            let dispatch = runtime
                .stream_message(
                    id,
                    StreamPeer::Remote,
                    StreamMessage::Data(generated::StreamData {
                        stream_id: 7,
                        offset,
                        data: chunk.to_vec(),
                    }),
                )
                .unwrap();
            assert!(matches!(dispatch.effect, StreamEffect::Data { .. }));
        }
        let completed = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id: 7,
                    final_length: Some(payload.len() as u64),
                    sha256: Some(Sha256::digest(payload).to_vec()),
                }),
            )
            .unwrap();
        let receiver_id = completed.finalized.as_ref().unwrap().object_id.clone();
        assert_ne!(receiver_id, "a".repeat(64));
        assert!(matches!(completed.effect, StreamEffect::Released(_)));
        let paste = runtime.take_finalized_clipboard_paste().unwrap();
        assert_eq!(paste.attachment_id, id);
        assert_eq!(paste.receiver_object_id, receiver_id);
        assert_eq!(paste.media_type, "image/png");
        assert_eq!(paste.declared_size, payload.len() as u64);
        assert_eq!(paste.sha256, Sha256::digest(payload).to_vec());
        assert!(runtime.take_finalized_clipboard_paste().is_none());
        runtime.delete_staged_object(&receiver_id);
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
        let bodies = std::iter::from_fn(|| runtime.writer_dequeue(id))
            .filter_map(|bytes| {
                decode_envelope(&bytes)
                    .ok()
                    .and_then(|envelope| envelope.body)
            })
            .collect::<Vec<_>>();
        assert!(bodies
            .iter()
            .any(|body| matches!(body, generated::envelope::Body::StreamComplete(value) if value.stream_id == 7)));

        let partial = generated::StreamOpen {
            stream_id: 8,
            direction: generated::StreamDirection::ClientToServer as i32,
            initial_credit_bytes: 0,
            purpose: Some(Purpose::ClipboardBlob(generated::ClipboardBlobPurpose {
                object_id: "b".repeat(64),
                media_type: "image/png".into(),
                declared_size: 4,
                sha256: Sha256::digest(b"part").to_vec(),
            })),
        };
        runtime
            .stream_message(id, StreamPeer::Remote, StreamMessage::Open(partial))
            .unwrap();
        assert_eq!(runtime.aggregate_usage(), (0, 0, 1));
        runtime.disconnect(id);
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
    }

    #[test]
    fn link_client_reconnect_cleanup_aborts_old_resources_and_starts_fresh_attachment() {
        struct Scheduled;
        impl OperationService for Scheduled {
            fn handle_browser_open(
                &self,
                context: &RequestContext,
                _: generated::ApiOperationArguments,
            ) -> ServiceResult {
                Ok(ServiceCompletion::scheduled(OperationKey {
                    attachment_id: context.authority.attachment_id,
                    request_id: context.request_id,
                }))
            }
        }

        let old = [61; 16];
        let fresh = [62; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, old, 61);
        runtime.register_operation_service(Arc::new(Scheduled));
        runtime.subscribe_state(old, Domain::Session).unwrap();
        let mut pending = request(OperationCode::OperationBrowserOpen, 1);
        pending.arguments = Some(browser_arguments(old.to_vec()));
        assert_eq!(
            runtime.handle_request(old, pending),
            RequestDispatch::Pending
        );
        let principal = runtime
            .services
            .attachments
            .verified_principal(&old)
            .unwrap()
            .proto();
        runtime
            .begin_client_effect(
                OperationKey {
                    attachment_id: old,
                    request_id: 1,
                },
                generated::ClientEffect {
                    request_id: 1,
                    initiating_principal: Some(principal),
                    workspace_id: "workspace".into(),
                    pane_id: "pane".into(),
                    ownership_generation: 1,
                    target_attachment_id: old.to_vec(),
                    required_capability: Capability::BrowserOpen as i32,
                    effect: Some(generated::client_effect::Effect::BrowserOpen(
                        generated::BrowserTarget {
                            url: "https://example.invalid".into(),
                            workspace_id: "workspace".into(),
                            pane_id: "pane".into(),
                            ownership_generation: 1,
                            target_attachment_id: old.to_vec(),
                        },
                    )),
                },
                ServiceCompletion::result(result(OperationCode::OperationBrowserOpen)),
            )
            .unwrap();
        runtime
            .stream_message(
                old,
                StreamPeer::Local,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 7,
                    direction: generated::StreamDirection::ServerToClient as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(generated::stream_open::Purpose::GraphicsBlob(
                        graphics_blob("reconnect-cleanup", vec![1]).purpose,
                    )),
                }),
            )
            .unwrap();
        assert!(runtime.services.attachment_runtime[&old]
            .subscription_cursors
            .contains_key(&Domain::Session));
        assert_eq!(runtime.services.pending_client_effects.len(), 1);
        assert!(runtime
            .services
            .attachments
            .streams(old)
            .unwrap()
            .record(7)
            .is_some());

        runtime.abort_attachment_streams(old).unwrap();
        runtime.disconnect(old);
        assert!(!runtime.services.attachment_runtime.contains_key(&old));
        assert!(runtime.services.pending_client_effects.is_empty());
        assert!(runtime.services.client_effect_correlations.is_empty());
        assert_eq!(
            runtime.services.requests.lock().unwrap().active_count(old),
            0
        );

        let verified = VerifiedPrincipal::test_unix(1000);
        let hello = hello(Role::FullApp, 62);
        assert!(hello.reconnect.is_none());
        runtime.admit_attachment(fresh, verified.clone()).unwrap();
        runtime
            .negotiate_attachment(fresh, &hello, &verified, generated::LinkLimits::default())
            .unwrap();
        runtime.activate_attachment(fresh, &[]).unwrap();
        assert!(runtime.services.attachment_runtime.contains_key(&fresh));
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
        assert!(runtime
            .services
            .attachments
            .streams(fresh)
            .unwrap()
            .record(7)
            .is_none());
    }

    #[test]
    fn staged_object_and_server_quotas_are_exact_and_reusable() {
        let first = [63; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, first, 63);
        for object in 0..MAX_STAGED_OBJECTS_PER_ATTACHMENT {
            runtime
                .services
                .reserve_staged_object(first, &format!("object-{object}"))
                .unwrap();
        }
        assert_eq!(
            runtime.services.reserve_staged_object(first, "overflow"),
            Err(RuntimeError::ResourceExhausted)
        );
        for object in 0..MAX_STAGED_OBJECTS_PER_ATTACHMENT {
            runtime
                .services
                .release_staged_object(first, &format!("object-{object}"))
                .unwrap();
        }
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));

        let ids = [[64; 16], [65; 16], [66; 16], [67; 16]];
        for (index, id) in ids.into_iter().enumerate() {
            add_attachment(&mut runtime, Role::FullApp, id, 64 + index as u8);
            let object = format!("server-object-{index}");
            runtime.services.reserve_staged_object(id, &object).unwrap();
            runtime
                .services
                .reserve_staged_bytes(id, &object, MAX_STAGED_BYTES_PER_ATTACHMENT)
                .unwrap();
        }
        assert_eq!(runtime.aggregate_usage().1, MAX_STAGED_BYTES_SERVER);
        runtime
            .services
            .reserve_staged_object(first, "server-overflow")
            .unwrap();
        assert_eq!(
            runtime
                .services
                .reserve_staged_bytes(first, "server-overflow", 1),
            Err(RuntimeError::ResourceExhausted)
        );
        runtime
            .services
            .release_staged_object(first, "server-overflow")
            .unwrap();
        for (index, id) in ids.into_iter().enumerate() {
            runtime
                .services
                .release_staged_object(id, &format!("server-object-{index}"))
                .unwrap();
        }
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
    }

    #[test]
    fn saturated_stream_queue_keeps_control_abort_responsive() {
        use generated::stream_open::Purpose;

        let id = [62; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 62);
        while runtime.writer_dequeue(id).is_some() {}
        runtime
            .stream_message(
                id,
                StreamPeer::Local,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 9,
                    direction: generated::StreamDirection::Bidirectional as i32,
                    initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                    purpose: Some(Purpose::PortConnect(generated::PortConnectPurpose {
                        listener_id: vec![9; 32],
                        catalog_revision: 1,
                    })),
                }),
            )
            .unwrap();
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Accept(generated::StreamAccept {
                    stream_id: 9,
                    initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                }),
            )
            .unwrap();
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Credit(generated::StreamCredit {
                    stream_id: 9,
                    additional_bytes: 2 * 1024 * 1024,
                }),
            )
            .unwrap();
        for index in 0..28u64 {
            runtime
                .stream_message(
                    id,
                    StreamPeer::Local,
                    StreamMessage::Data(generated::StreamData {
                        stream_id: 9,
                        offset: index * super::super::stream::MAX_STREAM_DATA as u64,
                        data: vec![0; super::super::stream::MAX_STREAM_DATA],
                    }),
                )
                .unwrap();
        }
        assert_eq!(
            runtime
                .revoke_stream_capability(id, Capability::PortMapLoopback)
                .unwrap(),
            1
        );
        let first_four = (0..4)
            .filter_map(|_| runtime.writer_dequeue(id))
            .filter_map(|bytes| {
                decode_envelope(&bytes)
                    .ok()
                    .and_then(|envelope| envelope.body)
            })
            .collect::<Vec<_>>();
        assert!(first_four.iter().any(|body| matches!(
            body,
            generated::envelope::Body::StreamAbort(value) if value.stream_id == 9
        )));
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
    }

    #[test]
    fn finalize_queue_failure_retains_ownership_until_retry_delivery() {
        use generated::stream_open::Purpose;

        let id = [68; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 68);
        while runtime.writer_dequeue(id).is_some() {}
        let payload = b"\x89PNG\r\n\x1a\nqueued-finalize";
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 1,
                    direction: generated::StreamDirection::ClientToServer as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::ClipboardBlob(generated::ClipboardBlobPurpose {
                        object_id: "c".repeat(64),
                        media_type: "image/png".into(),
                        declared_size: payload.len() as u64,
                        sha256: Sha256::digest(payload).to_vec(),
                    })),
                }),
            )
            .unwrap();
        while runtime.writer_dequeue(id).is_some() {}
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Data(generated::StreamData {
                    stream_id: 1,
                    offset: 0,
                    data: payload.to_vec(),
                }),
            )
            .unwrap();
        assert_eq!(runtime.aggregate_usage(), (0, payload.len() as u64, 1));
        saturate_attachment_queue(&mut runtime, id);
        let dispatch = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Finish(generated::StreamFinish {
                    stream_id: 1,
                    final_length: Some(payload.len() as u64),
                    sha256: Some(Sha256::digest(payload).to_vec()),
                }),
            )
            .unwrap();
        assert_eq!(dispatch.outbound_queued, 0);
        assert_eq!(runtime.aggregate_usage(), (0, payload.len() as u64, 1));
        assert_eq!(
            runtime
                .services
                .pending_stream_terminals
                .get(&id)
                .map(VecDeque::len),
            Some(1)
        );
        for _ in 0..super::super::core::MAX_RELIABLE_MESSAGES {
            if runtime.aggregate_usage() == (0, 0, 0) {
                break;
            }
            runtime.writer_dequeue(id);
        }
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
        let mut complete_seen = false;
        while let Some(bytes) = runtime.writer_dequeue(id) {
            complete_seen |= decode_envelope(&bytes).is_ok_and(|envelope| {
                matches!(
                    envelope.body,
                    Some(generated::envelope::Body::StreamComplete(value)) if value.stream_id == 1
                )
            });
        }
        assert!(complete_seen);

        runtime
            .services
            .reserve_staged_object(id, "finalized-before-close")
            .unwrap();
        runtime.services.pending_stream_terminals.insert(
            id,
            VecDeque::from([PendingStreamTerminal {
                body: StreamMessage::Complete(generated::StreamComplete { stream_id: 99 })
                    .into_body(),
                release: Some(StreamRelease {
                    stream_id: 99,
                    stage_id: Some("finalized-before-close".into()),
                    reserved_staged_bytes: 0,
                    finalized: true,
                }),
            }]),
        );
        runtime.services.hard_close_without_drain(id);
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
        assert!(runtime.services.quarantined_staged.is_empty());
    }

    #[test]
    fn revoke_processes_all_streams_before_aggregate_hard_close() {
        use generated::stream_open::Purpose;

        let id = [69; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 69);
        while runtime.writer_dequeue(id).is_some() {}
        for stream_id in 1..=2 {
            runtime
                .stream_message(
                    id,
                    StreamPeer::Local,
                    StreamMessage::Open(generated::StreamOpen {
                        stream_id,
                        direction: generated::StreamDirection::Bidirectional as i32,
                        initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                        purpose: Some(Purpose::PortConnect(generated::PortConnectPurpose {
                            listener_id: vec![stream_id as u8; 32],
                            catalog_revision: 1,
                        })),
                    }),
                )
                .unwrap();
            runtime
                .stream_message(
                    id,
                    StreamPeer::Remote,
                    StreamMessage::Accept(generated::StreamAccept {
                        stream_id,
                        initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                    }),
                )
                .unwrap();
        }
        while runtime.writer_dequeue(id).is_some() {}
        saturate_attachment_queue(&mut runtime, id);
        assert_eq!(
            runtime.revoke_stream_capability(id, Capability::PortMapLoopback),
            Err(RuntimeError::ResourceExhausted)
        );
        assert!(!runtime.services.attachment_runtime.contains_key(&id));
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
    }

    #[test]
    fn draining_open_is_typed_unavailable_and_streaming_completion_is_canonical() {
        use generated::stream_open::Purpose;

        let id = [70; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 70);
        while runtime.writer_dequeue(id).is_some() {}
        runtime.services.attachments.drain_for_test(id).unwrap();
        let dispatch = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 1,
                    direction: generated::StreamDirection::Bidirectional as i32,
                    initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                    purpose: Some(Purpose::PortConnect(generated::PortConnectPurpose {
                        listener_id: vec![1; 32],
                        catalog_revision: 1,
                    })),
                }),
            )
            .unwrap();
        assert_eq!(dispatch.outbound_queued, 1);
        let abort = runtime
            .writer_dequeue(id)
            .and_then(|bytes| decode_envelope(&bytes).ok())
            .and_then(|envelope| envelope.body);
        assert!(matches!(
            abort,
            Some(generated::envelope::Body::StreamAbort(generated::StreamAbort {
                error: Some(generated::Error { code, .. }),
                ..
            })) if code == generated::ErrorCode::Unavailable as i32
        ));
        let malformed = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 2,
                    direction: 99,
                    initial_credit_bytes: u64::MAX,
                    purpose: None,
                }),
            )
            .unwrap();
        assert_eq!(malformed.outbound_queued, 1);
        let abort = runtime
            .writer_dequeue(id)
            .and_then(|bytes| decode_envelope(&bytes).ok())
            .and_then(|envelope| envelope.body);
        assert!(matches!(
            abort,
            Some(generated::envelope::Body::StreamAbort(generated::StreamAbort {
                error: Some(generated::Error { code, .. }),
                ..
            })) if code == generated::ErrorCode::InvalidArgument as i32
        ));

        let streaming_id = [71; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, streaming_id, 71);
        while runtime.writer_dequeue(streaming_id).is_some() {}
        runtime
            .stream_message(
                streaming_id,
                StreamPeer::Local,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 2,
                    direction: generated::StreamDirection::ServerToClient as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::TerminalOutput(generated::TerminalOutputPurpose {
                        pane_id: "pane".into(),
                        model_revision: 1,
                    })),
                }),
            )
            .unwrap();
        runtime
            .stream_message(
                streaming_id,
                StreamPeer::Remote,
                StreamMessage::Accept(generated::StreamAccept {
                    stream_id: 2,
                    initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                }),
            )
            .unwrap();
        runtime
            .stream_message(
                streaming_id,
                StreamPeer::Local,
                StreamMessage::HalfClose(generated::StreamHalfClose {
                    stream_id: 2,
                    direction: generated::HalfCloseDirection::SenderToReceiver as i32,
                }),
            )
            .unwrap();
        runtime
            .stream_message(
                streaming_id,
                StreamPeer::Remote,
                StreamMessage::HalfClose(generated::StreamHalfClose {
                    stream_id: 2,
                    direction: generated::HalfCloseDirection::ReceiverToSender as i32,
                }),
            )
            .unwrap();
        let completed = runtime.complete_streaming(streaming_id, 2).unwrap();
        assert!(matches!(completed.effect, StreamEffect::Released(_)));
        assert_eq!(
            runtime
                .services
                .attachments
                .streams(streaming_id)
                .unwrap()
                .active_count(),
            0
        );
    }

    #[test]
    fn duplicate_open_preempts_replacement_validation_and_releases_once() {
        use generated::stream_open::Purpose;

        let id = [72; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 72);
        while runtime.writer_dequeue(id).is_some() {}
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 1,
                    direction: generated::StreamDirection::ClientToServer as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::ClipboardBlob(generated::ClipboardBlobPurpose {
                        object_id: "d".repeat(64),
                        media_type: "image/png".into(),
                        declared_size: 1,
                        sha256: Sha256::digest(b"x").to_vec(),
                    })),
                }),
            )
            .unwrap();
        assert_eq!(runtime.aggregate_usage(), (0, 0, 1));
        let duplicate = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 1,
                    direction: 99,
                    initial_credit_bytes: u64::MAX,
                    purpose: None,
                }),
            )
            .unwrap();
        assert!(matches!(duplicate.effect, StreamEffect::Released(_)));
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
        assert_eq!(
            runtime
                .services
                .attachments
                .streams(id)
                .unwrap()
                .tombstone_state(1),
            Some(generated::StreamState::Aborted)
        );
        let second = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 1,
                    direction: 99,
                    initial_credit_bytes: u64::MAX,
                    purpose: None,
                }),
            )
            .unwrap();
        assert_eq!(second.effect, StreamEffect::None);
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));

        let observer = [73; 16];
        let (mut runtime, _) = runtime_with(Role::TerminalObserve, observer, 73);
        while runtime.writer_dequeue(observer).is_some() {}
        runtime
            .stream_message(
                observer,
                StreamPeer::Local,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 2,
                    direction: generated::StreamDirection::ServerToClient as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::TerminalOutput(generated::TerminalOutputPurpose {
                        pane_id: "pane".into(),
                        model_revision: 1,
                    })),
                }),
            )
            .unwrap();
        let unauthorized_duplicate = runtime
            .stream_message(
                observer,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 2,
                    direction: generated::StreamDirection::ClientToServer as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::ClipboardBlob(generated::ClipboardBlobPurpose {
                        object_id: "blob".into(),
                        media_type: "image/png".into(),
                        declared_size: 1,
                        sha256: Sha256::digest(b"x").to_vec(),
                    })),
                }),
            )
            .unwrap();
        assert!(matches!(
            unauthorized_duplicate.effect,
            StreamEffect::Released(_)
        ));
        assert_eq!(
            runtime
                .services
                .attachments
                .streams(observer)
                .unwrap()
                .active_count(),
            0
        );
    }

    #[test]
    fn zero_stream_id_remains_envelope_fatal_before_open_admission() {
        let id = [74; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 74);
        assert_eq!(
            runtime.stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 0,
                    direction: 99,
                    initial_credit_bytes: 0,
                    purpose: None,
                }),
            ),
            Err(RuntimeError::InvalidArgument)
        );
        assert!(!runtime.services.attachment_runtime.contains_key(&id));
    }

    #[test]
    fn one_byte_declared_overrun_never_reaches_staging_accounting() {
        use generated::stream_open::Purpose;

        let id = [72; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 72);
        while runtime.writer_dequeue(id).is_some() {}
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 1,
                    direction: generated::StreamDirection::ClientToServer as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::ClipboardBlob(generated::ClipboardBlobPurpose {
                        object_id: "a".repeat(64),
                        media_type: "image/png".into(),
                        declared_size: 1,
                        sha256: Sha256::digest(b"x").to_vec(),
                    })),
                }),
            )
            .unwrap();
        assert_eq!(runtime.aggregate_usage(), (0, 0, 1));
        let rejected = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Data(generated::StreamData {
                    stream_id: 1,
                    offset: 0,
                    data: b"xy".to_vec(),
                }),
            )
            .unwrap();
        assert!(matches!(rejected.effect, StreamEffect::Released(_)));
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
    }

    #[test]
    fn link_port_relay_backpressure_removal_exact_bytes_and_dual_half_close() {
        use generated::stream_open::Purpose;
        let id = [74; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 74);
        let purpose = generated::PortConnectPurpose {
            listener_id: vec![7; 32],
            catalog_revision: 9,
        };
        let opened = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 7,
                    direction: generated::StreamDirection::Bidirectional as i32,
                    initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                    purpose: Some(Purpose::PortConnect(purpose.clone())),
                }),
            )
            .unwrap()
            .port
            .unwrap();
        assert_eq!(
            opened.event,
            PortStreamEvent::Opened {
                purpose,
                direction: generated::StreamDirection::Bidirectional,
                initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
            }
        );
        runtime
            .stream_message(
                id,
                StreamPeer::Local,
                StreamMessage::Accept(generated::StreamAccept {
                    stream_id: 7,
                    initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                }),
            )
            .unwrap();
        let credit = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Credit(generated::StreamCredit {
                    stream_id: 7,
                    additional_bytes: 3,
                }),
            )
            .unwrap()
            .port
            .unwrap();
        assert_eq!(
            credit.event,
            PortStreamEvent::Credit {
                peer: StreamPeer::Remote,
                additional_bytes: 3,
                available_bytes: super::super::stream::DEFAULT_STREAM_CREDIT + 3,
            }
        );
        let data = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Data(generated::StreamData {
                    stream_id: 7,
                    offset: 0,
                    data: b"abc".to_vec(),
                }),
            )
            .unwrap()
            .port
            .unwrap();
        assert_eq!(
            data.event,
            PortStreamEvent::Data {
                peer: StreamPeer::Remote,
                offset: 0,
                bytes: b"abc".to_vec()
            }
        );
        let data = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Data(generated::StreamData {
                    stream_id: 7,
                    offset: 3,
                    data: b"d".to_vec(),
                }),
            )
            .unwrap()
            .port
            .unwrap();
        assert!(matches!(
            data.event,
            PortStreamEvent::Data { offset: 3, .. }
        ));
        for (peer, direction) in [
            (
                StreamPeer::Remote,
                generated::HalfCloseDirection::SenderToReceiver,
            ),
            (
                StreamPeer::Local,
                generated::HalfCloseDirection::ReceiverToSender,
            ),
        ] {
            let event = runtime
                .stream_message(
                    id,
                    peer,
                    StreamMessage::HalfClose(generated::StreamHalfClose {
                        stream_id: 7,
                        direction: direction as i32,
                    }),
                )
                .unwrap()
                .port
                .unwrap();
            assert_eq!(event.event, PortStreamEvent::HalfClosed { peer, direction });
        }
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 9,
                    direction: generated::StreamDirection::Bidirectional as i32,
                    initial_credit_bytes: super::super::stream::DEFAULT_STREAM_CREDIT,
                    purpose: Some(Purpose::PortConnect(generated::PortConnectPurpose {
                        listener_id: vec![8; 32],
                        catalog_revision: 10,
                    })),
                }),
            )
            .unwrap();
        let aborted = runtime
            .abort_attachment_streams(id)
            .unwrap()
            .pop()
            .unwrap()
            .port
            .unwrap();
        assert!(matches!(
            aborted.event,
            PortStreamEvent::Aborted {
                release: Some(StreamRelease { stream_id: 9, .. }),
                ..
            }
        ));
    }

    #[test]
    fn non_port_dispatch_is_never_misclassified_as_port() {
        use generated::stream_open::Purpose;
        let id = [75; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 75);
        let dispatch = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 8,
                    direction: generated::StreamDirection::ClientToServer as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::ClipboardBlob(generated::ClipboardBlobPurpose {
                        object_id: "negative".into(),
                        media_type: "text/plain".into(),
                        declared_size: 1,
                        sha256: Sha256::digest(b"x").to_vec(),
                    })),
                }),
            )
            .unwrap();
        assert!(dispatch.port.is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn anonymous_abort_releases_accounting_without_deleting_attacker_name() {
        use generated::stream_open::Purpose;
        use std::os::unix::fs::PermissionsExt;

        let id = [73; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 73);
        while runtime.writer_dequeue(id).is_some() {}
        let root = std::env::temp_dir().join(format!("axis-runtime-stage-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        runtime
            .install_stream_storage(Box::new(
                super::super::staging::FileStreamStorage::open(&root).unwrap(),
            ))
            .unwrap();
        runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Open(generated::StreamOpen {
                    stream_id: 1,
                    direction: generated::StreamDirection::ClientToServer as i32,
                    initial_credit_bytes: 0,
                    purpose: Some(Purpose::ClipboardBlob(generated::ClipboardBlobPurpose {
                        object_id: "b".repeat(64),
                        media_type: "image/png".into(),
                        declared_size: 1,
                        sha256: Sha256::digest(b"x").to_vec(),
                    })),
                }),
            )
            .unwrap();
        let stage_id = runtime
            .services
            .attachments
            .streams(id)
            .unwrap()
            .record(1)
            .unwrap()
            .stage_id
            .clone()
            .unwrap();
        let attacker = root.join(format!(".axis-stage-{stage_id}"));
        std::fs::write(&attacker, b"attacker").unwrap();
        let dispatch = runtime
            .stream_message(
                id,
                StreamPeer::Remote,
                StreamMessage::Data(generated::StreamData {
                    stream_id: 1,
                    offset: 0,
                    data: b"xy".to_vec(),
                }),
            )
            .unwrap();
        assert!(matches!(dispatch.effect, StreamEffect::Released(_)));
        assert_eq!(runtime.aggregate_usage(), (0, 0, 0));
        assert_eq!(std::fs::read(&attacker).unwrap(), b"attacker");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn aggregate_bounds_and_appstate_adversarial_identity_are_unchanged() {
        let mut app_state = crate::app::state::AppState::test_with_adversarial_identity_state();
        app_state.assert_invariants_for_test();
        let id = [11; 16];
        let (mut runtime, _) = runtime_with(Role::FullApp, id, 11);
        runtime
            .services
            .reserve_inbound(id, MAX_INBOUND_BYTES)
            .unwrap();
        assert_eq!(
            runtime.services.reserve_inbound(id, 1),
            Err(RuntimeError::ResourceExhausted)
        );
        runtime
            .services
            .reserve_staged_object(id, "object")
            .unwrap();
        runtime
            .services
            .reserve_staged_bytes(id, "object", MAX_STAGED_BYTES_PER_ATTACHMENT)
            .unwrap();
        assert_eq!(
            runtime.services.reserve_staged_bytes(id, "object", 1),
            Err(RuntimeError::ResourceExhausted)
        );
        runtime
            .services
            .publish_state(
                Domain::Panes,
                value(Domain::Panes, 2),
                change(Domain::Panes, 2),
                [2; 16],
            )
            .unwrap();
        app_state.assert_invariants_for_test();
        // Existing adversarial identities remain owned solely by AppState until its migration task.
        let workspace = &mut app_state.workspaces[0];
        workspace.assert_invariants_for_test();
    }
}
