//! Typed in-process output commands from the headless runtime to Axis Link.
//! These are not a wire protocol and are converted only to generated Link bodies.

#[cfg_attr(test, derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ServerOutput {
    Frame(crate::protocol::FrameData),
    Terminal(crate::protocol::TerminalFrame),
    ServerShutdown {
        disposition: crate::protocol::ShutdownDisposition,
        reason: Option<String>,
    },
    Notify {
        kind: crate::protocol::NotifyKind,
        message: String,
        body: Option<String>,
    },
    Clipboard {
        data: String,
    },
    WindowTitle {
        title: Option<String>,
    },
    ReloadSoundConfig,
    MouseCapture {
        enabled: bool,
    },
    PrefixInputSource {
        active: bool,
    },
    Reconnect {
        client_id: u64,
        epoch: u64,
        target: crate::control_plane::ReconnectTarget,
    },
    ControlPlaneRequest {
        client_id: u64,
        epoch: u64,
        request_id: u64,
        operation: crate::protocol::ClientControlPlaneOperation,
    },
    ReconnectAccepted {
        error: Option<String>,
    },
}

#[cfg(test)]
pub(crate) fn encode_test_output(output: &ServerOutput) -> Vec<u8> {
    serde_json::to_vec(output).expect("test ServerOutput serialization")
}
