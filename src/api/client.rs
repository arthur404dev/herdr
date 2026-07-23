use std::fmt;
#[cfg(windows)]
use std::io::Read;
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::time::Duration;
#[cfg(not(windows))]
use std::time::Instant;
#[cfg(windows)]
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    sync::mpsc,
};

#[cfg(not(windows))]
use interprocess::local_socket::traits::Stream as _;
use serde::de::DeserializeOwned;

use crate::api::schema::{
    ErrorResponse, EventsSubscribeParams, Method, PingParams, Request, ResponseResult,
    SubscriptionEventEnvelope, SuccessResponse,
};
use crate::ipc::LocalStream;

const DEFAULT_API_IO_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const HANDOFF_API_IO_TIMEOUT: Duration = Duration::from_secs(240);
#[cfg(windows)]
const WINDOWS_API_OPERATION_LIMIT: usize = 2;
#[cfg(windows)]
static WINDOWS_API_OPERATIONS: AtomicUsize = AtomicUsize::new(0);

/// API connection target resolved by clients at the process edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionTarget {
    LocalSession(Option<String>),
    SocketPath(PathBuf),
}

impl ConnectionTarget {
    fn socket_path(&self) -> PathBuf {
        match self {
            Self::LocalSession(None) => crate::api::socket_path(),
            Self::LocalSession(Some(name)) => crate::session::api_socket_path_for(Some(name)),
            Self::SocketPath(path) => path.clone(),
        }
    }
}

/// Reusable client for Axis's newline-delimited JSON API.
#[derive(Debug, Clone)]
pub struct ApiClient {
    target: ConnectionTarget,
}

impl ApiClient {
    pub fn local() -> Self {
        Self::for_target(ConnectionTarget::LocalSession(None))
    }

    pub fn for_target(target: ConnectionTarget) -> Self {
        Self { target }
    }

    pub fn socket_path(&self) -> PathBuf {
        self.target.socket_path()
    }

    pub fn request(&self, request: Request) -> Result<SuccessResponse, ApiClientError> {
        let value = self.request_value(&request)?;
        parse_response_value(value)
    }

    pub fn request_value(&self, request: &Request) -> Result<serde_json::Value, ApiClientError> {
        self.request_value_with_timeout(request, DEFAULT_API_IO_TIMEOUT)
    }

    pub fn request_value_with_timeout(
        &self,
        request: &Request,
        timeout: Duration,
    ) -> Result<serde_json::Value, ApiClientError> {
        self.request_value_with_timeout_and_limit(request, timeout, None)
    }

    pub(crate) fn request_value_with_timeout_and_limit(
        &self,
        request: &Request,
        timeout: Duration,
        max_response_bytes: Option<usize>,
    ) -> Result<serde_json::Value, ApiClientError> {
        #[cfg(windows)]
        {
            let client = self.clone();
            let request = request.clone();
            run_windows_operation(timeout, move || {
                let mut stream = client.connect()?;
                write_request(&mut stream, &request)?;
                let mut reader = BufReader::new(stream);
                match max_response_bytes {
                    Some(limit) => read_json_line_limited(&mut reader, limit),
                    None => read_json_line(&mut reader),
                }
            })
        }
        #[cfg(not(windows))]
        {
            let mut stream = self.connect()?;
            set_timeout_best_effort(&stream, TimeoutKind::Send, timeout)?;
            set_timeout_best_effort(&stream, TimeoutKind::Recv, timeout)?;
            write_request(&mut stream, request)?;

            let mut reader = BufReader::new(stream);
            match max_response_bytes {
                Some(limit) => read_json_line_limited_until(&mut reader, limit, timeout),
                None => read_json_line(&mut reader),
            }
        }
    }

    #[allow(dead_code)] // Kept as the typed subscription API; CLI wait paths use subscribe_value to preserve raw ack errors.
    pub fn subscribe(
        &self,
        id: impl Into<String>,
        params: EventsSubscribeParams,
        read_timeout: Option<Duration>,
    ) -> Result<(SuccessResponse, EventStream), ApiClientError> {
        let request = Request {
            id: id.into(),
            method: Method::EventsSubscribe(params),
        };
        let (ack, stream) = self.subscribe_value(&request, read_timeout)?;
        Ok((parse_response_value(ack)?, stream))
    }

    pub fn subscribe_value(
        &self,
        request: &Request,
        read_timeout: Option<Duration>,
    ) -> Result<(serde_json::Value, EventStream), ApiClientError> {
        #[cfg(windows)]
        {
            if read_timeout.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "timed API event streams are unsupported on Windows",
                )
                .into());
            }
            let client = self.clone();
            let request = request.clone();
            run_windows_operation(DEFAULT_API_IO_TIMEOUT, move || {
                let mut stream = client.connect()?;
                write_request(&mut stream, &request)?;
                let mut reader = BufReader::new(stream);
                let ack = read_json_line(&mut reader)?;
                Ok((ack, EventStream { reader }))
            })
        }
        #[cfg(not(windows))]
        {
            let mut stream = self.connect()?;
            set_timeout_best_effort(&stream, TimeoutKind::Send, DEFAULT_API_IO_TIMEOUT)?;
            set_timeout_best_effort(&stream, TimeoutKind::Recv, DEFAULT_API_IO_TIMEOUT)?;
            write_request(&mut stream, request)?;

            let mut reader = BufReader::new(stream);
            let ack = read_json_line(&mut reader)?;
            set_optional_timeout_best_effort(reader.get_ref(), TimeoutKind::Recv, read_timeout)?;
            Ok((ack, EventStream { reader }))
        }
    }

    pub fn status(&self) -> Result<crate::api::RuntimeStatus, ApiClientError> {
        let response = self.request(Request {
            id: "api-client:status".into(),
            method: Method::Ping(PingParams::default()),
        })?;
        match response.result {
            ResponseResult::Pong {
                version,
                protocol,
                capabilities,
            } => Ok(crate::api::RuntimeStatus {
                version: Some(version),
                protocol: Some(protocol),
                capabilities,
            }),
            result => Err(ApiClientError::UnexpectedResult(format!("{result:?}"))),
        }
    }

    fn connect(&self) -> io::Result<LocalStream> {
        crate::ipc::connect_local_stream(&self.socket_path())
    }
}

#[cfg(not(windows))]
enum TimeoutKind {
    Send,
    Recv,
}

#[cfg(not(windows))]
fn set_timeout_best_effort(
    stream: &LocalStream,
    kind: TimeoutKind,
    timeout: Duration,
) -> io::Result<()> {
    set_optional_timeout_best_effort(stream, kind, Some(timeout))
}

#[cfg(not(windows))]
fn set_optional_timeout_best_effort(
    stream: &LocalStream,
    kind: TimeoutKind,
    timeout: Option<Duration>,
) -> io::Result<()> {
    match kind {
        TimeoutKind::Send => stream.set_send_timeout(timeout),
        TimeoutKind::Recv => stream.set_recv_timeout(timeout),
    }
}

#[cfg(windows)]
fn run_windows_operation<T: Send + 'static>(
    timeout: Duration,
    operation: impl FnOnce() -> Result<T, ApiClientError> + Send + 'static,
) -> Result<T, ApiClientError> {
    WINDOWS_API_OPERATIONS
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |outstanding| {
            (outstanding < WINDOWS_API_OPERATION_LIMIT).then_some(outstanding + 1)
        })
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "Windows API operation circuit breaker is open",
            )
        })?;
    let (result_tx, result_rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        struct OperationGuard;
        impl Drop for OperationGuard {
            fn drop(&mut self) {
                WINDOWS_API_OPERATIONS.fetch_sub(1, Ordering::AcqRel);
            }
        }
        let _guard = OperationGuard;
        let _ = result_tx.send(operation());
    });
    result_rx
        .recv_timeout(timeout)
        .map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => ApiClientError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "Windows API operation timed out; the blocking transaction was abandoned",
            )),
            mpsc::RecvTimeoutError::Disconnected => ApiClientError::Io(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Windows API operation stopped without a result",
            )),
        })?
}

pub struct EventStream {
    reader: BufReader<LocalStream>,
}

impl EventStream {
    pub fn next_value(&mut self) -> Result<Option<serde_json::Value>, ApiClientError> {
        read_optional_json_line(&mut self.reader)
    }

    pub fn next_event(&mut self) -> Result<Option<SubscriptionEventEnvelope>, ApiClientError> {
        self.next_value()?
            .map(serde_json::from_value)
            .transpose()
            .map_err(ApiClientError::Json)
    }
}

#[derive(Debug)]
pub enum ApiClientError {
    Io(io::Error),
    Json(serde_json::Error),
    ErrorResponse(ErrorResponse),
    EmptyResponse,
    UnexpectedResult(String),
}

impl fmt::Display for ApiClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::Json(err) => write!(f, "{err}"),
            Self::ErrorResponse(response) => write!(f, "{}", response.error.message),
            Self::EmptyResponse => write!(f, "empty api response"),
            Self::UnexpectedResult(result) => write!(f, "unexpected api result: {result}"),
        }
    }
}

impl std::error::Error for ApiClientError {}

impl From<io::Error> for ApiClientError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<serde_json::Error> for ApiClientError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

fn write_request(stream: &mut LocalStream, request: &Request) -> Result<(), ApiClientError> {
    stream.write_all(serde_json::to_string(request)?.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    Ok(())
}

fn read_json_line<T: DeserializeOwned>(
    reader: &mut BufReader<LocalStream>,
) -> Result<T, ApiClientError> {
    let mut line = String::new();
    let read = reader.read_line(&mut line)?;
    if read == 0 || line.trim().is_empty() {
        return Err(ApiClientError::EmptyResponse);
    }
    serde_json::from_str(&line).map_err(ApiClientError::Json)
}

#[cfg(windows)]
fn read_json_line_limited<T: DeserializeOwned>(
    reader: &mut BufReader<LocalStream>,
    limit: usize,
) -> Result<T, ApiClientError> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(2) as u64)
        .read_until(b'\n', &mut bytes)?;
    let payload_len = bytes.strip_suffix(b"\n").map_or(bytes.len(), <[u8]>::len);
    if payload_len > limit {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "api response exceeds limit").into(),
        );
    }
    if bytes.is_empty() || bytes.iter().all(u8::is_ascii_whitespace) {
        return Err(ApiClientError::EmptyResponse);
    }
    serde_json::from_slice(&bytes).map_err(ApiClientError::Json)
}

#[cfg(not(windows))]
fn read_json_line_limited_until<T: DeserializeOwned>(
    reader: &mut BufReader<LocalStream>,
    limit: usize,
    timeout: Duration,
) -> Result<T, ApiClientError> {
    let deadline = Instant::now() + timeout;
    let mut bytes = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "API read timed out").into());
        }
        set_timeout_best_effort(reader.get_ref(), TimeoutKind::Recv, remaining)?;
        let available = reader.fill_buf()?;
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "API read timed out").into());
        }
        if available.is_empty() {
            break;
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let payload_len = newline.unwrap_or(available.len());
        if bytes
            .len()
            .checked_add(payload_len)
            .is_none_or(|len| len > limit)
        {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "api response exceeds limit").into(),
            );
        }
        bytes.extend_from_slice(&available[..payload_len]);
        reader.consume(payload_len + usize::from(newline.is_some()));
        if newline.is_some() {
            break;
        }
    }
    if bytes.is_empty() || bytes.iter().all(u8::is_ascii_whitespace) {
        return Err(ApiClientError::EmptyResponse);
    }
    serde_json::from_slice(&bytes).map_err(ApiClientError::Json)
}

fn read_optional_json_line<T: DeserializeOwned>(
    reader: &mut BufReader<LocalStream>,
) -> Result<Option<T>, ApiClientError> {
    let mut line = String::new();
    let read = reader.read_line(&mut line)?;
    if read == 0 {
        return Ok(None);
    }
    if line.trim().is_empty() {
        return Err(ApiClientError::EmptyResponse);
    }
    serde_json::from_str(&line)
        .map(Some)
        .map_err(ApiClientError::Json)
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum WireResponse {
    Success(Box<SuccessResponse>),
    Error(ErrorResponse),
}

pub(crate) fn parse_response_value(
    value: serde_json::Value,
) -> Result<SuccessResponse, ApiClientError> {
    match serde_json::from_value(value)? {
        WireResponse::Success(response) => Ok(*response),
        WireResponse::Error(response) => Err(ApiClientError::ErrorResponse(response)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_session_target_resolves_named_session_socket() {
        let client = ApiClient::for_target(ConnectionTarget::LocalSession(Some("work".into())));
        assert!(client.socket_path().ends_with("sessions/work/axis.sock"));
    }

    #[test]
    fn socket_path_target_uses_explicit_path() {
        let path = PathBuf::from("/tmp/axis-test.sock");
        let client = ApiClient::for_target(ConnectionTarget::SocketPath(path.clone()));
        assert_eq!(client.socket_path(), path);
    }

    #[cfg(windows)]
    #[test]
    fn windows_abandoned_operations_trip_a_bounded_circuit() {
        let (release_tx, release_rx) = mpsc::sync_channel(0);
        let (release_tx_2, release_rx_2) = mpsc::sync_channel(0);
        let first = std::thread::spawn(move || {
            run_windows_operation(Duration::from_millis(20), move || {
                release_rx.recv().unwrap();
                Ok(())
            })
        });
        let second = std::thread::spawn(move || {
            run_windows_operation(Duration::from_millis(20), move || {
                release_rx_2.recv().unwrap();
                Ok(())
            })
        });
        assert!(
            matches!(first.join().unwrap(), Err(ApiClientError::Io(ref error)) if error.kind() == io::ErrorKind::TimedOut)
        );
        assert!(
            matches!(second.join().unwrap(), Err(ApiClientError::Io(ref error)) if error.kind() == io::ErrorKind::TimedOut)
        );
        assert!(matches!(
            run_windows_operation(Duration::from_millis(20), || Ok(())),
            Err(ApiClientError::Io(ref error)) if error.kind() == io::ErrorKind::WouldBlock
        ));
        release_tx.send(()).unwrap();
        release_tx_2.send(()).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_timed_subscription_is_explicitly_unsupported() {
        let client = ApiClient::for_target(ConnectionTarget::SocketPath("missing".into()));
        let request = Request {
            id: "events".into(),
            method: Method::EventsSubscribe(EventsSubscribeParams {
                subscriptions: Vec::new(),
            }),
        };
        assert!(matches!(
            client.subscribe_value(&request, Some(Duration::from_secs(1))),
            Err(ApiClientError::Io(ref error)) if error.kind() == io::ErrorKind::Unsupported
        ));
    }

    #[cfg(unix)]
    #[test]
    fn limited_request_read_has_a_wall_clock_deadline() {
        use std::io::Read as _;

        let path = std::env::temp_dir().join(format!(
            "axis-api-slow-drip-{}-{:?}.sock",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).expect("bind test socket");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept test client");
            let mut request = [0; 256];
            let _ = stream.read(&mut request);
            for byte in b"{\"id\":\"slow\",\"result\":{}}\n" {
                if stream.write_all(std::slice::from_ref(byte)).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let client = ApiClient::for_target(ConnectionTarget::SocketPath(path.clone()));
        let request = Request {
            id: "slow".into(),
            method: Method::Ping(PingParams::default()),
        };
        let started = Instant::now();

        let error = client
            .request_value_with_timeout_and_limit(&request, Duration::from_millis(50), Some(1024))
            .expect_err("slow-drip response must exceed the wall-clock deadline");

        assert!(matches!(
            error,
            ApiClientError::Io(ref error)
                if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
        ));
        assert!(started.elapsed() < Duration::from_millis(200));
        server.join().expect("test server");
        let _ = std::fs::remove_file(path);
    }

    #[cfg(unix)]
    #[test]
    fn request_read_is_bounded_by_timeout() {
        use std::io::Read as _;

        let path = std::env::temp_dir().join(format!(
            "axis-api-timeout-{}-{:?}.sock",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).expect("bind test socket");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept test client");
            let mut request = [0; 256];
            let _ = stream.read(&mut request);
            std::thread::sleep(Duration::from_millis(100));
        });
        let client = ApiClient::for_target(ConnectionTarget::SocketPath(path.clone()));
        let request = Request {
            id: "timeout".into(),
            method: Method::Ping(PingParams::default()),
        };

        let error = client
            .request_value_with_timeout(&request, Duration::from_millis(20))
            .expect_err("silent server must time out");

        assert!(matches!(
            error,
            ApiClientError::Io(ref error)
                if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
        ));
        server.join().expect("test server");
        let _ = std::fs::remove_file(path);
    }
}
