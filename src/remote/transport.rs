use std::fmt;
use std::path::PathBuf;
use std::process::Output;
use std::sync::{atomic::AtomicBool, Arc};
use std::time::Duration;

use super::{MAX_FLEET_HEADER_BYTES, MAX_FLEET_PAYLOAD_BYTES};

/// Transport-neutral operations required by Axis host control and attach.
pub(crate) trait RemoteTransport {
    fn capabilities(&self) -> TransportCapabilities;
    fn execute_helper(
        &self,
        helper: HelperCommand<'_>,
        stdin: &[u8],
        control: HelperControl,
    ) -> Result<Output, TransportError>;
    fn open_bridge(&self, request: BridgeRequest) -> Result<Box<dyn Bridge>, TransportError>;
}

pub(crate) trait Bridge: Send {}

#[derive(Clone)]
pub(crate) struct HelperControl {
    pub(crate) timeout: Duration,
    pub(crate) cancelled: Arc<AtomicBool>,
}

impl Default for HelperControl {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BridgeRequest {
    pub(crate) axis: String,
    pub(crate) session: String,
    pub(crate) local_socket: PathBuf,
    pub(crate) gateway: Option<GatewayForward>,
    pub(crate) require_running: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GatewayForward {
    pub(crate) local_port: u16,
    pub(crate) remote_port: u16,
}

impl GatewayForward {
    pub(crate) fn descriptor(self) -> String {
        format!(
            "127.0.0.1:{}:127.0.0.1:{}",
            self.local_port, self.remote_port
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TransportCapabilities {
    pub(crate) long_lived_bridge: bool,
    pub(crate) managed_keepalive: bool,
    pub(crate) bootstrap: bool,
    pub(crate) live_handoff: bool,
}

/// Fixed remote Axis helpers. Transports choose how these are invoked; callers
/// cannot smuggle transport-specific flags or arbitrary commands through here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HelperCommand<'a> {
    HostControl { axis: &'a str },
    RequireRunning { axis: &'a str, session: &'a str },
    FleetUpdate,
}

impl HelperCommand<'_> {
    pub(crate) fn max_stdin_bytes(self) -> usize {
        match self {
            Self::HostControl { .. } | Self::RequireRunning { .. } => MAX_HELPER_MESSAGE_BYTES,
            Self::FleetUpdate => MAX_FLEET_PAYLOAD_BYTES + MAX_FLEET_HEADER_BYTES + 1,
        }
    }

    pub(crate) fn accepts_stdin_len(self, len: usize) -> bool {
        len <= self.max_stdin_bytes()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransportErrorKind {
    Unavailable,
    Authentication,
    Connection,
    Protocol,
    Bounds,
    HelperFailure,
    Unsupported,
    Cancelled,
    Timeout,
}

#[derive(Debug)]
pub(crate) struct TransportError {
    pub(crate) kind: TransportErrorKind,
    message: String,
}

impl TransportError {
    pub(crate) fn new(kind: TransportErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for TransportError {}

impl From<TransportError> for std::io::Error {
    fn from(error: TransportError) -> Self {
        let kind = match error.kind {
            TransportErrorKind::Unavailable => std::io::ErrorKind::NotFound,
            TransportErrorKind::Authentication => std::io::ErrorKind::PermissionDenied,
            TransportErrorKind::Connection => std::io::ErrorKind::ConnectionAborted,
            TransportErrorKind::Protocol | TransportErrorKind::Bounds => {
                std::io::ErrorKind::InvalidData
            }
            TransportErrorKind::HelperFailure => std::io::ErrorKind::Other,
            TransportErrorKind::Unsupported => std::io::ErrorKind::Unsupported,
            TransportErrorKind::Cancelled => std::io::ErrorKind::Interrupted,
            TransportErrorKind::Timeout => std::io::ErrorKind::TimedOut,
        };
        std::io::Error::new(kind, error)
    }
}

pub(super) const MAX_HELPER_MESSAGE_BYTES: usize = 64 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fleet_update_accepts_exact_framed_maximum_only() {
        let helper = HelperCommand::FleetUpdate;
        let maximum = MAX_FLEET_PAYLOAD_BYTES + MAX_FLEET_HEADER_BYTES + 1;
        assert!(helper.accepts_stdin_len(maximum));
        assert!(!helper.accepts_stdin_len(maximum + 1));
    }
}
