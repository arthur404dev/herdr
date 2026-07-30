use std::fmt;
use std::path::PathBuf;

/// Transport-neutral operations required by Axis host control and attach.
pub(crate) trait RemoteTransport {
    fn capabilities(&self) -> TransportCapabilities;
    fn open_bridge(&self, request: BridgeRequest) -> Result<Box<dyn Bridge>, TransportError>;
}

pub(crate) trait Bridge: Send {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BridgeRequest {
    pub(crate) axis: String,
    pub(crate) session: String,
    pub(crate) local_socket: PathBuf,
    pub(crate) require_running: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TransportCapabilities {
    pub(crate) long_lived_bridge: bool,
    pub(crate) managed_keepalive: bool,
    pub(crate) bootstrap: bool,
    pub(crate) live_handoff: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransportErrorKind {
    Unavailable,
    Protocol,
    Unsupported,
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
        let kind = if error.kind == TransportErrorKind::Protocol {
            std::io::ErrorKind::InvalidData
        } else {
            match error.kind {
                TransportErrorKind::Unavailable => std::io::ErrorKind::NotFound,
                TransportErrorKind::Unsupported => std::io::ErrorKind::Unsupported,
                TransportErrorKind::Protocol => unreachable!(),
            }
        };
        std::io::Error::new(kind, error)
    }
}
