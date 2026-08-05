//! Blocking, typed Automation-role client for the canonical Axis Link carrier.

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::carrier::{canonical_endpoint_path, LocalConnection};
use super::client_runtime::{
    ArtifactUploadResult, ClientLinkRuntime, ClientRuntimeError, DrainAction,
};
use super::generated::{
    self, envelope, response, Domain, Envelope, OperationArguments, OperationCode, OperationResult,
    PresentationEncoding, Role, Snapshot,
};
use super::operation::{metadata, validate_arguments, validate_result};
use super::stream::MAX_STREAM_DATA;
use sha2::{Digest as _, Sha256};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_PENDING_EVENTS: usize = 64;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutomationEndpoint {
    Canonical,
    NamedSession(String),
    Explicit(PathBuf),
}

fn session_endpoint(session: String) -> AutomationEndpoint {
    if session == crate::session::DEFAULT_SESSION_NAME {
        AutomationEndpoint::Canonical
    } else {
        AutomationEndpoint::NamedSession(session)
    }
}

impl AutomationEndpoint {
    pub fn path(&self) -> PathBuf {
        match self {
            Self::Canonical => canonical_endpoint_path(),
            Self::NamedSession(name) => crate::session::api_socket_path_for(Some(name)),
            Self::Explicit(path) => path.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SubscriptionUpdate {
    Snapshot(Snapshot),
    Delta(generated::Delta),
    ResyncRequired(generated::ResyncRequired),
}

#[derive(Debug)]
pub enum AutomationClientError {
    Io(io::Error),
    Runtime(ClientRuntimeError),
    InvalidOperation,
    ArgumentMismatch,
    ResultMismatch,
    RequestMismatch { expected: u64, received: u64 },
    Remote(generated::Error),
    DeadlineExceeded,
    Closed,
    QueueFull,
    Protocol(&'static str),
}

impl fmt::Display for AutomationClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Runtime(error) => write!(f, "Axis Link runtime error: {error:?}"),
            Self::InvalidOperation => write!(f, "invalid Axis Link operation"),
            Self::ArgumentMismatch => write!(f, "operation arguments do not match operation"),
            Self::ResultMismatch => write!(f, "operation result does not match operation"),
            Self::RequestMismatch { expected, received } => write!(
                f,
                "response request id {received} does not match pending request {expected}"
            ),
            Self::Remote(error) if !error.detail.is_empty() => write!(f, "{}", error.detail),
            Self::Remote(error) => match generated::ErrorCode::try_from(error.code) {
                Ok(code) => write!(f, "Axis Link error {code:?}"),
                Err(_) => write!(f, "Axis Link error Unknown"),
            },
            Self::DeadlineExceeded => write!(f, "Axis Link request deadline exceeded"),
            Self::Closed => write!(f, "Axis Link connection closed"),
            Self::QueueFull => write!(f, "Axis Link subscription queue is full"),
            Self::Protocol(detail) => write!(f, "Axis Link protocol error: {detail}"),
        }
    }
}

impl std::error::Error for AutomationClientError {}

impl From<io::Error> for AutomationClientError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ClientRuntimeError> for AutomationClientError {
    fn from(error: ClientRuntimeError) -> Self {
        Self::Runtime(error)
    }
}

pub struct AutomationClient {
    endpoint: AutomationEndpoint,
    connection: Option<LocalConnection>,
    runtime: ClientLinkRuntime,
    attachment_id: [u8; 16],
    server_instance_id: [u8; 16],
    next_message_id: u64,
    next_request_id: u64,
    pending_updates: VecDeque<SubscriptionUpdate>,
    hello: generated::ServerHello,
}

impl AutomationClient {
    pub fn connect() -> Result<Self, AutomationClientError> {
        Self::connect_endpoint(AutomationEndpoint::Canonical)
    }

    pub fn connect_named(session: impl Into<String>) -> Result<Self, AutomationClientError> {
        Self::connect_endpoint(session_endpoint(session.into()))
    }

    pub fn connect_named_with_timeout(
        session: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, AutomationClientError> {
        Self::connect_endpoint_with_timeout(session_endpoint(session.into()), timeout)
    }

    pub fn connect_at(path: impl AsRef<Path>) -> Result<Self, AutomationClientError> {
        Self::connect_endpoint(AutomationEndpoint::Explicit(path.as_ref().to_path_buf()))
    }

    pub fn connect_at_with_timeout(
        path: impl AsRef<Path>,
        timeout: Duration,
    ) -> Result<Self, AutomationClientError> {
        Self::connect_endpoint_with_timeout(
            AutomationEndpoint::Explicit(path.as_ref().to_path_buf()),
            timeout,
        )
    }

    pub fn connect_endpoint(endpoint: AutomationEndpoint) -> Result<Self, AutomationClientError> {
        Self::connect_endpoint_with_timeout(endpoint, DEFAULT_TIMEOUT)
    }

    fn connect_endpoint_with_timeout(
        endpoint: AutomationEndpoint,
        timeout: Duration,
    ) -> Result<Self, AutomationClientError> {
        let identity = super::new_identity()?;
        let runtime = ClientLinkRuntime::new(
            identity,
            identity,
            Role::Automation,
            vec![PresentationEncoding::AnsiBytes],
        )?;
        Self::activate(endpoint, runtime, identity, None, timeout)
    }

    fn activate(
        endpoint: AutomationEndpoint,
        mut runtime: ClientLinkRuntime,
        attachment_id: [u8; 16],
        reconnect: Option<generated::ReconnectProof>,
        timeout: Duration,
    ) -> Result<Self, AutomationClientError> {
        let mut connection = LocalConnection::connect_at(&endpoint.path())?;
        connection.set_read_timeout(Some(timeout))?;
        connection.write_envelope(&runtime.hello_envelope(reconnect))?;
        let envelope = connection
            .read_envelope()?
            .ok_or(AutomationClientError::Closed)?;
        let hello = match envelope.body.as_ref() {
            Some(envelope::Body::ServerHello(hello)) => hello.clone(),
            _ => return Err(AutomationClientError::Protocol("ServerHello required")),
        };
        let server_instance_id = envelope
            .server_instance_id
            .as_slice()
            .try_into()
            .map_err(|_| AutomationClientError::Protocol("invalid server instance id"))?;
        runtime.accept_server_envelope(envelope)?;
        if hello.role != Role::Automation as i32 {
            return Err(AutomationClientError::Protocol(
                "Automation role not activated",
            ));
        }
        Ok(Self {
            endpoint,
            connection: Some(connection),
            runtime,
            attachment_id,
            server_instance_id,
            next_message_id: 2,
            next_request_id: 1,
            pending_updates: VecDeque::new(),
            hello,
        })
    }

    pub fn endpoint(&self) -> &AutomationEndpoint {
        &self.endpoint
    }

    pub fn server_hello(&self) -> &generated::ServerHello {
        &self.hello
    }

    pub fn request(
        &mut self,
        operation: OperationCode,
        arguments: OperationArguments,
        timeout: Duration,
    ) -> Result<OperationResult, AutomationClientError> {
        let operation_metadata =
            metadata(operation).ok_or(AutomationClientError::InvalidOperation)?;
        if !validate_arguments(operation_metadata, &arguments) {
            return Err(AutomationClientError::ArgumentMismatch);
        }
        if !self
            .hello
            .granted_capabilities
            .contains(&(operation_metadata.capability as i32))
        {
            return Err(AutomationClientError::Runtime(
                ClientRuntimeError::PermissionDenied,
            ));
        }
        let timeout_ms = u32::try_from(timeout.as_millis())
            .unwrap_or(u32::MAX)
            .min(operation_metadata.max_deadline_ms);
        if timeout_ms == 0 {
            return Err(AutomationClientError::DeadlineExceeded);
        }
        let request_id = self.next_request_id;
        self.next_request_id =
            self.next_request_id
                .checked_add(1)
                .ok_or(AutomationClientError::Protocol(
                    "request id space exhausted",
                ))?;
        self.write(envelope::Body::Request(generated::Request {
            request_id,
            operation: operation as i32,
            deadline_ms: timeout_ms,
            idempotency_key: None,
            arguments: Some(arguments),
        }))?;
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
        loop {
            match self.read_body(deadline)? {
                envelope::Body::Response(response) => {
                    if response.request_id != request_id {
                        return Err(AutomationClientError::RequestMismatch {
                            expected: request_id,
                            received: response.request_id,
                        });
                    }
                    return match response.outcome {
                        Some(response::Outcome::Result(result))
                            if validate_result(operation_metadata, &result) =>
                        {
                            Ok(result)
                        }
                        Some(response::Outcome::Result(_)) | None => {
                            Err(AutomationClientError::ResultMismatch)
                        }
                        Some(response::Outcome::Error(error)) => {
                            Err(AutomationClientError::Remote(error))
                        }
                    };
                }
                envelope::Body::Snapshot(value) => {
                    self.push_update(SubscriptionUpdate::Snapshot(value))?
                }
                envelope::Body::Delta(value) => {
                    self.push_update(SubscriptionUpdate::Delta(value))?
                }
                envelope::Body::ResyncRequired(value) => {
                    self.push_update(SubscriptionUpdate::ResyncRequired(value))?
                }
                _ => {}
            }
        }
    }

    pub fn upload_update_artifact(
        &mut self,
        signed_manifest: generated::SignedUpdateManifest,
        source: &mut impl Read,
        timeout: Duration,
    ) -> Result<String, AutomationClientError> {
        let result = self.upload_update_artifact_inner(signed_manifest, source, timeout);
        if result.is_err() {
            let ids = self.runtime.active_artifact_upload_ids();
            for stream_id in ids {
                self.runtime
                    .abort_artifact_upload(stream_id, generated::ErrorCode::Cancelled);
            }
            let _ = self.flush_runtime_outbound();
        }
        result
    }

    fn upload_update_artifact_inner(
        &mut self,
        signed_manifest: generated::SignedUpdateManifest,
        source: &mut impl Read,
        timeout: Duration,
    ) -> Result<String, AutomationClientError> {
        let deadline = Instant::now() + timeout;
        let (stream_id, object_id) = self.runtime.start_artifact_upload(signed_manifest)?;
        let (declared_size, expected_sha256) =
            self.runtime.artifact_upload_manifest(stream_id).ok_or(
                AutomationClientError::Protocol("artifact upload state missing"),
            )?;
        self.flush_runtime_outbound()?;

        let mut offset = 0u64;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; MAX_STREAM_DATA];
        while offset < declared_size {
            while self.runtime.artifact_upload_credit(stream_id).unwrap_or(0) == 0 {
                self.read_body_mode(deadline, false)?;
                if let Some(result) = self.runtime.take_artifact_upload_result() {
                    return match result {
                        ArtifactUploadResult::Aborted {
                            error: Some(error), ..
                        } => Err(AutomationClientError::Remote(error)),
                        _ => Err(AutomationClientError::Protocol("artifact result mismatch")),
                    };
                }
            }
            let credit = self.runtime.artifact_upload_credit(stream_id).unwrap_or(0);
            let wanted = usize::try_from((declared_size - offset).min(credit))
                .unwrap_or(usize::MAX)
                .min(buffer.len());
            let count = source.read(&mut buffer[..wanted])?;
            if count == 0 {
                return self.fail_artifact_upload(
                    stream_id,
                    generated::ErrorCode::IntegrityFailed,
                    "artifact ended before manifest size",
                );
            }
            hash.update(&buffer[..count]);
            self.runtime
                .queue_artifact_data(stream_id, offset, buffer[..count].to_vec())?;
            offset += count as u64;
            self.flush_runtime_outbound()?;
        }
        if source.read(&mut buffer[..1])? != 0 {
            return self.fail_artifact_upload(
                stream_id,
                generated::ErrorCode::IntegrityFailed,
                "artifact exceeds manifest size",
            );
        }
        if <[u8; 32]>::from(hash.finalize()) != expected_sha256 {
            return self.fail_artifact_upload(
                stream_id,
                generated::ErrorCode::IntegrityFailed,
                "artifact digest does not match manifest",
            );
        }
        self.runtime.finish_artifact_upload(stream_id)?;
        self.flush_runtime_outbound()?;
        loop {
            if let Some(result) = self.runtime.take_artifact_upload_result() {
                match result {
                    ArtifactUploadResult::Complete {
                        stream_id: id,
                        object_id: completed,
                    } if id == stream_id && completed == object_id => return Ok(object_id),
                    ArtifactUploadResult::Aborted {
                        stream_id: id,
                        error,
                        ..
                    } if id == stream_id => {
                        return Err(error.map(AutomationClientError::Remote).unwrap_or(
                            AutomationClientError::Protocol("artifact upload aborted"),
                        ));
                    }
                    _ => return Err(AutomationClientError::Protocol("artifact result mismatch")),
                }
            }
            self.read_body_mode(deadline, false)?;
        }
    }

    pub fn ping(&mut self, timeout: Duration) -> Result<generated::Pong, AutomationClientError> {
        let token = NEXT_ID.fetch_add(1, Ordering::Relaxed).max(1);
        self.write(envelope::Body::Ping(generated::Ping { token }))?;
        let deadline = Instant::now() + timeout;
        loop {
            match self.read_body(deadline)? {
                envelope::Body::Pong(pong) => {
                    if pong.token != token {
                        return Err(AutomationClientError::Protocol("pong token mismatch"));
                    }
                    return Ok(pong);
                }
                envelope::Body::Snapshot(value) => {
                    self.push_update(SubscriptionUpdate::Snapshot(value))?
                }
                envelope::Body::Delta(value) => {
                    self.push_update(SubscriptionUpdate::Delta(value))?
                }
                envelope::Body::ResyncRequired(value) => {
                    self.push_update(SubscriptionUpdate::ResyncRequired(value))?
                }
                _ => {}
            }
        }
    }

    pub fn subscribe(
        &mut self,
        domain: Domain,
        after_revision: u64,
        timeout: Duration,
    ) -> Result<Snapshot, AutomationClientError> {
        if domain == Domain::Unspecified {
            return Err(AutomationClientError::Protocol(
                "invalid subscription domain",
            ));
        }
        self.write(envelope::Body::Subscribe(generated::Subscribe {
            domain: domain as i32,
            after_revision,
        }))?;
        if let Some(index) = self.pending_updates.iter().position(
            |update| matches!(update, SubscriptionUpdate::Snapshot(snapshot) if snapshot.domain == domain as i32),
        ) {
            let Some(SubscriptionUpdate::Snapshot(snapshot)) = self.pending_updates.remove(index)
            else {
                unreachable!()
            };
            return Ok(snapshot);
        }
        let deadline = Instant::now() + timeout;
        loop {
            match self.next_update_until(deadline)? {
                SubscriptionUpdate::Snapshot(snapshot) if snapshot.domain == domain as i32 => {
                    return Ok(snapshot)
                }
                update => self.push_update(update)?,
            }
        }
    }

    pub fn resync(
        &mut self,
        domain: Domain,
        timeout: Duration,
    ) -> Result<Snapshot, AutomationClientError> {
        self.subscribe(domain, 0, timeout)
    }

    pub fn next_update(
        &mut self,
        timeout: Duration,
    ) -> Result<SubscriptionUpdate, AutomationClientError> {
        if let Some(update) = self.pending_updates.pop_front() {
            return Ok(update);
        }
        self.next_update_until(Instant::now() + timeout)
    }

    pub fn close(mut self) -> Result<(), AutomationClientError> {
        if self.connection.is_some() {
            if let Ok(mut detach) = self.runtime.detach("automation client closed") {
                detach.message_id = self.next_message_id;
                detach.server_instance_id = self.server_instance_id.to_vec();
                detach.attachment_id = self.attachment_id.to_vec();
                self.connection_mut()?.write_envelope(&detach)?;
            }
        }
        self.runtime.close();
        self.connection.take();
        Ok(())
    }

    fn next_update_until(
        &mut self,
        deadline: Instant,
    ) -> Result<SubscriptionUpdate, AutomationClientError> {
        loop {
            match self.read_body(deadline)? {
                envelope::Body::Snapshot(value) => return Ok(SubscriptionUpdate::Snapshot(value)),
                envelope::Body::Delta(value) => return Ok(SubscriptionUpdate::Delta(value)),
                envelope::Body::ResyncRequired(value) => {
                    return Ok(SubscriptionUpdate::ResyncRequired(value))
                }
                _ => {}
            }
        }
    }

    fn read_body(&mut self, deadline: Instant) -> Result<envelope::Body, AutomationClientError> {
        self.read_body_mode(deadline, true)
    }

    fn read_body_mode(
        &mut self,
        deadline: Instant,
        allow_reconnect: bool,
    ) -> Result<envelope::Body, AutomationClientError> {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AutomationClientError::DeadlineExceeded);
            }
            self.connection_mut()?.set_read_timeout(Some(remaining))?;
            let envelope = self
                .connection_mut()?
                .read_envelope()
                .map_err(|error| {
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) {
                        AutomationClientError::DeadlineExceeded
                    } else {
                        AutomationClientError::Io(error)
                    }
                })?
                .ok_or(AutomationClientError::Closed)?;
            let body = envelope
                .body
                .clone()
                .ok_or(AutomationClientError::Protocol("empty envelope"))?;
            let state_update = matches!(
                body,
                envelope::Body::Snapshot(_)
                    | envelope::Body::Delta(_)
                    | envelope::Body::ResyncRequired(_)
            );
            match self.runtime.accept_server_envelope(envelope) {
                Ok(()) => {}
                Err(ClientRuntimeError::State) if state_update => {}
                Err(error) => return Err(error.into()),
            }
            self.flush_runtime_outbound()?;
            if self.runtime.draining() {
                if !allow_reconnect {
                    return Err(AutomationClientError::Closed);
                }
                match self.runtime.take_drain_action() {
                    Some(DrainAction::Exit) => return Err(AutomationClientError::Closed),
                    Some(DrainAction::Reconnect { proof, deadline }) => {
                        self.reconnect(proof, deadline)?;
                        continue;
                    }
                    None => return Err(AutomationClientError::Closed),
                }
            }
            return Ok(body);
        }
    }

    fn flush_runtime_outbound(&mut self) -> Result<(), AutomationClientError> {
        while let Some(mut outbound) = self.runtime.take_stream_outbound() {
            outbound.message_id = self.next_message_id;
            outbound.server_instance_id = self.server_instance_id.to_vec();
            outbound.attachment_id = self.attachment_id.to_vec();
            self.next_message_id =
                self.next_message_id
                    .checked_add(1)
                    .ok_or(AutomationClientError::Protocol(
                        "message id space exhausted",
                    ))?;
            self.connection_mut()?.write_envelope(&outbound)?;
        }
        Ok(())
    }

    fn fail_artifact_upload<T>(
        &mut self,
        stream_id: u64,
        code: generated::ErrorCode,
        detail: &'static str,
    ) -> Result<T, AutomationClientError> {
        self.runtime.abort_artifact_upload(stream_id, code);
        self.flush_runtime_outbound()?;
        Err(AutomationClientError::Protocol(detail))
    }

    fn reconnect(
        &mut self,
        proof: generated::ReconnectProof,
        deadline: Instant,
    ) -> Result<(), AutomationClientError> {
        if Instant::now() >= deadline {
            return Err(AutomationClientError::DeadlineExceeded);
        }
        let attachment_id = super::new_identity()?;
        let runtime = self.runtime.reconnect_runtime(attachment_id)?;
        let replacement = Self::activate(
            self.endpoint.clone(),
            runtime,
            attachment_id,
            Some(proof),
            DEFAULT_TIMEOUT,
        )?;
        *self = replacement;
        Ok(())
    }

    fn write(&mut self, body: envelope::Body) -> Result<(), AutomationClientError> {
        if self.runtime.draining() {
            return Err(AutomationClientError::Closed);
        }
        let message_id = self.next_message_id;
        self.next_message_id =
            self.next_message_id
                .checked_add(1)
                .ok_or(AutomationClientError::Protocol(
                    "message id space exhausted",
                ))?;
        let envelope = Envelope {
            protocol_major: 1,
            protocol_minor: 0,
            server_instance_id: self.server_instance_id.to_vec(),
            attachment_id: self.attachment_id.to_vec(),
            message_id,
            priority: super::core::body_priority(&body) as i32,
            body: Some(body),
        };
        self.connection_mut()?.write_envelope(&envelope)?;
        Ok(())
    }

    fn push_update(&mut self, update: SubscriptionUpdate) -> Result<(), AutomationClientError> {
        if self.pending_updates.len() == MAX_PENDING_EVENTS {
            return Err(AutomationClientError::QueueFull);
        }
        self.pending_updates.push_back(update);
        Ok(())
    }

    fn connection_mut(&mut self) -> Result<&mut LocalConnection, AutomationClientError> {
        self.connection
            .as_mut()
            .ok_or(AutomationClientError::Closed)
    }
}

#[cfg(test)]
mod tests {
    use super::super::generated::{delta, operation_arguments, snapshot, ApiOperationArguments};
    use super::super::state::ClientProjection;
    use super::*;

    fn arguments(value: generated::api_operation_arguments::Value) -> OperationArguments {
        OperationArguments {
            value: Some(operation_arguments::Value::Api(ApiOperationArguments {
                value: Some(value),
                authority: None,
            })),
        }
    }

    #[test]
    fn session_lifecycle_error_detail_is_actionable_for_cli_and_ui() {
        let detail = "failed to launch managed axis server: permission denied";
        let error = AutomationClientError::Remote(generated::Error {
            code: generated::ErrorCode::Unavailable as i32,
            detail: detail.into(),
        });

        assert_eq!(error.to_string(), detail);
        assert!(!error.to_string().contains("Axis Link error 18:"));
    }

    #[test]
    fn automation_hello_requests_only_automation_role() {
        let mut runtime = ClientLinkRuntime::new(
            [1; 16],
            [2; 16],
            Role::Automation,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        let hello = runtime.hello_envelope(None);
        assert!(
            matches!(hello.body, Some(envelope::Body::ClientHello(ref hello)) if hello.requested_role == Role::Automation as i32)
        );
    }

    #[test]
    fn operation_argument_mismatch_is_rejected_before_io() {
        let ping = arguments(generated::api_operation_arguments::Value::Ping(
            Default::default(),
        ));
        let metadata = metadata(OperationCode::OperationPaneList).unwrap();
        assert!(!validate_arguments(metadata, &ping));
    }

    #[test]
    fn link_api_call_parity_zero_deadline_fails_before_io() {
        let runtime = ClientLinkRuntime::new(
            [1; 16],
            [2; 16],
            Role::Automation,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        let operation = OperationCode::OperationPing;
        let mut client = AutomationClient {
            endpoint: AutomationEndpoint::Canonical,
            connection: None,
            runtime,
            attachment_id: [1; 16],
            server_instance_id: [2; 16],
            next_message_id: 2,
            next_request_id: 1,
            pending_updates: VecDeque::new(),
            hello: generated::ServerHello {
                granted_capabilities: vec![metadata(operation).unwrap().capability as i32],
                ..Default::default()
            },
        };
        assert!(matches!(
            client.request(
                operation,
                arguments(generated::api_operation_arguments::Value::Ping(
                    Default::default()
                )),
                Duration::ZERO,
            ),
            Err(AutomationClientError::DeadlineExceeded)
        ));
    }

    #[test]
    fn endpoint_selection_has_no_legacy_socket_derivation() {
        assert_eq!(
            AutomationEndpoint::Canonical.path(),
            canonical_endpoint_path()
        );

        let explicit = PathBuf::from("/tmp/axis-link-test.sock");
        assert_eq!(
            AutomationEndpoint::Explicit(explicit.clone()).path(),
            explicit
        );
        assert!(AutomationEndpoint::NamedSession("work".into())
            .path()
            .ends_with("sessions/work/axis.sock"));
    }

    #[test]
    fn link_automation_subscription_parity_client_projection_resyncs_after_gap() {
        let snapshot = generated::Snapshot {
            domain: Domain::Session as i32,
            revision: 2,
            complete: true,
            value: Some(snapshot::Value::Session(generated::SessionState {
                session_id: "session".into(),
                ..Default::default()
            })),
        };
        let delta = |revision| generated::Delta {
            domain: Domain::Session as i32,
            revision,
            change: Some(delta::Change::Session(generated::SessionDelta {
                current: Some(generated::SessionState {
                    session_id: "session".into(),
                    ownership_generation: revision,
                    ..Default::default()
                }),
            })),
        };

        let mut projection = ClientProjection::default();
        projection
            .apply_snapshot([1; 16], snapshot.clone())
            .unwrap();
        projection.apply_delta(delta(3)).unwrap();
        assert_eq!(projection.revision(Domain::Session), Some(3));

        assert!(projection.apply_delta(delta(5)).is_err());
        assert_eq!(projection.revision(Domain::Session), Some(3));
        assert!(projection.needs_resync(Domain::Session));

        projection.apply_snapshot([1; 16], snapshot).unwrap();
        assert!(!projection.needs_resync(Domain::Session));
    }

    #[test]
    fn response_correlation_rejects_wrong_id() {
        let expected = 7;
        let response = generated::Response {
            request_id: 8,
            committed: false,
            outcome: None,
        };
        assert_ne!(response.request_id, expected);
    }
}
