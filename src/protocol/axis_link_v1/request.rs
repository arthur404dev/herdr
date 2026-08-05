//! Per-attachment request lifecycle and bounded server-wide idempotency.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use prost::Message;
use sha2::{Digest, Sha256};

use super::attachment::TransportPrincipal;
use super::generated::{self, response, Error, OperationCode, Request, Response};
use super::operation::{metadata, validate_result, OperationMetadata};

pub const MAX_ACTIVE_REQUESTS: usize = 128;
pub const MAX_REQUEST_TOMBSTONES: usize = 128;
pub const MAX_AUDIT_EVENTS: usize = 1_024;
pub const IDEMPOTENCY_TTL_MS: u64 = 600_000;
pub const MAX_IDEMPOTENCY_PER_PRINCIPAL: usize = 1_024;
pub const MAX_IDEMPOTENCY_SERVER: usize = 32 * MAX_IDEMPOTENCY_PER_PRINCIPAL;
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 64;
pub const MAX_REQUEST_DEADLINE_MS: u32 = 30_000;

pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

#[derive(Clone)]
pub struct SystemClock(Arc<Instant>);
impl Default for SystemClock {
    fn default() -> Self {
        Self(Arc::new(Instant::now()))
    }
}
impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        self.0.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
    }
}

#[derive(Clone, Default)]
pub struct ManualClock(std::sync::Arc<std::sync::atomic::AtomicU64>);
impl ManualClock {
    pub fn set(&self, now_ms: u64) {
        self.0.store(now_ms, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn advance(&self, millis: u64) {
        self.0
            .fetch_add(millis, std::sync::atomic::Ordering::SeqCst);
    }
}
impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AuditKind {
    DuplicateRequest,
    LateCancel,
    LateDeadline,
    LateHandlerResult,
    TombstoneEvicted,
    IdempotencyEvicted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuditEvent {
    pub attachment_id: [u8; 16],
    pub request_id: u64,
    pub kind: AuditKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Delivery {
    pub attachment_id: [u8; 16],
    pub response: Response,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BeginOutcome {
    Execute {
        metadata: &'static OperationMetadata,
    },
    Waiting,
    Terminal(Box<Response>),
    DuplicateIgnored,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CancelOutcome {
    pub attachment_id: [u8; 16],
    pub request_id: u64,
    pub deliveries: Vec<Delivery>,
    /// Stable accounting owner for the shared execution, present only when it must be cancelled.
    pub execution_id: Option<([u8; 16], u64)>,
}

#[derive(Clone)]
struct ActiveRequest {
    operation: OperationCode,
    deadline_at_ms: u64,
    committed: bool,
    deadline_audited: bool,
    idempotency: Option<IdempotencyKey>,
}

#[derive(Clone, Default)]
struct AttachmentRequests {
    active: HashMap<u64, ActiveRequest>,
    tombstones: VecDeque<(u64, Response)>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct IdempotencyKey {
    server_instance_id: [u8; 16],
    principal: TransportPrincipal,
    operation: OperationCode,
    key: Vec<u8>,
}

#[derive(Clone)]
enum IdempotencyEntry {
    InFlight {
        digest: [u8; 32],
        /// Stable execution identity. It is not ownership by this request or attachment.
        execution_id: ([u8; 16], u64),
        committed: bool,
        waiters: Vec<([u8; 16], u64)>,
    },
    Completed {
        digest: [u8; 32],
        outcome: Box<response::Outcome>,
        committed: bool,
        expires_at_ms: u64,
        origin: ([u8; 16], u64),
    },
}

pub struct RequestEngine {
    server_instance_id: [u8; 16],
    attachments: HashMap<[u8; 16], AttachmentRequests>,
    idempotency: HashMap<IdempotencyKey, IdempotencyEntry>,
    audit: VecDeque<AuditEvent>,
    clock: Arc<dyn Clock>,
}

impl RequestEngine {
    pub fn new(server_instance_id: [u8; 16], clock: Arc<dyn Clock>) -> Self {
        Self {
            server_instance_id,
            attachments: HashMap::new(),
            idempotency: HashMap::new(),
            audit: VecDeque::new(),
            clock,
        }
    }

    pub fn begin(
        &mut self,
        attachment_id: [u8; 16],
        principal: TransportPrincipal,
        request: &Request,
    ) -> BeginOutcome {
        let now_ms = self.clock.now_ms();
        self.expire_idempotency(now_ms);
        if self.is_known(attachment_id, request.request_id) {
            self.audit(
                attachment_id,
                request.request_id,
                AuditKind::DuplicateRequest,
            );
            return BeginOutcome::DuplicateIgnored;
        }
        let operation = match OperationCode::try_from(request.operation) {
            Ok(operation) if operation != OperationCode::OperationUnspecified => operation,
            _ => {
                return BeginOutcome::Terminal(error_response(
                    request.request_id,
                    generated::ErrorCode::UnsupportedOperation,
                ));
            }
        };
        let Some(metadata) = metadata(operation) else {
            return BeginOutcome::Terminal(error_response(
                request.request_id,
                generated::ErrorCode::UnsupportedOperation,
            ));
        };
        if request.request_id == 0
            || request.deadline_ms == 0
            || request.deadline_ms > MAX_REQUEST_DEADLINE_MS
            || request.deadline_ms > metadata.max_deadline_ms
            || !metadata.argument.matches(
                request
                    .arguments
                    .as_ref()
                    .and_then(|arguments| arguments.value.as_ref()),
            )
        {
            return BeginOutcome::Terminal(error_response(
                request.request_id,
                generated::ErrorCode::InvalidArgument,
            ));
        }
        let active_count = self
            .attachments
            .get(&attachment_id)
            .map_or(0, |requests| requests.active.len());
        if active_count >= MAX_ACTIVE_REQUESTS {
            return BeginOutcome::Terminal(error_response(
                request.request_id,
                generated::ErrorCode::ResourceExhausted,
            ));
        }
        let deadline_at_ms = match now_ms.checked_add(request.deadline_ms as u64) {
            Some(deadline) => deadline,
            None => {
                return BeginOutcome::Terminal(error_response(
                    request.request_id,
                    generated::ErrorCode::InvalidArgument,
                ));
            }
        };

        let idempotency = match request.idempotency_key.as_ref() {
            None => None,
            Some(_) if !metadata.idempotent => {
                return BeginOutcome::Terminal(error_response(
                    request.request_id,
                    generated::ErrorCode::InvalidArgument,
                ));
            }
            Some(key) if key.is_empty() || key.len() > MAX_IDEMPOTENCY_KEY_BYTES => {
                return BeginOutcome::Terminal(error_response(
                    request.request_id,
                    generated::ErrorCode::InvalidArgument,
                ));
            }
            Some(key) => Some(IdempotencyKey {
                server_instance_id: self.server_instance_id,
                principal,
                operation,
                key: key.clone(),
            }),
        };

        let digest = payload_digest(operation, request.arguments.as_ref());
        if let Some(key) = idempotency.as_ref() {
            if let Some(entry) = self.idempotency.get_mut(key) {
                match entry {
                    IdempotencyEntry::InFlight {
                        digest: prior,
                        waiters,
                        ..
                    } => {
                        if prior != &digest {
                            return BeginOutcome::Terminal(error_response(
                                request.request_id,
                                generated::ErrorCode::Conflict,
                            ));
                        }
                        waiters.push((attachment_id, request.request_id));
                        self.insert_active(
                            attachment_id,
                            request.request_id,
                            operation,
                            deadline_at_ms,
                            idempotency,
                        );
                        return BeginOutcome::Waiting;
                    }
                    IdempotencyEntry::Completed {
                        digest: prior,
                        outcome,
                        committed,
                        ..
                    } => {
                        if prior != &digest {
                            return BeginOutcome::Terminal(error_response(
                                request.request_id,
                                generated::ErrorCode::Conflict,
                            ));
                        }
                        return BeginOutcome::Terminal(Box::new(Response {
                            request_id: request.request_id,
                            committed: *committed,
                            outcome: Some(outcome.as_ref().clone()),
                        }));
                    }
                }
            }
            if self.idempotency.len() >= MAX_IDEMPOTENCY_SERVER
                || self
                    .idempotency
                    .keys()
                    .filter(|candidate| candidate.principal == key.principal)
                    .count()
                    >= MAX_IDEMPOTENCY_PER_PRINCIPAL
            {
                return BeginOutcome::Terminal(error_response(
                    request.request_id,
                    generated::ErrorCode::ResourceExhausted,
                ));
            }
            self.idempotency.insert(
                key.clone(),
                IdempotencyEntry::InFlight {
                    digest,
                    execution_id: (attachment_id, request.request_id),
                    committed: false,
                    waiters: vec![(attachment_id, request.request_id)],
                },
            );
        }
        self.insert_active(
            attachment_id,
            request.request_id,
            operation,
            deadline_at_ms,
            idempotency,
        );
        BeginOutcome::Execute { metadata }
    }

    pub fn reject(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
        code: generated::ErrorCode,
    ) -> BeginOutcome {
        self.record_terminal(attachment_id, raw_error_response(request_id, code))
    }

    pub fn record_terminal(&mut self, attachment_id: [u8; 16], response: Response) -> BeginOutcome {
        if self.is_known(attachment_id, response.request_id) {
            self.audit(
                attachment_id,
                response.request_id,
                AuditKind::DuplicateRequest,
            );
            return BeginOutcome::DuplicateIgnored;
        }
        self.tombstone(attachment_id, response.clone());
        BeginOutcome::Terminal(Box::new(response))
    }

    pub fn mark_committed(&mut self, attachment_id: [u8; 16], request_id: u64) -> bool {
        let active_idempotency = self
            .attachments
            .get(&attachment_id)
            .and_then(|requests| requests.active.get(&request_id))
            .and_then(|active| active.idempotency.clone());
        if let Some(key) = active_idempotency {
            let waiters = match self.idempotency.get_mut(&key) {
                Some(IdempotencyEntry::InFlight {
                    committed, waiters, ..
                }) => {
                    *committed = true;
                    waiters.clone()
                }
                _ => Vec::new(),
            };
            for (waiter_attachment, waiter_request) in waiters {
                if let Some(active) = self
                    .attachments
                    .get_mut(&waiter_attachment)
                    .and_then(|requests| requests.active.get_mut(&waiter_request))
                {
                    active.committed = true;
                }
            }
            return true;
        }
        let shared_waiters = self.idempotency.values_mut().find_map(|entry| match entry {
            IdempotencyEntry::InFlight {
                execution_id,
                committed,
                waiters,
                ..
            } if *execution_id == (attachment_id, request_id) => {
                *committed = true;
                Some(waiters.clone())
            }
            _ => None,
        });
        if let Some(waiters) = shared_waiters {
            for (waiter_attachment, waiter_request) in waiters {
                if let Some(active) = self
                    .attachments
                    .get_mut(&waiter_attachment)
                    .and_then(|requests| requests.active.get_mut(&waiter_request))
                {
                    active.committed = true;
                }
            }
            return true;
        }
        let Some(active) = self
            .attachments
            .get_mut(&attachment_id)
            .and_then(|requests| requests.active.get_mut(&request_id))
        else {
            self.audit(attachment_id, request_id, AuditKind::LateHandlerResult);
            return false;
        };
        active.committed = true;
        true
    }

    pub fn finish(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
        result: generated::OperationResult,
    ) -> Vec<Delivery> {
        let now_ms = self.clock.now_ms();
        let active = self
            .attachments
            .get(&attachment_id)
            .and_then(|requests| requests.active.get(&request_id))
            .cloned()
            .or_else(|| {
                self.idempotency
                    .iter()
                    .find_map(|(key, entry)| match entry {
                        IdempotencyEntry::InFlight {
                            execution_id,
                            committed,
                            ..
                        } if *execution_id == (attachment_id, request_id) => Some(ActiveRequest {
                            operation: key.operation,
                            deadline_at_ms: 0,
                            committed: *committed,
                            deadline_audited: false,
                            idempotency: Some(key.clone()),
                        }),
                        _ => None,
                    })
            });
        let Some(active) = active else {
            self.audit(attachment_id, request_id, AuditKind::LateHandlerResult);
            return Vec::new();
        };
        let Some(meta) = metadata(active.operation) else {
            self.audit(attachment_id, request_id, AuditKind::LateHandlerResult);
            return Vec::new();
        };
        let response = if validate_result(meta, &result) {
            Response {
                request_id,
                committed: active.committed,
                outcome: Some(response::Outcome::Result(result)),
            }
        } else {
            let mut response = raw_error_response(request_id, generated::ErrorCode::Internal);
            response.committed = active.committed;
            response
        };
        self.complete(attachment_id, response, now_ms)
    }

    pub fn fail(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
        code: generated::ErrorCode,
    ) -> Vec<Delivery> {
        self.fail_with_detail(
            attachment_id,
            request_id,
            Error {
                code: code as i32,
                detail: String::new(),
            },
        )
    }

    pub fn fail_with_detail(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
        mut error: Error,
    ) -> Vec<Delivery> {
        let now_ms = self.clock.now_ms();
        let Some(active) = self
            .attachments
            .get(&attachment_id)
            .and_then(|requests| requests.active.get(&request_id))
        else {
            self.audit(attachment_id, request_id, AuditKind::LateHandlerResult);
            return Vec::new();
        };
        let code = generated::ErrorCode::try_from(error.code)
            .ok()
            .filter(|code| {
                metadata(active.operation)
                    .is_some_and(|metadata| metadata.allowed_errors().contains(code))
            })
            .unwrap_or(generated::ErrorCode::Internal);
        error.code = code as i32;
        if code == generated::ErrorCode::Internal {
            error.detail.clear();
        }
        let mut response = Response {
            request_id,
            committed: false,
            outcome: Some(response::Outcome::Error(error)),
        };
        response.committed = active.committed;
        self.complete(attachment_id, response, now_ms)
    }

    /// Atomically chooses cancellation or commit while the caller holds the engine mutex.
    pub fn try_cancel_before_commit(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
    ) -> CancelOutcome {
        let now_ms = self.clock.now_ms();
        let Some(active) = self
            .attachments
            .get(&attachment_id)
            .and_then(|requests| requests.active.get(&request_id))
            .cloned()
        else {
            self.audit(attachment_id, request_id, AuditKind::LateCancel);
            return CancelOutcome {
                attachment_id,
                request_id,
                ..CancelOutcome::default()
            };
        };
        if active.committed {
            self.audit(attachment_id, request_id, AuditKind::LateCancel);
            return CancelOutcome {
                attachment_id,
                request_id,
                ..CancelOutcome::default()
            };
        }
        let response = raw_error_response(
            request_id,
            if now_ms >= active.deadline_at_ms {
                generated::ErrorCode::DeadlineExceeded
            } else {
                generated::ErrorCode::Cancelled
            },
        );
        let shared_execution =
            active
                .idempotency
                .as_ref()
                .and_then(|key| match self.idempotency.get(key) {
                    Some(IdempotencyEntry::InFlight {
                        execution_id,
                        waiters,
                        ..
                    }) => Some((*execution_id, waiters.len() > 1)),
                    _ => None,
                });
        let has_other_waiters = shared_execution.is_some_and(|(_, shared)| shared);
        let execution_id = (!has_other_waiters).then_some(
            shared_execution.map_or((attachment_id, request_id), |(execution_id, _)| {
                execution_id
            }),
        );
        let deliveries = if has_other_waiters {
            self.complete_waiter_only(attachment_id, response)
        } else {
            self.complete(attachment_id, response, now_ms)
        };
        CancelOutcome {
            attachment_id,
            request_id,
            deliveries,
            execution_id,
        }
    }

    pub fn cancel(&mut self, attachment_id: [u8; 16], request_id: u64) -> Vec<Delivery> {
        self.try_cancel_before_commit(attachment_id, request_id)
            .deliveries
    }

    pub fn poll_timer_cancellations(&mut self) -> Vec<CancelOutcome> {
        let now_ms = self.clock.now_ms();
        self.expire_idempotency(now_ms);
        let due: Vec<_> = self
            .attachments
            .iter()
            .flat_map(|(attachment_id, requests)| {
                requests
                    .active
                    .iter()
                    .filter_map(move |(request_id, active)| {
                        (!active.committed && now_ms >= active.deadline_at_ms)
                            .then_some((*attachment_id, *request_id))
                    })
            })
            .collect();
        let late: Vec<_> = self
            .attachments
            .iter_mut()
            .flat_map(|(attachment_id, requests)| {
                requests
                    .active
                    .iter_mut()
                    .filter_map(move |(request_id, active)| {
                        if active.committed
                            && !active.deadline_audited
                            && now_ms >= active.deadline_at_ms
                        {
                            active.deadline_audited = true;
                            Some((*attachment_id, *request_id))
                        } else {
                            None
                        }
                    })
            })
            .collect();
        for (attachment_id, request_id) in late {
            self.audit(attachment_id, request_id, AuditKind::LateDeadline);
        }
        due.into_iter()
            .map(|(attachment_id, request_id)| {
                self.try_cancel_before_commit(attachment_id, request_id)
            })
            .collect()
    }

    pub fn poll_timers(&mut self) -> Vec<Delivery> {
        self.poll_timer_cancellations()
            .into_iter()
            .flat_map(|outcome| outcome.deliveries)
            .collect()
    }

    pub fn disconnect(&mut self, attachment_id: [u8; 16]) -> Vec<Response> {
        let request_ids: Vec<_> = self
            .attachments
            .get(&attachment_id)
            .map(|requests| requests.active.keys().copied().collect())
            .unwrap_or_default();
        let mut responses = Vec::new();
        for request_id in request_ids {
            let committed = self
                .attachments
                .get(&attachment_id)
                .and_then(|requests| requests.active.get(&request_id))
                .is_some_and(|active| active.committed);
            let code = if committed {
                generated::ErrorCode::Unavailable
            } else {
                generated::ErrorCode::Cancelled
            };
            if let Some(response) =
                self.disconnect_one(attachment_id, raw_error_response(request_id, code))
            {
                responses.push(response);
            }
        }
        self.attachments.remove(&attachment_id);
        responses
    }

    pub fn rotate_server_instance(&mut self, server_instance_id: [u8; 16]) -> Vec<Delivery> {
        let attachment_ids: Vec<_> = self.attachments.keys().copied().collect();
        let mut deliveries = Vec::new();
        for attachment_id in attachment_ids {
            deliveries.extend(self.disconnect(attachment_id).into_iter().map(|response| {
                Delivery {
                    attachment_id,
                    response,
                }
            }));
        }
        self.server_instance_id = server_instance_id;
        self.attachments.clear();
        self.idempotency.clear();
        deliveries
    }

    pub fn active_count(&self, attachment_id: [u8; 16]) -> usize {
        self.attachments
            .get(&attachment_id)
            .map_or(0, |requests| requests.active.len())
    }

    pub fn active_ids(&self, attachment_id: [u8; 16]) -> Vec<u64> {
        self.attachments
            .get(&attachment_id)
            .map(|requests| requests.active.keys().copied().collect())
            .unwrap_or_default()
    }

    pub fn is_active(&self, attachment_id: [u8; 16], request_id: u64) -> bool {
        self.attachments
            .get(&attachment_id)
            .is_some_and(|requests| requests.active.contains_key(&request_id))
    }

    pub fn is_committed(&self, attachment_id: [u8; 16], request_id: u64) -> bool {
        self.attachments
            .get(&attachment_id)
            .and_then(|requests| requests.active.get(&request_id))
            .is_some_and(|request| request.committed)
    }

    pub fn has_execution(&self, execution_id: ([u8; 16], u64)) -> bool {
        self.is_active(execution_id.0, execution_id.1)
            || self.idempotency.values().any(|entry| {
                matches!(
                    entry,
                    IdempotencyEntry::InFlight {
                        execution_id: candidate,
                        ..
                    } if *candidate == execution_id
                )
            })
    }

    pub fn idempotency_len(&self) -> usize {
        self.idempotency.len()
    }

    pub fn audit_events(&self) -> &VecDeque<AuditEvent> {
        &self.audit
    }

    pub fn audit_late_handler(&mut self, attachment_id: [u8; 16], request_id: u64) {
        self.audit(attachment_id, request_id, AuditKind::LateHandlerResult);
    }

    pub fn tombstone_count(&self, attachment_id: [u8; 16]) -> usize {
        self.attachments
            .get(&attachment_id)
            .map_or(0, |requests| requests.tombstones.len())
    }

    fn insert_active(
        &mut self,
        attachment_id: [u8; 16],
        request_id: u64,
        operation: OperationCode,
        deadline_at_ms: u64,
        idempotency: Option<IdempotencyKey>,
    ) {
        self.attachments
            .entry(attachment_id)
            .or_default()
            .active
            .insert(
                request_id,
                ActiveRequest {
                    operation,
                    deadline_at_ms,
                    committed: false,
                    deadline_audited: false,
                    idempotency,
                },
            );
    }

    fn disconnect_one(&mut self, attachment_id: [u8; 16], response: Response) -> Option<Response> {
        let active = self
            .attachments
            .get_mut(&attachment_id)?
            .active
            .remove(&response.request_id)?;
        if let Some(key) = active.idempotency {
            let remove_entry = match self.idempotency.get_mut(&key) {
                Some(IdempotencyEntry::InFlight { waiters, .. }) => {
                    waiters.retain(|waiter| *waiter != (attachment_id, response.request_id));
                    waiters.is_empty()
                }
                _ => false,
            };
            if remove_entry {
                self.idempotency.remove(&key);
            }
        }
        self.tombstone(attachment_id, response.clone());
        Some(response)
    }

    fn complete_waiter_only(
        &mut self,
        attachment_id: [u8; 16],
        response: Response,
    ) -> Vec<Delivery> {
        let Some(active) = self
            .attachments
            .get_mut(&attachment_id)
            .and_then(|requests| requests.active.remove(&response.request_id))
        else {
            return Vec::new();
        };
        if let Some(key) = active.idempotency {
            if let Some(IdempotencyEntry::InFlight { waiters, .. }) = self.idempotency.get_mut(&key)
            {
                waiters.retain(|waiter| *waiter != (attachment_id, response.request_id));
            }
        }
        self.tombstone(attachment_id, response.clone());
        vec![Delivery {
            attachment_id,
            response,
        }]
    }

    fn complete(
        &mut self,
        attachment_id: [u8; 16],
        response: Response,
        now_ms: u64,
    ) -> Vec<Delivery> {
        let active = self
            .attachments
            .get_mut(&attachment_id)
            .and_then(|requests| requests.active.remove(&response.request_id))
            .or_else(|| {
                self.idempotency
                    .iter()
                    .find_map(|(key, entry)| match entry {
                        IdempotencyEntry::InFlight {
                            execution_id,
                            committed,
                            ..
                        } if *execution_id == (attachment_id, response.request_id) => {
                            Some(ActiveRequest {
                                operation: key.operation,
                                deadline_at_ms: 0,
                                committed: *committed,
                                deadline_audited: false,
                                idempotency: Some(key.clone()),
                            })
                        }
                        _ => None,
                    })
            });
        let Some(active) = active else {
            self.audit(
                attachment_id,
                response.request_id,
                AuditKind::LateHandlerResult,
            );
            return Vec::new();
        };
        let mut waiters = vec![(attachment_id, response.request_id)];
        if let Some(key) = active.idempotency {
            if let Some(IdempotencyEntry::InFlight {
                waiters: all_waiters,
                ..
            }) = self.idempotency.get(&key)
            {
                waiters = all_waiters.clone();
            }
            let digest = match self.idempotency.get(&key) {
                Some(IdempotencyEntry::InFlight { digest, .. }) => *digest,
                _ => [0; 32],
            };
            if let Some(outcome) = response.outcome.clone() {
                self.idempotency.insert(
                    key,
                    IdempotencyEntry::Completed {
                        digest,
                        outcome: Box::new(outcome),
                        committed: response.committed,
                        expires_at_ms: now_ms.saturating_add(IDEMPOTENCY_TTL_MS),
                        origin: (attachment_id, response.request_id),
                    },
                );
            }
        }
        let mut deliveries = Vec::new();
        for (waiter_attachment, waiter_request) in waiters {
            let exists = self
                .attachments
                .get_mut(&waiter_attachment)
                .and_then(|requests| requests.active.remove(&waiter_request))
                .is_some()
                || (waiter_attachment == attachment_id && waiter_request == response.request_id);
            if !exists {
                continue;
            }
            let mut waiter_response = response.clone();
            waiter_response.request_id = waiter_request;
            self.tombstone(waiter_attachment, waiter_response.clone());
            deliveries.push(Delivery {
                attachment_id: waiter_attachment,
                response: waiter_response,
            });
        }
        deliveries
    }

    fn tombstone(&mut self, attachment_id: [u8; 16], response: Response) {
        let requests = self.attachments.entry(attachment_id).or_default();
        if requests.tombstones.len() == MAX_REQUEST_TOMBSTONES {
            if let Some((request_id, _)) = requests.tombstones.pop_front() {
                self.audit(attachment_id, request_id, AuditKind::TombstoneEvicted);
            }
        }
        self.attachments
            .entry(attachment_id)
            .or_default()
            .tombstones
            .push_back((response.request_id, response));
    }

    pub(crate) fn is_known(&self, attachment_id: [u8; 16], request_id: u64) -> bool {
        self.attachments
            .get(&attachment_id)
            .is_some_and(|requests| {
                requests.active.contains_key(&request_id)
                    || requests
                        .tombstones
                        .iter()
                        .any(|(candidate, _)| *candidate == request_id)
            })
    }

    fn expire_idempotency(&mut self, now_ms: u64) {
        let expired: Vec<_> = self
            .idempotency
            .iter()
            .filter_map(|(key, entry)| match entry {
                IdempotencyEntry::Completed {
                    expires_at_ms,
                    origin,
                    ..
                } if now_ms >= *expires_at_ms => Some((key.clone(), *origin)),
                _ => None,
            })
            .collect();
        for (key, (attachment_id, request_id)) in expired {
            self.idempotency.remove(&key);
            self.audit(attachment_id, request_id, AuditKind::IdempotencyEvicted);
        }
    }

    fn audit(&mut self, attachment_id: [u8; 16], request_id: u64, kind: AuditKind) {
        if self.audit.len() == MAX_AUDIT_EVENTS {
            self.audit.pop_front();
        }
        self.audit.push_back(AuditEvent {
            attachment_id,
            request_id,
            kind,
        });
    }
}

fn payload_digest(
    operation: OperationCode,
    arguments: Option<&generated::OperationArguments>,
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update((operation as i32).to_be_bytes());
    if let Some(arguments) = arguments {
        digest.update(arguments.encode_to_vec());
    }
    digest.finalize().into()
}

pub fn error_response(request_id: u64, code: generated::ErrorCode) -> Box<Response> {
    Box::new(raw_error_response(request_id, code))
}

fn raw_error_response(request_id: u64, code: generated::ErrorCode) -> Response {
    Response {
        request_id,
        committed: false,
        outcome: Some(response::Outcome::Error(Error {
            code: code as i32,
            detail: String::new(),
        })),
    }
}
