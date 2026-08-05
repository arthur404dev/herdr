//! Axis Link transport for live TUI and terminal attachments.
//!

use std::collections::{BTreeSet, VecDeque};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LockResult, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use prost::Message as _;
use tokio::sync::mpsc;
use tracing::{debug, info};

#[cfg(unix)]
use crate::protocol::axis_link_v1::attachment::{LifecycleError, RandomSource};
use crate::protocol::axis_link_v1::carrier::LocalConnection;
use crate::protocol::axis_link_v1::client_runtime::{
    activate_initial_handshake, initial_handshake_from_envelope, production_limits,
};
use crate::protocol::axis_link_v1::core::encode_frame;
use crate::protocol::axis_link_v1::generated::{
    self, envelope, input_event, presentation_baseline, Domain, PresentationBaseline,
    PresentationEncoding, Role,
};
use crate::protocol::axis_link_v1::request::SystemClock;
use crate::protocol::axis_link_v1::runtime::{
    CanonicalRuntime, GraphicsBlob, GraphicsPresentation, RuntimeError, StreamDispatch,
};
use crate::protocol::axis_link_v1::terminal::TerminalDispatch;
use crate::server::client_accept::HandshakePermit;

const MAX_COMPLETED_LINK_CLEANUPS: usize = 1_024;

#[derive(Clone)]
pub(crate) struct SharedLinkRuntime {
    runtime: Arc<Mutex<CanonicalRuntime<SystemClock>>>,
    cleanup: Arc<LinkCleanupQueue>,
}

impl SharedLinkRuntime {
    pub(crate) fn lock(&self) -> LockResult<MutexGuard<'_, CanonicalRuntime<SystemClock>>> {
        self.runtime.lock()
    }

    pub(crate) fn take_cleanup_events(&self) -> Vec<LinkCleanupEvent> {
        self.cleanup.take()
    }

    pub(crate) fn finish_cleanup_event(&self, event: LinkCleanupEvent, succeeded: bool) {
        self.cleanup.finish(event, succeeded);
    }

    #[cfg(test)]
    pub(crate) fn request_cleanup_for_test(
        &self,
        event: LinkCleanupEvent,
    ) -> Result<(), crate::protocol::axis_link_v1::attachment::LifecycleError> {
        self.cleanup.request(event)
    }

    #[cfg(test)]
    pub(crate) fn fail_cleanup_request_once(&self, event: LinkCleanupEvent) {
        self.cleanup.fail_request_once(event);
    }

    #[cfg(test)]
    pub(crate) fn fail_cleanup_once(&self, event: LinkCleanupEvent) {
        self.cleanup.fail_once(event);
    }

    #[cfg(test)]
    pub(crate) fn cleanup_failure_injected(&self, event: LinkCleanupEvent) -> bool {
        self.cleanup.failure_injected(event)
    }
}

const MAX_SERVER_STREAM_EVENTS: usize = 256;
const HANDSHAKE_IO_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_IO_PARK_TIMEOUT: Duration = Duration::from_millis(1);

// Consumed by the Task 8 owner-thread relay in a later implementation slice.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct ServerStreamEvent {
    pub(crate) client_id: u64,
    pub(crate) attachment_id: [u8; 16],
    pub(crate) dispatch: StreamDispatch,
}

fn stream_events() -> &'static (
    std::sync::mpsc::SyncSender<ServerStreamEvent>,
    Mutex<std::sync::mpsc::Receiver<ServerStreamEvent>>,
) {
    static EVENTS: std::sync::OnceLock<(
        std::sync::mpsc::SyncSender<ServerStreamEvent>,
        Mutex<std::sync::mpsc::Receiver<ServerStreamEvent>>,
    )> = std::sync::OnceLock::new();
    EVENTS.get_or_init(|| {
        let (sender, receiver) = std::sync::mpsc::sync_channel(MAX_SERVER_STREAM_EVENTS);
        (sender, Mutex::new(receiver))
    })
}

// Consumed by the Task 8 owner-thread relay in a later implementation slice.
#[allow(dead_code)]
pub(crate) fn try_take_stream_event() -> Option<ServerStreamEvent> {
    stream_events().1.lock().ok()?.try_recv().ok()
}

fn emit_stream_event(event: ServerStreamEvent) -> io::Result<()> {
    stream_events()
        .0
        .try_send(event)
        .map_err(|error| match error {
            std::sync::mpsc::TrySendError::Full(_) => io::Error::new(
                io::ErrorKind::WouldBlock,
                "Axis Link stream event queue full",
            ),
            std::sync::mpsc::TrySendError::Disconnected(_) => io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Axis Link stream event owner stopped",
            ),
        })
}

#[cfg(unix)]
const RECONNECT_DRAIN_TIMEOUT: Duration = Duration::from_secs(15);

#[cfg(unix)]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TransferableReconnectPlan {
    transfer: generated::TransferableReconnectNonce,
    expires_at: Instant,
}

#[cfg(unix)]
impl TransferableReconnectPlan {
    pub(crate) fn into_transfer(mut self) -> Option<generated::TransferableReconnectNonce> {
        let remaining = self.expires_at.checked_duration_since(Instant::now())?;
        let ttl_ms = u32::try_from(remaining.as_millis()).ok()?.max(1);
        self.transfer.issue.as_mut()?.ttl_ms = ttl_ms;
        Some(self.transfer)
    }
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReconnectDrainOutcome {
    Ready,
    TimedOut,
    WriteFailed,
}

#[cfg(unix)]
struct SystemRandom(std::fs::File);

#[cfg(unix)]
impl SystemRandom {
    fn open() -> io::Result<Self> {
        Ok(Self(std::fs::File::open("/dev/urandom")?))
    }
}

#[cfg(unix)]
impl RandomSource for SystemRandom {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), LifecycleError> {
        use std::io::Read as _;
        self.0
            .read_exact(bytes)
            .map_err(|_| LifecycleError::Unavailable)
    }
}

#[derive(Clone, Debug)]
pub(crate) enum LinkOutbound {
    Body(Box<envelope::Body>),
    Baseline(Box<PresentationBaseline>),
    Frame(Box<generated::PresentationFrame>),
    Graphics {
        blobs: Vec<GraphicsBlob>,
        presentation: Box<GraphicsPresentation>,
    },
    #[cfg(test)]
    Legacy(Vec<u8>),
}

impl LinkOutbound {
    pub(crate) fn body(body: envelope::Body) -> Self {
        Self::Body(Box::new(body))
    }

    pub(crate) fn baseline(baseline: PresentationBaseline) -> Self {
        Self::Baseline(Box::new(baseline))
    }

    pub(crate) fn frame(frame: generated::PresentationFrame) -> Self {
        Self::Frame(Box::new(frame))
    }

    pub(crate) fn graphics(blobs: Vec<GraphicsBlob>, presentation: GraphicsPresentation) -> Self {
        Self::Graphics {
            blobs,
            presentation: Box::new(presentation),
        }
    }
}

#[cfg(test)]
impl From<Vec<u8>> for LinkOutbound {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Legacy(bytes)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ClientWriter {
    pub(crate) control: ClientControlWriter,
    pub(crate) render: ClientRenderWriter,
}

impl ClientWriter {
    pub(crate) fn wake_link_outbound(&self) {
        match &self.control.target {
            ClientControlTarget::Link(shared) => shared.wake(),
            #[cfg(test)]
            ClientControlTarget::Test(_) => {}
        }
    }

    pub(crate) fn stop_link_outbound(&self) {
        match &self.control.target {
            ClientControlTarget::Link(shared) => shared.stop(),
            #[cfg(test)]
            ClientControlTarget::Test(_) => {}
        }
    }

    pub(crate) fn drain_ack(&self) -> std::sync::mpsc::Receiver<io::Result<()>> {
        match &self.control.target {
            ClientControlTarget::Link(shared) => shared.arm_response_drain_ack(),
            #[cfg(test)]
            ClientControlTarget::Test(_) => {
                let (sender, receiver) = std::sync::mpsc::channel();
                let _ = sender.send(Ok(()));
                receiver
            }
        }
    }

    pub(crate) fn attachment_id(&self) -> Option<[u8; 16]> {
        match &self.control.target {
            ClientControlTarget::Link(shared) => Some(shared.attachment_id),
            #[cfg(test)]
            ClientControlTarget::Test(_) => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn test_channel(
        control: std::sync::mpsc::Sender<Vec<u8>>,
        render: std::sync::mpsc::SyncSender<Vec<u8>>,
    ) -> Self {
        Self {
            control: ClientControlWriter {
                target: ClientControlTarget::Test(control),
            },
            render: ClientRenderWriter {
                target: ClientRenderTarget::Test(render),
            },
        }
    }

    #[cfg(test)]
    pub(crate) fn test_outbound_channel(sender: std::sync::mpsc::SyncSender<LinkOutbound>) -> Self {
        let (control, _receiver) = std::sync::mpsc::channel();
        Self {
            control: ClientControlWriter {
                target: ClientControlTarget::Test(control),
            },
            render: ClientRenderWriter {
                target: ClientRenderTarget::TestOutbound(sender),
            },
        }
    }

    #[cfg(unix)]
    pub(crate) fn prepare_reconnect_drain(
        &self,
        destination_server_lineage: Vec<u8>,
        target_context_id: String,
    ) -> io::Result<TransferableReconnectPlan> {
        #[cfg(not(test))]
        let ClientControlTarget::Link(shared) = &self.control.target;
        #[cfg(test)]
        let shared = match &self.control.target {
            ClientControlTarget::Link(shared) => shared,
            ClientControlTarget::Test(_) => {
                return Err(io::Error::other(
                    "reconnect drain requires an Axis Link writer",
                ));
            }
        };
        let expires_at = Instant::now() + crate::protocol::axis_link_v1::attachment::RECONNECT_TTL;
        let mut rng = SystemRandom::open()?;
        let issue = shared
            .runtime
            .lock()
            .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?
            .prepare_transferable_reconnect_drain(
                shared.attachment_id,
                destination_server_lineage,
                target_context_id,
                RECONNECT_DRAIN_TIMEOUT.as_millis() as u32,
                &mut rng,
            )
            .map_err(runtime_io)?;
        let mut state = shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.drain = DrainStatus::Waiting;
        state.wake = true;
        shared.ready.notify_all();
        Ok(TransferableReconnectPlan {
            transfer: issue,
            expires_at,
        })
    }

    #[cfg(unix)]
    pub(crate) fn wait_reconnect_drain(&self) -> ReconnectDrainOutcome {
        #[cfg(not(test))]
        let ClientControlTarget::Link(shared) = &self.control.target;
        #[cfg(test)]
        let shared = match &self.control.target {
            ClientControlTarget::Link(shared) => shared,
            ClientControlTarget::Test(_) => return ReconnectDrainOutcome::WriteFailed,
        };
        shared.wait_for_drain(RECONNECT_DRAIN_TIMEOUT)
    }

    #[cfg(test)]
    pub(crate) fn is_test_channel(&self) -> bool {
        matches!(
            (&self.control.target, &self.render.target),
            (ClientControlTarget::Test(_), ClientRenderTarget::Test(_))
        )
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ClientControlWriter {
    target: ClientControlTarget,
}

#[derive(Clone, Debug)]
enum ClientControlTarget {
    Link(Arc<LinkWriterShared>),
    #[cfg(test)]
    Test(std::sync::mpsc::Sender<Vec<u8>>),
}

#[derive(Clone, Debug)]
pub(crate) struct ClientRenderWriter {
    target: ClientRenderTarget,
}

#[derive(Clone, Debug)]
enum ClientRenderTarget {
    Link(Arc<LinkWriterShared>),
    #[cfg(test)]
    Test(std::sync::mpsc::SyncSender<Vec<u8>>),
    #[cfg(test)]
    TestOutbound(std::sync::mpsc::SyncSender<LinkOutbound>),
}

struct LinkWriterShared {
    runtime: SharedLinkRuntime,
    attachment_id: [u8; 16],
    state: Mutex<LinkWriterState>,
    ready: Condvar,
    #[cfg(test)]
    writer_would_block: AtomicBool,
    #[cfg(test)]
    writer_exited: AtomicBool,
}

/// Narrow owner handle for waking an Automation attachment's transport writer.
#[derive(Clone, Debug)]
pub(crate) struct AutomationWriterWake(Arc<LinkWriterShared>);

impl AutomationWriterWake {
    pub(crate) fn wake(&self) {
        self.0.wake();
    }

    pub(crate) fn stop(&self) {
        self.0.stop();
    }

    pub(crate) fn drain_ack(&self) -> std::sync::mpsc::Receiver<io::Result<()>> {
        self.0.arm_response_drain_ack()
    }

    #[cfg(test)]
    pub(crate) fn test_new(runtime: SharedLinkRuntime, attachment_id: [u8; 16]) -> Self {
        Self(Arc::new(LinkWriterShared {
            runtime,
            attachment_id,
            state: Mutex::new(LinkWriterState::default()),
            ready: Condvar::new(),
            writer_would_block: AtomicBool::new(false),
            writer_exited: AtomicBool::new(false),
        }))
    }

    #[cfg(test)]
    pub(crate) fn was_woken(&self) -> bool {
        self.0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .wake
    }

    #[cfg(test)]
    pub(crate) fn is_stopped(&self) -> bool {
        self.0.stopped()
    }
}

impl LinkWriterShared {
    fn arm_response_drain_ack(&self) -> std::sync::mpsc::Receiver<io::Result<()>> {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.response_drain_ack = Some(sender);
        state.wake = true;
        self.ready.notify_one();
        receiver
    }
}

impl std::fmt::Debug for LinkWriterShared {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LinkWriterShared")
            .field("attachment_id", &self.attachment_id)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DrainStatus {
    #[default]
    Idle,
    Waiting,
    Ready,
    WriteFailed,
}

#[derive(Debug, Default)]
struct LinkWriterState {
    stopped: bool,
    wake: bool,
    drain: DrainStatus,
    response_drain_ack: Option<std::sync::mpsc::Sender<io::Result<()>>>,
}

impl ClientControlWriter {
    pub(crate) fn send<T: Into<LinkOutbound>>(
        &self,
        outbound: T,
    ) -> Result<(), std::sync::mpsc::SendError<LinkOutbound>> {
        let outbound = outbound.into();
        match &self.target {
            ClientControlTarget::Link(shared) => {
                shared.publish(outbound).map_err(std::sync::mpsc::SendError)
            }
            #[cfg(test)]
            ClientControlTarget::Test(sender) => match outbound {
                LinkOutbound::Legacy(bytes) => sender
                    .send(bytes)
                    .map_err(|error| std::sync::mpsc::SendError(LinkOutbound::Legacy(error.0))),
                outbound => Err(std::sync::mpsc::SendError(outbound)),
            },
        }
    }
}

impl ClientRenderWriter {
    /// Success means Link admitted every blob stream and its referencing presentation.
    pub(crate) fn try_publish_graphics(
        &self,
        blobs: Vec<GraphicsBlob>,
        presentation: GraphicsPresentation,
    ) -> Result<(), std::sync::mpsc::TrySendError<LinkOutbound>> {
        self.try_send(LinkOutbound::graphics(blobs, presentation))
    }

    pub(crate) fn try_send<T: Into<LinkOutbound>>(
        &self,
        outbound: T,
    ) -> Result<(), std::sync::mpsc::TrySendError<LinkOutbound>> {
        let outbound = outbound.into();
        match &self.target {
            ClientRenderTarget::Link(shared) => shared.publish(outbound).map_err(|outbound| {
                if shared.stopped() {
                    std::sync::mpsc::TrySendError::Disconnected(outbound)
                } else {
                    std::sync::mpsc::TrySendError::Full(outbound)
                }
            }),
            #[cfg(test)]
            ClientRenderTarget::Test(sender) => match outbound {
                LinkOutbound::Legacy(bytes) => {
                    sender.try_send(bytes).map_err(|error| match error {
                        std::sync::mpsc::TrySendError::Full(bytes) => {
                            std::sync::mpsc::TrySendError::Full(LinkOutbound::Legacy(bytes))
                        }
                        std::sync::mpsc::TrySendError::Disconnected(bytes) => {
                            std::sync::mpsc::TrySendError::Disconnected(LinkOutbound::Legacy(bytes))
                        }
                    })
                }
                outbound => Err(std::sync::mpsc::TrySendError::Disconnected(outbound)),
            },
            #[cfg(test)]
            ClientRenderTarget::TestOutbound(sender) => sender.try_send(outbound),
        }
    }
}

impl LinkWriterShared {
    fn wake(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.wake = true;
        self.ready.notify_one();
    }

    fn publish(&self, outbound: LinkOutbound) -> Result<(), LinkOutbound> {
        if self.stopped() {
            return Err(outbound);
        }
        let result = self
            .runtime
            .lock()
            .map_err(|_| ())
            .and_then(|mut runtime| match &outbound {
                LinkOutbound::Body(body) => runtime
                    .publish_outbound_body(self.attachment_id, body.as_ref().clone())
                    .map_err(|_| ()),
                LinkOutbound::Baseline(baseline) => runtime
                    .publish_presentation_baseline(self.attachment_id, baseline.as_ref().clone())
                    .map_err(|_| ()),
                LinkOutbound::Frame(frame) => runtime
                    .publish_presentation_frame(self.attachment_id, frame.as_ref().clone())
                    .map_err(|_| ()),
                LinkOutbound::Graphics {
                    blobs,
                    presentation,
                } => runtime
                    .publish_graphics(
                        self.attachment_id,
                        blobs.clone(),
                        presentation.as_ref().clone(),
                    )
                    .map(|_| ())
                    .map_err(|_| ()),
                #[cfg(test)]
                LinkOutbound::Legacy(_) => Err(()),
            });
        if result.is_err() {
            return Err(outbound);
        }
        self.wake();
        Ok(())
    }

    fn wait(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        while !state.stopped && !state.wake {
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
        state.wake = false;
        !state.stopped
    }

    fn record_drain_ready(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.drain == DrainStatus::Waiting {
            state.drain = DrainStatus::Ready;
            self.ready.notify_all();
        }
    }

    #[cfg(unix)]
    fn wait_for_drain(&self, timeout: Duration) -> ReconnectDrainOutcome {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        while state.drain == DrainStatus::Waiting {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return ReconnectDrainOutcome::TimedOut;
            }
            let (next, result) = self
                .ready
                .wait_timeout(state, remaining)
                .unwrap_or_else(|error| error.into_inner());
            state = next;
            if result.timed_out() && state.drain == DrainStatus::Waiting {
                return ReconnectDrainOutcome::TimedOut;
            }
        }
        match state.drain {
            DrainStatus::Ready => ReconnectDrainOutcome::Ready,
            _ => ReconnectDrainOutcome::WriteFailed,
        }
    }

    fn stop(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.stopped = true;
        if state.drain == DrainStatus::Waiting {
            state.drain = DrainStatus::WriteFailed;
        }
        if let Some(ack) = state.response_drain_ack.take() {
            let _ = ack.send(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Axis Link writer stopped before response drained",
            )));
        }
        self.ready.notify_all();
    }

    fn acknowledge_response_drain(&self) -> bool {
        let ack = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .response_drain_ack
            .take();
        if let Some(ack) = ack {
            let _ = ack.send(Ok(()));
            true
        } else {
            false
        }
    }

    fn stopped(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .stopped
    }
}

/// Internal typed events delivered to the existing headless runtime loop.
// Later clipboard/API migrations still construct a bounded subset outside the live Link TUI path.
#[allow(dead_code)]
#[derive(Debug)]
pub(crate) enum ServerEvent {
    AutomationConnected {
        attachment_id: [u8; 16],
        owner_id: u64,
        wake: AutomationWriterWake,
        ack: std::sync::mpsc::SyncSender<()>,
    },
    AutomationDisconnected {
        attachment_id: [u8; 16],
        owner_id: u64,
    },
    ResponseDrained,
    /// A disconnect completed runtime cleanup and may have queued terminal output for peers.
    LinkOutboundReadyAfterCleanup,
    ClientConnected {
        client_id: u64,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
        render_encoding: crate::protocol::RenderEncoding,
        keybindings: Option<Box<crate::config::LiveKeybindConfig>>,
        direct_attach_requested: bool,
        provisional_reconnect: bool,
        writer: ClientWriter,
    },
    ClientInput {
        client_id: u64,
        data: Vec<u8>,
    },
    ClientInputEvents {
        client_id: u64,
        events: Vec<crate::protocol::ClientInputEvent>,
    },
    ClientLinkInputEvents {
        client_id: u64,
        events: Vec<generated::InputEvent>,
    },
    ClientObserveTerminal {
        client_id: u64,
        target: String,
    },
    ClientObserveTerminalWithDimensions {
        client_id: u64,
        target: String,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    },
    ClientControlTerminal {
        client_id: u64,
        target: String,
        takeover: bool,
    },
    ClientScrollAttach {
        client_id: u64,
        pane_id: String,
        attached: bool,
        ownership_generation: u64,
    },
    ClientAttachScroll {
        client_id: u64,
        source: crate::protocol::AttachScrollSource,
        direction: crate::protocol::AttachScrollDirection,
        lines: u16,
        column: Option<u16>,
        row: Option<u16>,
        modifiers: u8,
    },
    ClientResize {
        client_id: u64,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    },
    ClientReconnectArrived {
        client_id: u64,
        target: crate::control_plane::ReconnectTarget,
    },
    ClientReconnectResult {
        client_id: u64,
        claimed_client_id: u64,
        epoch: u64,
        target: crate::control_plane::ReconnectTarget,
        error: Option<String>,
    },
    ClientControlPlaneResult {
        client_id: u64,
        claimed_client_id: u64,
        epoch: u64,
        request_id: u64,
        catalog: Option<crate::control_plane_read::ControlPlaneCatalog>,
        reconnect: Option<crate::control_plane::SessionRef>,
        error: Option<String>,
    },
    ClientDetach {
        client_id: u64,
    },
    ClientDisconnected {
        client_id: u64,
    },
    ClientWriterDrained {
        client_id: u64,
    },
    ClientDrainReady {
        client_id: u64,
        ready: generated::DrainReady,
    },
    ShutdownSignal(crate::platform::ServerShutdownSignal),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum LinkCleanupEvent {
    AbortStream {
        attachment_id: [u8; 16],
        stream_id: u64,
    },
    Unsubscribe {
        attachment_id: [u8; 16],
        domain: i32,
    },
    UnmapPort {
        attachment_id: [u8; 16],
        mapping_id: u64,
    },
    CancelJob {
        attachment_id: [u8; 16],
        request_id: u64,
    },
}

#[derive(Default)]
struct LinkCleanupState {
    pending: VecDeque<LinkCleanupEvent>,
    active: BTreeSet<LinkCleanupEvent>,
    completed: BTreeSet<LinkCleanupEvent>,
    completed_order: VecDeque<LinkCleanupEvent>,
    #[cfg(test)]
    fail_request_once: BTreeSet<LinkCleanupEvent>,
    #[cfg(test)]
    fail_once: BTreeSet<LinkCleanupEvent>,
}

#[derive(Default)]
struct LinkCleanupQueue {
    state: Mutex<LinkCleanupState>,
}

impl LinkCleanupQueue {
    fn request(
        &self,
        event: LinkCleanupEvent,
    ) -> Result<(), crate::protocol::axis_link_v1::attachment::LifecycleError> {
        use crate::protocol::axis_link_v1::attachment::LifecycleError;

        let mut state = self.state.lock().map_err(|_| LifecycleError::Unavailable)?;
        #[cfg(test)]
        if state.fail_request_once.remove(&event) {
            return Err(LifecycleError::Unavailable);
        }
        if state.completed.contains(&event) {
            return Ok(());
        }
        if state.active.contains(&event) {
            return Err(LifecycleError::Unavailable);
        }
        state.active.insert(event);
        state.pending.push_back(event);
        Err(LifecycleError::Unavailable)
    }

    fn take(&self) -> Vec<LinkCleanupEvent> {
        self.state
            .lock()
            .map(|mut state| state.pending.drain(..).collect())
            .unwrap_or_default()
    }

    fn finish(&self, event: LinkCleanupEvent, succeeded: bool) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if succeeded {
            if state.active.remove(&event) && state.completed.insert(event) {
                state.completed_order.push_back(event);
            }
            while state.completed_order.len() > MAX_COMPLETED_LINK_CLEANUPS {
                if let Some(expired) = state.completed_order.pop_front() {
                    state.completed.remove(&expired);
                }
            }
        } else if state.active.contains(&event) && !state.pending.contains(&event) {
            state.pending.push_back(event);
        }
    }

    #[cfg(test)]
    fn fail_request_once(&self, event: LinkCleanupEvent) {
        if let Ok(mut state) = self.state.lock() {
            state.fail_request_once.insert(event);
        }
    }

    #[cfg(test)]
    fn fail_once(&self, event: LinkCleanupEvent) {
        if let Ok(mut state) = self.state.lock() {
            state.fail_once.insert(event);
        }
    }

    #[cfg(test)]
    fn failure_injected(&self, event: LinkCleanupEvent) -> bool {
        self.state
            .lock()
            .is_ok_and(|mut state| state.fail_once.remove(&event))
    }
}

struct LinkCleanup(Arc<LinkCleanupQueue>);

impl crate::protocol::axis_link_v1::runtime::RuntimeCleanupService for LinkCleanup {
    fn abort_stream(
        &self,
        attachment_id: [u8; 16],
        stream_id: u64,
    ) -> Result<(), crate::protocol::axis_link_v1::attachment::LifecycleError> {
        self.0.request(LinkCleanupEvent::AbortStream {
            attachment_id,
            stream_id,
        })
    }

    fn unsubscribe(
        &self,
        attachment_id: [u8; 16],
        domain: i32,
    ) -> Result<(), crate::protocol::axis_link_v1::attachment::LifecycleError> {
        self.0.request(LinkCleanupEvent::Unsubscribe {
            attachment_id,
            domain,
        })
    }

    fn unmap_port(
        &self,
        attachment_id: [u8; 16],
        mapping_id: u64,
    ) -> Result<(), crate::protocol::axis_link_v1::attachment::LifecycleError> {
        self.0.request(LinkCleanupEvent::UnmapPort {
            attachment_id,
            mapping_id,
        })
    }

    fn cancel_job(
        &self,
        attachment_id: [u8; 16],
        request_id: u64,
    ) -> Result<(), crate::protocol::axis_link_v1::attachment::LifecycleError> {
        self.0.request(LinkCleanupEvent::CancelJob {
            attachment_id,
            request_id,
        })
    }
}

pub(crate) fn new_shared_runtime(session_id: String) -> io::Result<SharedLinkRuntime> {
    new_shared_runtime_with_identity_source(session_id, || {
        crate::protocol::axis_link_v1::new_identity()
    })
}

fn new_shared_runtime_with_identity_source(
    session_id: String,
    mut identity: impl FnMut() -> io::Result<[u8; 16]>,
) -> io::Result<SharedLinkRuntime> {
    new_shared_runtime_with_identity(session_id, identity()?, identity()?)
}

pub(crate) fn new_shared_runtime_with_identity(
    session_id: String,
    server_instance_id: [u8; 16],
    process_epoch: [u8; 16],
) -> io::Result<SharedLinkRuntime> {
    let mut runtime =
        CanonicalRuntime::with_system_clock(server_instance_id, process_epoch, session_id.clone())
            .map_err(runtime_io)?;
    install_production_stream_storage(&mut runtime, &session_id)?;
    let cleanup = Arc::new(LinkCleanupQueue::default());
    runtime.register_cleanup_service(Arc::new(LinkCleanup(cleanup.clone())));
    Ok(SharedLinkRuntime {
        runtime: Arc::new(Mutex::new(runtime)),
        cleanup,
    })
}

pub(crate) fn install_production_stream_storage(
    runtime: &mut CanonicalRuntime<SystemClock>,
    session_id: &str,
) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let session = (session_id != crate::session::DEFAULT_SESSION_NAME).then_some(session_id);
        let root = crate::session::data_dir_for(session).join("axis-link-blobs");
        let storage = crate::protocol::axis_link_v1::staging::FileStreamStorage::open(root)
            .map_err(|error| {
                io::Error::other(format!("secure stream storage unavailable: {error:?}"))
            })?;
        runtime
            .install_stream_storage(Box::new(storage))
            .map_err(runtime_io)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        // Clipboard/file blob streams remain fail-closed through the runtime's
        // unavailable storage, but ordinary Axis Link startup stays supported.
        let _ = (runtime, session_id);
        Ok(())
    }
}

pub(crate) fn seed_runtime(
    runtime: &SharedLinkRuntime,
    state: &crate::app::state::AppState,
    terminal_runtimes: &crate::terminal::TerminalRuntimeRegistry,
    session_id: &str,
    session_name: &str,
) -> io::Result<(
    Vec<crate::protocol::axis_link_v1::generated::Snapshot>,
    crate::server::link_runtime_state::Generations,
)> {
    let mut runtime = runtime
        .lock()
        .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?;
    let [session_ownership, workspace_ownership, pane_ownership, layout_ownership] = runtime
        .initial_ownership_generations()
        .map_err(runtime_io)?;
    let generations = crate::server::link_runtime_state::Generations {
        session_ownership,
        workspace_ownership,
        pane_ownership,
        layout_ownership,
    };
    let snapshots = crate::server::link_runtime_state::snapshots(
        state,
        terminal_runtimes,
        session_id,
        session_name,
        generations,
        runtime.server_instance_id().map_err(runtime_io)?,
    );
    runtime
        .install_initial_snapshots(snapshots.clone())
        .map_err(runtime_io)?;
    Ok((snapshots, generations))
}

fn read_client_keybindings(
    envelope: generated::Envelope,
    runtime: &mut CanonicalRuntime<SystemClock>,
    attachment_id: [u8; 16],
) -> io::Result<Option<Box<crate::config::LiveKeybindConfig>>> {
    runtime
        .validate_client_envelope(attachment_id, &envelope)
        .map_err(runtime_io)?;
    let Some(envelope::Body::PresentationControl(generated::PresentationControl {
        control: Some(generated::presentation_control::Control::KeybindingConfig(config)),
    })) = envelope.body
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected Axis Link keybinding selection",
        ));
    };
    parse_keybinding_revision(&config.revision)
}

fn parse_keybinding_revision(
    revision: &str,
) -> io::Result<Option<Box<crate::config::LiveKeybindConfig>>> {
    if revision.is_empty() {
        return Ok(None);
    }
    if revision.len() > 4096 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Axis Link keybinding revision exceeds limit",
        ));
    }
    let config = toml::from_str::<crate::config::Config>(revision)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let (keybindings, _) = config
        .live_keybinds_with_diagnostics()
        .map_err(|errors| io::Error::new(io::ErrorKind::InvalidData, errors.join("; ")))?;
    Ok(Some(Box::new(keybindings)))
}

fn handshake_read_envelope(
    connection: &mut LocalConnection,
    should_quit: &AtomicBool,
    deadline: Instant,
) -> io::Result<Option<generated::Envelope>> {
    loop {
        if should_quit.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Axis Link server is stopping",
            ));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Axis Link handshake timed out",
            ));
        }
        match connection.read_envelope() {
            Ok(envelope) => return Ok(envelope),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::park_timeout(HANDSHAKE_IO_PARK_TIMEOUT);
            }
            Err(error) => return Err(error),
        }
    }
}

fn handshake_write_envelope(
    connection: &mut LocalConnection,
    envelope: &generated::Envelope,
    should_quit: &AtomicBool,
    deadline: Instant,
) -> io::Result<()> {
    let frame = encode_frame(envelope)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
    let mut offset = 0;
    while offset < frame.len() {
        if should_quit.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Axis Link server is stopping",
            ));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Axis Link handshake timed out",
            ));
        }
        match connection.write_partial(&frame[offset..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "Axis Link write closed",
                ))
            }
            Ok(written) => offset += written,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::park_timeout(HANDSHAKE_IO_PARK_TIMEOUT);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn handle_client_handshake(
    connection: LocalConnection,
    client_id: u64,
    runtime: SharedLinkRuntime,
    server_event_tx: &mpsc::Sender<ServerEvent>,
    should_quit: &Arc<AtomicBool>,
) -> io::Result<()> {
    handle_client_handshake_with_admission(
        connection,
        client_id,
        runtime,
        server_event_tx,
        should_quit,
        None,
    )
}

pub(crate) fn handle_client_handshake_with_admission(
    connection: LocalConnection,
    client_id: u64,
    runtime: SharedLinkRuntime,
    server_event_tx: &mpsc::Sender<ServerEvent>,
    should_quit: &Arc<AtomicBool>,
    admission: Option<HandshakePermit>,
) -> io::Result<()> {
    connection.set_nonblocking()?;
    handle_client_handshake_until(
        connection,
        client_id,
        runtime,
        server_event_tx,
        should_quit,
        Instant::now() + HANDSHAKE_IO_TIMEOUT,
        admission,
    )
}

fn handle_client_handshake_until(
    mut connection: LocalConnection,
    client_id: u64,
    runtime: SharedLinkRuntime,
    server_event_tx: &mpsc::Sender<ServerEvent>,
    should_quit: &Arc<AtomicBool>,
    handshake_deadline: Instant,
    admission: Option<HandshakePermit>,
) -> io::Result<()> {
    let envelope = handshake_read_envelope(&mut connection, should_quit, handshake_deadline)?
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Axis Link closed during handshake",
            )
        })?;
    info!(client_id, "Axis Link first handshake envelope read");
    let handshake = initial_handshake_from_envelope(envelope).map_err(|error| {
        info!(client_id, error_kind = ?io::ErrorKind::InvalidData, "Axis Link Hello rejected");
        io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
    })?;
    info!(
        client_id,
        role = ?handshake.requested_role(),
        reconnect_present = handshake.reconnect_present(),
        "Axis Link Hello decoded"
    );
    let attachment_id = handshake.attachment_id();
    let server_hello = {
        let mut runtime = runtime
            .lock()
            .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?;
        activate_initial_handshake(
            &mut runtime,
            &handshake,
            connection.verified_principal(),
            &[
                (Domain::Session, 0),
                (Domain::Workspaces, 0),
                (Domain::Tabs, 0),
                (Domain::Panes, 0),
                (Domain::Terminals, 0),
                (Domain::PortCatalog, 0),
            ],
            blank_baseline(1, 80, 24),
            production_limits(),
        )
        .map_err(|error| {
            info!(client_id, reason = ?error, "Axis Link activation rejected");
            io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
        })?
    };
    info!(
        client_id,
        activation = "accepted",
        "Axis Link activation accepted"
    );
    // Runtime activation is the admission boundary; the thread may now outlive the permit.
    drop(admission);
    if let Err(error) = handshake_write_envelope(
        &mut connection,
        &server_hello,
        should_quit,
        handshake_deadline,
    ) {
        let _ = finalize_attachment(
            client_id,
            attachment_id,
            &runtime,
            None,
            server_event_tx,
            ServerEvent::ClientDisconnected { client_id },
        );
        return Err(error);
    }
    let initial = (|| {
        let mut runtime = runtime
            .lock()
            .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?;
        claim_initial_outbound(&mut runtime, attachment_id)
    })();
    if let Err(error) = initial.and_then(|envelopes| {
        write_initial_outbound(&mut connection, envelopes, should_quit, handshake_deadline)
    }) {
        let _ = finalize_attachment(
            client_id,
            attachment_id,
            &runtime,
            None,
            server_event_tx,
            ServerEvent::ClientDisconnected { client_id },
        );
        return Err(error);
    }
    info!(client_id, "Axis Link handshake completed");

    let role = match runtime
        .lock()
        .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))
        .and_then(|runtime| runtime.attachment_role(attachment_id).map_err(runtime_io))
    {
        Ok(role) => role,
        Err(error) => {
            let _ = finalize_attachment(
                client_id,
                attachment_id,
                &runtime,
                None,
                server_event_tx,
                ServerEvent::ClientDisconnected { client_id },
            );
            return Err(error);
        }
    };
    if role == Role::Automation {
        let writer_connection = match connection.try_clone() {
            Ok(connection) => connection,
            Err(error) => {
                let _ = finalize_attachment(
                    client_id,
                    attachment_id,
                    &runtime,
                    None,
                    server_event_tx,
                    ServerEvent::AutomationDisconnected {
                        attachment_id,
                        owner_id: client_id,
                    },
                );
                return Err(error);
            }
        };
        if let Err(error) = connection.set_nonblocking() {
            let _ = finalize_attachment(
                client_id,
                attachment_id,
                &runtime,
                None,
                server_event_tx,
                ServerEvent::AutomationDisconnected {
                    attachment_id,
                    owner_id: client_id,
                },
            );
            return Err(error);
        }
        if let Err(error) = writer_connection.set_nonblocking() {
            let _ = finalize_attachment(
                client_id,
                attachment_id,
                &runtime,
                None,
                server_event_tx,
                ServerEvent::AutomationDisconnected {
                    attachment_id,
                    owner_id: client_id,
                },
            );
            return Err(error);
        }
        let shared = Arc::new(LinkWriterShared {
            runtime: runtime.clone(),
            attachment_id,
            state: Mutex::new(LinkWriterState::default()),
            ready: Condvar::new(),
            #[cfg(test)]
            writer_would_block: AtomicBool::new(false),
            #[cfg(test)]
            writer_exited: AtomicBool::new(false),
        });
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(0);
        if let Err(error) = server_event_tx
            .blocking_send(ServerEvent::AutomationConnected {
                attachment_id,
                owner_id: client_id,
                wake: AutomationWriterWake(shared.clone()),
                ack: ack_tx,
            })
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped"))
        {
            let _ = finalize_attachment(
                client_id,
                attachment_id,
                &runtime,
                Some(&shared),
                server_event_tx,
                ServerEvent::AutomationDisconnected {
                    attachment_id,
                    owner_id: client_id,
                },
            );
            return Err(error);
        }
        if ack_rx.recv_timeout(Duration::from_secs(2)).is_err() {
            let error = io::Error::new(
                io::ErrorKind::TimedOut,
                "Automation owner registration timed out",
            );
            let _ = finalize_attachment(
                client_id,
                attachment_id,
                &runtime,
                Some(&shared),
                server_event_tx,
                ServerEvent::AutomationDisconnected {
                    attachment_id,
                    owner_id: client_id,
                },
            );
            return Err(error);
        }
        let writer_tx = server_event_tx.clone();
        let disconnect_shared = shared.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("axis-link-automation-writer".into())
            .spawn(move || {
                writer_loop(
                    writer_connection,
                    client_id,
                    shared,
                    writer_tx,
                    WriterDisconnect::Automation {
                        attachment_id,
                        owner_id: client_id,
                    },
                )
            })
        {
            let _ = finalize_attachment(
                client_id,
                attachment_id,
                &runtime,
                Some(&disconnect_shared),
                server_event_tx,
                ServerEvent::AutomationDisconnected {
                    attachment_id,
                    owner_id: client_id,
                },
            );
            return Err(error);
        }
        return automation_read_loop(
            connection,
            client_id,
            attachment_id,
            runtime,
            disconnect_shared,
            server_event_tx,
            should_quit,
        );
    }

    let setup = (|| {
        let Some(first_envelope) =
            handshake_read_envelope(&mut connection, should_quit, handshake_deadline)?
        else {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Axis Link closed after activation",
            ));
        };
        let (reconnect_target, keybinding_envelope) =
            if let Some(envelope::Body::ClientControlPlaneResult(result)) =
                first_envelope.body.as_ref()
            {
                let target =
                    crate::protocol::client_control_plane::reconnect_target_from_result(result)
                        .filter(|_| result.error.is_none())
                        .ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidData, "invalid reconnect target")
                        })?;
                runtime
                    .lock()
                    .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?
                    .validate_client_envelope(attachment_id, &first_envelope)
                    .map_err(runtime_io)?;
                let keybindings =
                    handshake_read_envelope(&mut connection, should_quit, handshake_deadline)?
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                "Axis Link closed before keybinding selection",
                            )
                        })?;
                (Some(target), keybindings)
            } else {
                (None, first_envelope)
            };
        let mut runtime = runtime
            .lock()
            .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?;
        let render_encoding = runtime
            .attachment_presentation_encoding(attachment_id)
            .map_err(runtime_io)?;
        let keybindings =
            read_client_keybindings(keybinding_envelope, &mut runtime, attachment_id)?;
        Ok((render_encoding, keybindings, reconnect_target))
    })();
    let (render_encoding, keybindings, reconnect_target) = match setup {
        Ok(setup) => setup,
        Err(error) => {
            let _ = finalize_attachment(
                client_id,
                attachment_id,
                &runtime,
                None,
                server_event_tx,
                ServerEvent::ClientDisconnected { client_id },
            );
            return Err(error);
        }
    };

    let writer_connection = match connection.try_clone() {
        Ok(connection) => connection,
        Err(error) => {
            let _ = finalize_attachment(
                client_id,
                attachment_id,
                &runtime,
                None,
                server_event_tx,
                ServerEvent::ClientDisconnected { client_id },
            );
            return Err(error);
        }
    };
    if let Err(error) = connection.set_nonblocking() {
        let _ = finalize_attachment(
            client_id,
            attachment_id,
            &runtime,
            None,
            server_event_tx,
            ServerEvent::ClientDisconnected { client_id },
        );
        return Err(error);
    }
    if let Err(error) = writer_connection.set_nonblocking() {
        let _ = finalize_attachment(
            client_id,
            attachment_id,
            &runtime,
            None,
            server_event_tx,
            ServerEvent::ClientDisconnected { client_id },
        );
        return Err(error);
    }
    let shared = Arc::new(LinkWriterShared {
        runtime: runtime.clone(),
        attachment_id,
        state: Mutex::new(LinkWriterState::default()),
        ready: Condvar::new(),
        #[cfg(test)]
        writer_would_block: AtomicBool::new(false),
        #[cfg(test)]
        writer_exited: AtomicBool::new(false),
    });
    let writer = ClientWriter {
        control: ClientControlWriter {
            target: ClientControlTarget::Link(shared.clone()),
        },
        render: ClientRenderWriter {
            target: ClientRenderTarget::Link(shared.clone()),
        },
    };
    let writer_tx = server_event_tx.clone();
    let disconnect_shared = shared.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("axis-link-client-writer".into())
        .spawn(move || {
            writer_loop(
                writer_connection,
                client_id,
                shared,
                writer_tx,
                WriterDisconnect::Client { client_id },
            )
        })
    {
        let _ = finalize_attachment(
            client_id,
            attachment_id,
            &runtime,
            Some(&disconnect_shared),
            server_event_tx,
            ServerEvent::ClientDisconnected { client_id },
        );
        return Err(error);
    }

    let connected = match render_encoding {
        PresentationEncoding::SemanticCells => crate::protocol::RenderEncoding::SemanticFrame,
        PresentationEncoding::AnsiBytes => crate::protocol::RenderEncoding::TerminalAnsi,
        PresentationEncoding::Unspecified => {
            let error = io::Error::new(
                io::ErrorKind::InvalidData,
                "unspecified Link presentation encoding",
            );
            let _ = finalize_attachment(
                client_id,
                attachment_id,
                &runtime,
                Some(&disconnect_shared),
                server_event_tx,
                ServerEvent::ClientDisconnected { client_id },
            );
            return Err(error);
        }
    };
    if let Err(error) = server_event_tx
        .blocking_send(ServerEvent::ClientConnected {
            client_id,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: connected,
            keybindings,
            direct_attach_requested: role != Role::FullApp,
            provisional_reconnect: reconnect_target.is_some(),
            writer,
        })
        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped"))
    {
        let _ = finalize_attachment(
            client_id,
            attachment_id,
            &runtime,
            Some(&disconnect_shared),
            server_event_tx,
            ServerEvent::ClientDisconnected { client_id },
        );
        return Err(error);
    }

    if let Some(target) = reconnect_target {
        if let Err(error) = server_event_tx
            .blocking_send(ServerEvent::ClientReconnectArrived { client_id, target })
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped"))
        {
            let _ = finalize_attachment(
                client_id,
                attachment_id,
                &runtime,
                Some(&disconnect_shared),
                server_event_tx,
                ServerEvent::ClientDisconnected { client_id },
            );
            return Err(error);
        }
    }

    read_loop(
        connection,
        client_id,
        attachment_id,
        runtime,
        disconnect_shared,
        server_event_tx,
        should_quit,
    )
}

fn automation_read_loop(
    mut connection: LocalConnection,
    client_id: u64,
    attachment_id: [u8; 16],
    runtime: SharedLinkRuntime,
    writer_shared: Arc<LinkWriterShared>,
    server_event_tx: &mpsc::Sender<ServerEvent>,
    should_quit: &Arc<AtomicBool>,
) -> io::Result<()> {
    let result = (|| {
        while !should_quit.load(Ordering::Acquire) {
            let envelope = match connection.read_envelope() {
                Ok(Some(envelope)) => envelope,
                Ok(None) => break,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::park_timeout(Duration::from_millis(1));
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            let mut detach = false;
            let mut stream_dispatch = None;
            {
                let mut runtime = runtime
                    .lock()
                    .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?;
                runtime
                    .validate_client_envelope(attachment_id, &envelope)
                    .map_err(runtime_io)?;
                match envelope.body {
                    Some(envelope::Body::Ping(ping)) => runtime
                        .publish_outbound_body(
                            attachment_id,
                            envelope::Body::Pong(generated::Pong { token: ping.token }),
                        )
                        .map_err(runtime_io)?,
                    Some(envelope::Body::Pong(_)) => {}
                    Some(envelope::Body::Request(request)) => {
                        runtime.handle_request(attachment_id, request);
                    }
                    Some(envelope::Body::Cancel(cancel)) => {
                        runtime.cancel_request(attachment_id, cancel.request_id);
                    }
                    Some(envelope::Body::Subscribe(subscribe)) => {
                        let domain = Domain::try_from(subscribe.domain).map_err(|_| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                "invalid subscription domain",
                            )
                        })?;
                        runtime
                            .subscribe_state(attachment_id, domain)
                            .map_err(runtime_io)?;
                        if subscribe.after_revision != 0 {
                            runtime
                                .resume_state(attachment_id, domain, subscribe.after_revision)
                                .map_err(runtime_io)?;
                        }
                    }
                    Some(
                        body @ (envelope::Body::StreamOpen(_)
                        | envelope::Body::StreamAccept(_)
                        | envelope::Body::StreamData(_)
                        | envelope::Body::StreamCredit(_)
                        | envelope::Body::StreamHalfClose(_)
                        | envelope::Body::StreamFinish(_)
                        | envelope::Body::StreamComplete(_)
                        | envelope::Body::StreamAbort(_)),
                    ) => {
                        stream_dispatch = Some(
                            runtime
                                .stream_message(
                                    attachment_id,
                                    crate::protocol::axis_link_v1::stream::StreamPeer::Remote,
                                    stream_message_from_body(body),
                                )
                                .map_err(runtime_io)?,
                        );
                    }
                    Some(envelope::Body::DrainReady(ready)) if ready.ready => {}
                    Some(envelope::Body::Detach(_)) | Some(envelope::Body::Close(_)) => {
                        detach = true
                    }
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "unsupported Automation Axis Link message",
                        ));
                    }
                }
            }
            writer_shared.wake();
            if let Some(dispatch) = stream_dispatch {
                emit_stream_event(ServerStreamEvent {
                    client_id,
                    attachment_id,
                    dispatch,
                })?;
            }
            if detach {
                break;
            }
        }
        Ok(())
    })();
    let cleanup = finalize_attachment(
        client_id,
        attachment_id,
        &runtime,
        Some(&writer_shared),
        server_event_tx,
        ServerEvent::AutomationDisconnected {
            attachment_id,
            owner_id: client_id,
        },
    );
    result.or(cleanup)
}

fn read_loop(
    mut connection: LocalConnection,
    client_id: u64,
    attachment_id: [u8; 16],
    runtime: SharedLinkRuntime,
    writer_shared: Arc<LinkWriterShared>,
    server_event_tx: &mpsc::Sender<ServerEvent>,
    should_quit: &Arc<AtomicBool>,
) -> io::Result<()> {
    let result = (|| {
        while !should_quit.load(Ordering::Acquire) {
            let envelope = match connection.read_envelope() {
                Ok(Some(envelope)) => envelope,
                Ok(None) => break,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::park_timeout(Duration::from_millis(1));
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            let mut stream_dispatch = None;
            let mut control_plane_event = None;
            let mut server_event = None;
            let mut detach = false;
            let dispatch = {
                let mut runtime = runtime
                    .lock()
                    .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?;
                runtime
                    .validate_client_envelope(attachment_id, &envelope)
                    .map_err(runtime_io)?;
                match envelope.body {
                    Some(envelope::Body::InputBatch(batch)) => {
                        let dispatch = runtime.dispatch_input_batch(attachment_id, batch);
                        if let Err(error) = &dispatch {
                            tracing::debug!(?error, "FullApp Axis Link input batch rejected");
                        }
                        Some(dispatch.map_err(runtime_io)?)
                    }
                    Some(envelope::Body::ClientEffectResult(result)) => {
                        runtime.complete_client_effect(attachment_id, result);
                        writer_shared.wake();
                        None
                    }
                    Some(envelope::Body::ClientControlPlaneResult(result)) => {
                        if result.client_id == 0
                            || result.epoch == 0
                            || result.request_id == 0
                            || result
                                .error
                                .as_ref()
                                .is_some_and(|error| error.len() > 1024)
                        {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "invalid client control-plane result",
                            ));
                        }
                        if result.request_id
                            == crate::protocol::client_control_plane::RECONNECT_REQUEST_ID
                        {
                            let target = crate::protocol::client_control_plane::reconnect_target_from_result(&result)
                                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid reconnect result"))?;
                            server_event = Some(ServerEvent::ClientReconnectResult {
                                client_id,
                                claimed_client_id: result.client_id,
                                epoch: result.epoch,
                                target,
                                error: result.error,
                            });
                        } else {
                            let catalog = result
                                .catalog
                                .map(crate::protocol::client_control_plane::catalog_from_link)
                                .transpose()
                                .map_err(|error| {
                                    io::Error::new(io::ErrorKind::InvalidData, error)
                                })?;
                            let reconnect = result
                                .reconnect_session
                                .map(crate::protocol::client_control_plane::session_ref_from_link)
                                .transpose()
                                .map_err(|error| {
                                    io::Error::new(io::ErrorKind::InvalidData, error)
                                })?;
                            control_plane_event = Some(ServerEvent::ClientControlPlaneResult {
                                client_id,
                                claimed_client_id: result.client_id,
                                epoch: result.epoch,
                                request_id: result.request_id,
                                catalog,
                                reconnect,
                                error: result.error,
                            });
                        }
                        None
                    }
                    Some(envelope::Body::PresentationControl(control)) => {
                        let dispatch =
                            runtime.dispatch_presentation_control(attachment_id, control);
                        if let Err(error) = &dispatch {
                            tracing::debug!(
                                ?error,
                                "FullApp Axis Link presentation control rejected"
                            );
                        }
                        Some(dispatch.map_err(runtime_io)?)
                    }
                    Some(envelope::Body::DrainReady(ready)) => {
                        if !ready.ready {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "client rejected reconnect drain",
                            ));
                        }
                        writer_shared.record_drain_ready();
                        server_event = Some(ServerEvent::ClientDrainReady { client_id, ready });
                        None
                    }
                    Some(envelope::Body::Detach(_)) => {
                        server_event = Some(ServerEvent::ClientDetach { client_id });
                        detach = true;
                        None
                    }
                    Some(envelope::Body::Ping(ping)) => {
                        runtime
                            .publish_outbound_body(
                                attachment_id,
                                envelope::Body::Pong(generated::Pong { token: ping.token }),
                            )
                            .map_err(runtime_io)?;
                        None
                    }
                    Some(
                        body @ (envelope::Body::StreamOpen(_)
                        | envelope::Body::StreamAccept(_)
                        | envelope::Body::StreamData(_)
                        | envelope::Body::StreamCredit(_)
                        | envelope::Body::StreamHalfClose(_)
                        | envelope::Body::StreamFinish(_)
                        | envelope::Body::StreamComplete(_)
                        | envelope::Body::StreamAbort(_)),
                    ) => {
                        let stream = runtime.stream_message(
                            attachment_id,
                            crate::protocol::axis_link_v1::stream::StreamPeer::Remote,
                            stream_message_from_body(body),
                        );
                        if let Err(error) = &stream {
                            tracing::debug!(?error, "FullApp Axis Link stream message rejected");
                        }
                        stream_dispatch = Some(stream.map_err(runtime_io)?);
                        None
                    }
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "unsupported live TUI Axis Link message",
                        ));
                    }
                }
            };
            if let Some(event) = control_plane_event {
                server_event_tx.blocking_send(event).map_err(|_| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped")
                })?;
            }
            if let Some(event) = server_event {
                let _ = server_event_tx.blocking_send(event);
            }
            if detach {
                break;
            }
            if let Some(dispatch) = dispatch {
                emit_terminal_dispatch(client_id, dispatch, server_event_tx)?;
            }
            if let Some(dispatch) = stream_dispatch {
                emit_stream_event(ServerStreamEvent {
                    client_id,
                    attachment_id,
                    dispatch,
                })?;
            }
        }
        Ok(())
    })();
    let cleanup = finalize_attachment(
        client_id,
        attachment_id,
        &runtime,
        Some(&writer_shared),
        server_event_tx,
        ServerEvent::ClientDisconnected { client_id },
    );
    result.or(cleanup)
}

fn finalize_attachment(
    client_id: u64,
    attachment_id: [u8; 16],
    runtime: &SharedLinkRuntime,
    writer_shared: Option<&LinkWriterShared>,
    server_event_tx: &mpsc::Sender<ServerEvent>,
    disconnected: ServerEvent,
) -> io::Result<()> {
    let cleanup = cleanup_attachment(client_id, attachment_id, runtime, server_event_tx);
    if let Some(writer_shared) = writer_shared {
        writer_shared.wake();
        writer_shared.stop();
    }
    let disconnected = server_event_tx
        .blocking_send(disconnected)
        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped"));
    cleanup.or(disconnected)
}

pub(crate) fn cleanup_attachment(
    client_id: u64,
    attachment_id: [u8; 16],
    runtime: &SharedLinkRuntime,
    server_event_tx: &mpsc::Sender<ServerEvent>,
) -> io::Result<()> {
    let dispatches = {
        let mut runtime = runtime
            .lock()
            .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?;
        let dispatches = runtime
            .abort_attachment_streams(attachment_id)
            .unwrap_or_default();
        runtime.disconnect(attachment_id);
        dispatches
    };
    let mut result = server_event_tx
        .blocking_send(ServerEvent::LinkOutboundReadyAfterCleanup)
        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped"));
    for dispatch in dispatches {
        if let Err(error) = emit_stream_event(ServerStreamEvent {
            client_id,
            attachment_id,
            dispatch,
        }) {
            if result.is_ok() {
                result = Err(error);
            }
        }
    }
    result
}

fn stream_message_from_body(
    body: envelope::Body,
) -> crate::protocol::axis_link_v1::stream::StreamMessage {
    use crate::protocol::axis_link_v1::stream::StreamMessage;
    match body {
        envelope::Body::StreamOpen(value) => StreamMessage::Open(value),
        envelope::Body::StreamAccept(value) => StreamMessage::Accept(value),
        envelope::Body::StreamData(value) => StreamMessage::Data(value),
        envelope::Body::StreamCredit(value) => StreamMessage::Credit(value),
        envelope::Body::StreamHalfClose(value) => StreamMessage::HalfClose(value),
        envelope::Body::StreamFinish(value) => StreamMessage::Finish(value),
        envelope::Body::StreamComplete(value) => StreamMessage::Complete(value),
        envelope::Body::StreamAbort(value) => StreamMessage::Abort(value),
        _ => unreachable!("caller admits only canonical stream messages"),
    }
}

fn claim_initial_outbound(
    runtime: &mut CanonicalRuntime<SystemClock>,
    attachment_id: [u8; 16],
) -> io::Result<Vec<generated::Envelope>> {
    if runtime.attachment_role(attachment_id).map_err(runtime_io)? == Role::FullApp {
        // Use the canonical claim transition so a released focused target
        // advances its ownership generation instead of replaying the snapshot
        // generation and failing the attachment handshake.
        runtime
            .claim_focused_target_if_available(attachment_id)
            .map_err(runtime_io)?;
    }
    let mut envelopes: Vec<generated::Envelope> =
        Vec::with_capacity(crate::protocol::axis_link_v1::core::MAX_RELIABLE_MESSAGES);
    while envelopes.len() < crate::protocol::axis_link_v1::core::MAX_RELIABLE_MESSAGES {
        let Some(bytes) = runtime.writer_dequeue(attachment_id) else {
            envelopes.sort_by_key(|envelope| envelope.message_id);
            return Ok(envelopes);
        };
        envelopes.push(decode_queued_envelope(&bytes)?);
    }
    if runtime.writer_dequeue(attachment_id).is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "initial outbound queue exceeds limit",
        ));
    }
    envelopes.sort_by_key(|envelope| envelope.message_id);
    Ok(envelopes)
}

fn write_initial_outbound(
    connection: &mut LocalConnection,
    envelopes: Vec<generated::Envelope>,
    should_quit: &AtomicBool,
    deadline: Instant,
) -> io::Result<()> {
    for envelope in envelopes {
        handshake_write_envelope(connection, &envelope, should_quit, deadline)?;
    }
    Ok(())
}

fn decode_queued_envelope(bytes: &[u8]) -> io::Result<generated::Envelope> {
    generated::Envelope::decode(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid queued envelope"))
}

pub(crate) fn emit_terminal_dispatch(
    client_id: u64,
    dispatch: TerminalDispatch,
    server_event_tx: &mpsc::Sender<ServerEvent>,
) -> io::Result<()> {
    match dispatch {
        TerminalDispatch::Input { events, .. } => {
            let mut remaining = Vec::new();
            for event in events {
                if let Some(input_event::Event::Resize(resize)) = event.event.as_ref() {
                    let dimensions = resize.dimensions.as_ref().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "resize has no dimensions")
                    })?;
                    server_event_tx
                        .blocking_send(ServerEvent::ClientResize {
                            client_id,
                            cols: dimensions.columns.min(u16::MAX as u32) as u16,
                            rows: dimensions.rows.min(u16::MAX as u32) as u16,
                            cell_width_px: dimensions
                                .pixel_width
                                .checked_div(dimensions.columns)
                                .unwrap_or(0),
                            cell_height_px: dimensions
                                .pixel_height
                                .checked_div(dimensions.rows)
                                .unwrap_or(0),
                        })
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped")
                        })?;
                } else {
                    remaining.push(event);
                }
            }
            if !remaining.is_empty() {
                server_event_tx
                    .blocking_send(ServerEvent::ClientLinkInputEvents {
                        client_id,
                        events: remaining,
                    })
                    .map_err(|_| {
                        io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped")
                    })?;
            }
        }
        TerminalDispatch::Attach {
            pane_id,
            ownership_generation: _,
        } => server_event_tx
            .blocking_send(ServerEvent::ClientControlTerminal {
                client_id,
                target: pane_id,
                takeover: false,
            })
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped"))?,
        TerminalDispatch::Observe {
            pane_id,
            dimensions,
        } => {
            let cols = u16::try_from(dimensions.columns).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "observer columns exceed u16")
            })?;
            let rows = u16::try_from(dimensions.rows).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "observer rows exceed u16")
            })?;
            server_event_tx
                .blocking_send(ServerEvent::ClientObserveTerminalWithDimensions {
                    client_id,
                    target: pane_id,
                    cols,
                    rows,
                    cell_width_px: dimensions
                        .pixel_width
                        .checked_div(dimensions.columns)
                        .unwrap_or(0),
                    cell_height_px: dimensions
                        .pixel_height
                        .checked_div(dimensions.rows)
                        .unwrap_or(0),
                })
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped"))?
        }
        TerminalDispatch::Takeover {
            pane_id,
            ownership_generation: _,
        } => server_event_tx
            .blocking_send(ServerEvent::ClientControlTerminal {
                client_id,
                target: pane_id,
                takeover: true,
            })
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped"))?,
        TerminalDispatch::ScrollAttach {
            pane_id,
            attached,
            ownership_generation,
        } => server_event_tx
            .blocking_send(ServerEvent::ClientScrollAttach {
                client_id,
                pane_id,
                attached,
                ownership_generation,
            })
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "headless server stopped"))?,
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum WriterDisconnect {
    Client {
        client_id: u64,
    },
    Automation {
        attachment_id: [u8; 16],
        owner_id: u64,
    },
}

impl WriterDisconnect {
    fn event(self) -> ServerEvent {
        match self {
            Self::Client { client_id } => ServerEvent::ClientDisconnected { client_id },
            Self::Automation {
                attachment_id,
                owner_id,
            } => ServerEvent::AutomationDisconnected {
                attachment_id,
                owner_id,
            },
        }
    }
}

fn finalize_writer_disconnect(
    client_id: u64,
    shared: &LinkWriterShared,
    server_event_tx: &mpsc::Sender<ServerEvent>,
    disconnect: WriterDisconnect,
) {
    let _ = finalize_attachment(
        client_id,
        shared.attachment_id,
        &shared.runtime,
        Some(shared),
        server_event_tx,
        disconnect.event(),
    );
}

#[cfg(test)]
pub(crate) fn finalize_automation_writer_failure_for_test(
    client_id: u64,
    wake: &AutomationWriterWake,
    server_event_tx: &mpsc::Sender<ServerEvent>,
) {
    finalize_writer_disconnect(
        client_id,
        &wake.0,
        server_event_tx,
        WriterDisconnect::Automation {
            attachment_id: wake.0.attachment_id,
            owner_id: client_id,
        },
    );
}

#[cfg(test)]
struct WriterExit(Arc<LinkWriterShared>);

#[cfg(test)]
impl Drop for WriterExit {
    fn drop(&mut self) {
        self.0.writer_exited.store(true, Ordering::Release);
    }
}

fn writer_loop(
    mut connection: LocalConnection,
    client_id: u64,
    shared: Arc<LinkWriterShared>,
    server_event_tx: mpsc::Sender<ServerEvent>,
    disconnect: WriterDisconnect,
) {
    #[cfg(test)]
    let _exit = WriterExit(shared.clone());
    while shared.wait() {
        loop {
            let bytes = {
                let Ok(mut runtime) = shared.runtime.lock() else {
                    finalize_writer_disconnect(client_id, &shared, &server_event_tx, disconnect);
                    return;
                };
                runtime.writer_dequeue(shared.attachment_id)
            };
            let Some(bytes) = bytes else {
                if shared.acknowledge_response_drain() {
                    let _ = server_event_tx.blocking_send(ServerEvent::ResponseDrained);
                }
                break;
            };
            let envelope = match decode_queued_envelope(&bytes) {
                Ok(envelope) => envelope,
                Err(_) => {
                    finalize_writer_disconnect(client_id, &shared, &server_event_tx, disconnect);
                    return;
                }
            };
            let frame = match encode_frame(&envelope) {
                Ok(frame) => frame,
                Err(_) => {
                    finalize_writer_disconnect(client_id, &shared, &server_event_tx, disconnect);
                    return;
                }
            };
            let mut offset = 0;
            while offset < frame.len() {
                if shared.stopped() {
                    return;
                }
                match connection.write_partial(&frame[offset..]) {
                    Ok(0) => {
                        finalize_writer_disconnect(
                            client_id,
                            &shared,
                            &server_event_tx,
                            disconnect,
                        );
                        return;
                    }
                    Ok(written) => offset += written,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        #[cfg(test)]
                        shared.writer_would_block.store(true, Ordering::Release);
                        std::thread::park_timeout(Duration::from_millis(1));
                    }
                    Err(_) => {
                        finalize_writer_disconnect(
                            client_id,
                            &shared,
                            &server_event_tx,
                            disconnect,
                        );
                        return;
                    }
                }
            }
            if matches!(
                envelope.body,
                Some(
                    envelope::Body::PresentationBaseline(_) | envelope::Body::PresentationFrame(_)
                )
            ) {
                let _ =
                    server_event_tx.blocking_send(ServerEvent::ClientWriterDrained { client_id });
            }
        }
    }
    debug!(client_id, "Axis Link writer stopped");
}

fn blank_baseline(sequence: u64, cols: u16, rows: u16) -> PresentationBaseline {
    PresentationBaseline {
        sequence,
        dimensions: Some(generated::Dimensions {
            columns: u32::from(cols),
            rows: u32::from(rows),
            pixel_width: 0,
            pixel_height: 0,
        }),
        encoding: PresentationEncoding::AnsiBytes as i32,
        graphics: Vec::new(),
        content: Some(presentation_baseline::Content::Ansi(
            b"\x1b[2J\x1b[H".to_vec(),
        )),
    }
}

fn runtime_io(error: RuntimeError) -> io::Error {
    let kind = if error == RuntimeError::PermissionDenied {
        io::ErrorKind::PermissionDenied
    } else {
        io::ErrorKind::InvalidData
    };
    io::Error::new(kind, format!("Axis Link runtime error: {error:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_runtime_initialization_fails_closed_when_entropy_fails_or_is_zero() {
        let error = match new_shared_runtime_with_identity_source("entropy-failure".into(), || {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "injected entropy failure",
            ))
        }) {
            Ok(_) => panic!("runtime accepted missing entropy"),
            Err(error) => error,
        };
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(new_shared_runtime_with_identity("zero".into(), [0; 16], [1; 16]).is_err());
        assert!(new_shared_runtime_with_identity("zero".into(), [1; 16], [0; 16]).is_err());
    }

    #[test]
    fn production_cleanup_does_not_ack_before_owner_effect() {
        use crate::protocol::axis_link_v1::runtime::RuntimeCleanupService as _;

        let cleanup = LinkCleanup(Arc::new(LinkCleanupQueue::default()));
        assert_eq!(
            cleanup.abort_stream([1; 16], 7),
            Err(crate::protocol::axis_link_v1::attachment::LifecycleError::Unavailable)
        );
    }

    #[test]
    fn canonical_stream_data_and_half_close_have_bounded_typed_handoff() {
        use crate::protocol::axis_link_v1::stream::{StreamEffect, StreamMessage};
        while try_take_stream_event().is_some() {}
        assert!(matches!(
            stream_message_from_body(envelope::Body::StreamData(generated::StreamData {
                stream_id: 4,
                offset: 7,
                data: b"x".to_vec(),
            })),
            StreamMessage::Data(generated::StreamData {
                stream_id: 4,
                offset: 7,
                ..
            })
        ));
        assert!(matches!(
            stream_message_from_body(envelope::Body::StreamHalfClose(
                generated::StreamHalfClose {
                    stream_id: 4,
                    direction: generated::HalfCloseDirection::SenderToReceiver as i32,
                }
            )),
            StreamMessage::HalfClose(generated::StreamHalfClose { stream_id: 4, .. })
        ));
        emit_stream_event(ServerStreamEvent {
            client_id: 8,
            attachment_id: [9; 16],
            dispatch: StreamDispatch {
                effect: StreamEffect::None,
                outbound_queued: 0,
                finalized: None,
                port: None,
            },
        })
        .unwrap();
        let event = try_take_stream_event().unwrap();
        assert_eq!((event.client_id, event.attachment_id), (8, [9; 16]));
        assert_eq!(event.dispatch.effect, StreamEffect::None);
    }

    #[test]
    fn keybinding_selection_preserves_server_mode_and_prefers_local_prefix() {
        assert!(parse_keybinding_revision("").unwrap().is_none());
        let local =
            parse_keybinding_revision("[keys]\nprefix = \"ctrl+a\"\nnew_tab = \"prefix+n\"\n")
                .unwrap()
                .unwrap();
        assert_eq!(crate::config::format_key_combo(local.prefix), "ctrl+a");
        assert!(local
            .keybinds
            .new_tab
            .matches_prefix(&crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char('n'),
                crossterm::event::KeyModifiers::empty(),
            )));
    }

    #[test]
    fn keybinding_selection_rejects_malformed_and_oversized_revisions() {
        assert_eq!(
            parse_keybinding_revision("[keys\nprefix = nope")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            parse_keybinding_revision(&"x".repeat(4097))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn reconnect_drain_wait_has_explicit_timeout_and_write_failure() {
        let shared = LinkWriterShared {
            runtime: new_shared_runtime("wait-test".into()).unwrap(),
            attachment_id: [1; 16],
            state: Mutex::new(LinkWriterState {
                drain: DrainStatus::Waiting,
                ..Default::default()
            }),
            ready: Condvar::new(),
            writer_would_block: AtomicBool::new(false),
            writer_exited: AtomicBool::new(false),
        };
        assert_eq!(
            shared.wait_for_drain(Duration::ZERO),
            ReconnectDrainOutcome::TimedOut
        );
        shared.stop();
        assert_eq!(
            shared.wait_for_drain(Duration::ZERO),
            ReconnectDrainOutcome::WriteFailed
        );
    }

    #[test]
    fn blank_live_baseline_is_ansi_and_bounded() {
        let baseline = blank_baseline(1, 80, 24);
        assert_eq!(baseline.encoding, PresentationEncoding::AnsiBytes as i32);
        assert!(baseline.encoded_len() < crate::protocol::axis_link_v1::core::MAX_FRAME_BYTES);
    }

    #[test]
    fn queued_envelope_decode_failure_is_fatal() {
        assert_eq!(
            decode_queued_envelope(b"not a protobuf")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn link_server_silent_handshake_does_not_hold_runtime_lock() {
        let path = std::env::temp_dir().join(format!(
            "axis-link-silent-handshake-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let endpoint =
            crate::protocol::axis_link_v1::carrier::LocalEndpoint::bind_at(path.clone()).unwrap();
        let runtime = new_shared_runtime("silent-handshake-test".into()).unwrap();
        let (event_tx, _event_rx) = mpsc::channel(8);
        let (result_tx, result_rx) = std::sync::mpsc::sync_channel(2);
        let should_quit = Arc::new(AtomicBool::new(false));
        let server_runtime = runtime.clone();
        let server_quit = should_quit.clone();
        let server = std::thread::spawn(move || {
            let connection = endpoint.accept().unwrap();
            connection.set_nonblocking().unwrap();
            result_tx
                .send(handle_client_handshake_until(
                    connection,
                    1,
                    server_runtime.clone(),
                    &event_tx,
                    &server_quit,
                    Instant::now() + Duration::from_millis(25),
                    None,
                ))
                .unwrap();
            let connection = endpoint.accept().unwrap();
            result_tx
                .send(handle_client_handshake(
                    connection,
                    2,
                    server_runtime,
                    &event_tx,
                    &server_quit,
                ))
                .unwrap();
        });

        let client = LocalConnection::connect_at(&path).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        assert!(
            runtime.runtime.try_lock().is_ok(),
            "silent handshake must not hold the runtime lock"
        );
        assert_eq!(
            result_rx
                .recv_timeout(Duration::from_secs(1))
                .expect("silent handler must exit on its deadline")
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        drop(client);

        let client = LocalConnection::connect_at(&path).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        should_quit.store(true, Ordering::Release);
        assert_eq!(
            result_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("server shutdown must stop a silent handshake promptly")
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
        drop(client);
        server.join().unwrap();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn link_server_writer_and_reader_stop_after_removal() {
        use crate::protocol::axis_link_v1::client_runtime::ClientLinkRuntime;

        let path = std::env::temp_dir().join(format!(
            "axis-link-server-writer-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let endpoint =
            crate::protocol::axis_link_v1::carrier::LocalEndpoint::bind_at(path.clone()).unwrap();
        let runtime = new_shared_runtime("server-writer-test".into()).unwrap();
        let (event_tx, mut event_rx) = mpsc::channel(8);
        let should_quit = Arc::new(AtomicBool::new(false));
        let server_runtime = runtime.clone();
        let server_quit = should_quit.clone();
        let server_event_tx = event_tx.clone();
        let server = std::thread::spawn(move || {
            handle_client_handshake(
                endpoint.accept().unwrap(),
                1,
                server_runtime,
                &server_event_tx,
                &server_quit,
            )
            .unwrap();
        });

        let attachment_id = [71; 16];
        let mut client = ClientLinkRuntime::new(
            attachment_id,
            attachment_id,
            Role::Automation,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        let mut connection = LocalConnection::connect_at(&path).unwrap();
        connection
            .write_envelope(&client.hello_envelope(None))
            .unwrap();
        client
            .accept_server_envelope(connection.read_envelope().unwrap().unwrap())
            .unwrap();
        let ServerEvent::AutomationConnected { wake, ack, .. } = event_rx.blocking_recv().unwrap()
        else {
            panic!("expected Automation writer registration");
        };
        ack.send(()).unwrap();

        runtime
            .lock()
            .unwrap()
            .publish_presentation_frame(
                attachment_id,
                generated::PresentationFrame {
                    sequence: 2,
                    baseline_sequence: 1,
                    dimensions: Some(generated::Dimensions {
                        columns: 80,
                        rows: 24,
                        pixel_width: 0,
                        pixel_height: 0,
                    }),
                    encoding: PresentationEncoding::AnsiBytes as i32,
                    graphics: Vec::new(),
                    content: Some(generated::presentation_frame::Content::Ansi(vec![
                        b'x';
                        768 * 1024
                    ])),
                },
            )
            .unwrap();
        wake.wake();

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !wake.0.writer_would_block.load(Ordering::Acquire)
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            wake.0.writer_would_block.load(Ordering::Acquire),
            "non-reading peer must backpressure the server writer"
        );

        finalize_attachment(
            1,
            attachment_id,
            &runtime,
            Some(&wake.0),
            &event_tx,
            ServerEvent::AutomationDisconnected {
                attachment_id,
                owner_id: 1,
            },
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !wake.0.writer_exited.load(Ordering::Acquire) && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            wake.0.writer_exited.load(Ordering::Acquire),
            "removal must release the saturated server writer"
        );
        assert!(runtime
            .lock()
            .unwrap()
            .attachment_role(attachment_id)
            .is_err());

        should_quit.store(true, Ordering::Release);
        server.join().unwrap();
        drop(connection);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn link_client_reconnect_cleanup_full_app_eof_finalizes_attachment() {
        use crate::protocol::axis_link_v1::client_runtime::ClientLinkRuntime;
        use crate::protocol::axis_link_v1::generated::{
            input_event, snapshot, RawInput, ResizeEvent,
        };

        let path = std::env::temp_dir().join(format!(
            "axis-link-live-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let endpoint =
            crate::protocol::axis_link_v1::carrier::LocalEndpoint::bind_at(path.clone()).unwrap();
        let session = format!("live-test-{}", std::process::id());
        let runtime = new_shared_runtime(session.clone()).unwrap();
        let mut state = crate::app::state::AppState::test_new();
        state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 120, 40);
        state
            .workspaces
            .push(crate::workspace::Workspace::test_new("first"));
        state
            .workspaces
            .push(crate::workspace::Workspace::test_new("second"));
        state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
        state.workspaces[1].test_split(ratatui::layout::Direction::Horizontal);
        state.active = Some(0);
        state.ensure_test_terminals();
        let mut terminal_runtimes = crate::terminal::TerminalRuntimeRegistry::new();
        for workspace in &state.workspaces {
            for tab in &workspace.tabs {
                for pane in tab.layout.panes(state.view.terminal_area) {
                    terminal_runtimes.insert(
                        tab.terminal_id(pane.id).unwrap().clone(),
                        crate::terminal::TerminalRuntime::test_with_screen_bytes(
                            pane.rect.width,
                            pane.rect.height,
                            b"axis",
                        ),
                    );
                }
            }
        }
        seed_runtime(&runtime, &state, &terminal_runtimes, &session, &session).unwrap();
        let (input_workspace, input_target, input_generation) = runtime
            .lock()
            .unwrap()
            .focused_input_target()
            .unwrap()
            .unwrap();
        {
            let runtime = runtime.lock().unwrap();
            for domain in [
                Domain::Session,
                Domain::Workspaces,
                Domain::Tabs,
                Domain::Panes,
                Domain::Terminals,
            ] {
                let snapshot = runtime.snapshot(domain).unwrap();
                assert_eq!(snapshot.revision, 1);
                assert!(snapshot.complete);
            }
            let snapshot::Value::Workspaces(workspaces) =
                runtime.snapshot(Domain::Workspaces).unwrap().value.unwrap()
            else {
                panic!()
            };
            let snapshot::Value::Tabs(tabs) =
                runtime.snapshot(Domain::Tabs).unwrap().value.unwrap()
            else {
                panic!()
            };
            let snapshot::Value::Panes(panes) =
                runtime.snapshot(Domain::Panes).unwrap().value.unwrap()
            else {
                panic!()
            };
            assert_eq!(workspaces.workspaces.len(), 2);
            assert_eq!(tabs.tabs.len(), 2);
            assert_eq!(panes.panes.len(), 4);
            assert!(!panes.panes.iter().any(|pane| pane.pane_id == "missing:p1"));
        }
        let (event_tx, mut event_rx) = mpsc::channel(16);
        let should_quit = Arc::new(AtomicBool::new(false));
        let server_runtime = runtime.clone();
        let server_quit = should_quit.clone();
        let server = std::thread::spawn(move || {
            for client_id in 1..=2 {
                let connection = endpoint.accept().unwrap();
                connection
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let (probe_tx, mut probe_rx) = mpsc::channel(8);
                let owner = std::thread::spawn(move || {
                    let ServerEvent::AutomationConnected { ack, .. } =
                        probe_rx.blocking_recv().unwrap()
                    else {
                        panic!("expected Automation owner registration")
                    };
                    ack.send(()).unwrap();
                });
                handle_client_handshake(
                    connection,
                    client_id,
                    server_runtime.clone(),
                    &probe_tx,
                    &server_quit,
                )
                .unwrap();
                owner.join().unwrap();
            }
            let connection = endpoint.accept().unwrap();
            connection
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            handle_client_handshake(
                connection,
                6,
                server_runtime.clone(),
                &event_tx,
                &server_quit,
            )
            .unwrap();
            let connection = endpoint.accept().unwrap();
            connection
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            handle_client_handshake(connection, 7, server_runtime, &event_tx, &server_quit)
                .unwrap();
        });

        for _ in 0..2 {
            assert!(crate::server::autodetect::link_endpoint_accepts_hello(&path).unwrap());
            let runtime = runtime.lock().unwrap();
            assert_eq!(
                runtime.focused_input_target().unwrap(),
                Some((
                    input_workspace.clone(),
                    input_target.clone(),
                    input_generation
                )),
            );
            assert!(runtime
                .target_ownership_for_test(&input_workspace, &input_target)
                .unwrap()
                .is_none());
        }

        let mut automation =
            crate::protocol::axis_link_v1::automation_client::AutomationClient::connect_at(&path)
                .unwrap();
        let ServerEvent::AutomationConnected { ack, .. } = event_rx.recv().await.unwrap() else {
            panic!("expected Automation owner registration")
        };
        ack.send(()).unwrap();
        let empty = generated::OperationArguments {
            value: Some(generated::operation_arguments::Value::Empty(
                Default::default(),
            )),
        };
        let inspection = automation
            .request(
                generated::OperationCode::OperationLinkInspect,
                empty.clone(),
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            inspection.value,
            Some(generated::operation_result::Value::LinkInspection(_))
        ));
        assert_eq!(
            automation
                .subscribe(Domain::Session, 0, Duration::from_secs(2))
                .unwrap()
                .domain,
            Domain::Session as i32
        );
        // Port operations execute on the HeadlessServer owner loop, which this
        // transport-only compatibility fixture intentionally does not run.
        // Their role/capability matrix and owner-loop behavior are covered by
        // the dedicated authorization and port integration tests.
        let _ = empty;
        automation.ping(Duration::from_secs(2)).unwrap();
        automation.close().unwrap();
        while let Ok(event) = event_rx.try_recv() {
            assert!(!matches!(event, ServerEvent::ClientConnected { .. }));
        }
        assert!(runtime
            .lock()
            .unwrap()
            .target_ownership_for_test(&input_workspace, &input_target)
            .unwrap()
            .is_none());

        let mut connection = LocalConnection::connect_at(&path).unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let attachment = [7; 16];
        let mut client = ClientLinkRuntime::new(
            attachment,
            attachment,
            Role::FullApp,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        connection
            .write_envelope(&client.hello_envelope(None))
            .unwrap();
        for _ in 0..8 {
            let envelope = connection.read_envelope().unwrap().unwrap();
            client.accept_server_envelope(envelope).unwrap();
            while let Some(envelope) = client.take_stream_outbound() {
                connection.write_envelope(&envelope).unwrap();
            }
            if client.negotiated_encoding() == Some(PresentationEncoding::AnsiBytes)
                && !client.presentation.baseline_required()
            {
                break;
            }
        }
        assert!(!client.presentation.baseline_required());
        assert_eq!(
            runtime
                .lock()
                .unwrap()
                .target_ownership_for_test(&input_workspace, &input_target)
                .unwrap()
                .unwrap()
                .generation,
            input_generation,
        );
        connection
            .write_envelope(
                &client
                    .presentation_control(generated::PresentationControl {
                        control: Some(generated::presentation_control::Control::KeybindingConfig(
                            generated::KeybindingConfig {
                                revision: "[keys]\nprefix = \"ctrl+a\"\n".into(),
                            },
                        )),
                    })
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(
            runtime.lock().unwrap().dispatch_presentation_control(
                attachment,
                generated::PresentationControl {
                    control: Some(generated::presentation_control::Control::TerminalAttach(
                        generated::TerminalAttach {
                            pane_id: "missing:p1".into(),
                        },
                    )),
                },
            ),
            Err(RuntimeError::NotFound),
        );

        let writer = loop {
            match tokio::time::timeout(Duration::from_secs(2), event_rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                ServerEvent::ClientConnected {
                    client_id: 7,
                    render_encoding: crate::protocol::RenderEncoding::TerminalAnsi,
                    keybindings: Some(keybindings),
                    writer,
                    ..
                } => {
                    assert_eq!(
                        crate::config::format_key_combo(keybindings.prefix),
                        "ctrl+a"
                    );
                    break writer;
                }
                ServerEvent::AutomationDisconnected { owner_id: 6, .. }
                | ServerEvent::LinkOutboundReadyAfterCleanup => {}
                event => panic!("unexpected event: {event:?}"),
            }
        };
        let resize = generated::InputEvent {
            event: Some(input_event::Event::Resize(ResizeEvent {
                dimensions: Some(generated::Dimensions {
                    columns: 101,
                    rows: 37,
                    pixel_width: 808,
                    pixel_height: 592,
                }),
            })),
        };
        connection
            .write_envelope(
                &client
                    .input_batch(input_target.clone(), input_generation, vec![resize])
                    .unwrap(),
            )
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), event_rx.recv())
                .await
                .unwrap()
                .unwrap(),
            ServerEvent::ClientResize {
                client_id: 7,
                cols: 101,
                rows: 37,
                cell_width_px: 8,
                cell_height_px: 16,
            }
        ));

        let input = generated::InputEvent {
            event: Some(input_event::Event::Raw(RawInput {
                data: b"x".to_vec(),
            })),
        };
        connection
            .write_envelope(
                &client
                    .input_batch(input_target, input_generation, vec![input])
                    .unwrap(),
            )
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), event_rx.recv())
                .await
                .unwrap()
                .unwrap(),
            ServerEvent::ClientLinkInputEvents { client_id: 7, events }
                if matches!(events.as_slice(), [generated::InputEvent { event: Some(input_event::Event::Raw(RawInput { data })), .. }] if data == b"x")
        ));

        writer
            .render
            .try_send(LinkOutbound::frame(generated::PresentationFrame {
                sequence: 2,
                baseline_sequence: 1,
                dimensions: Some(generated::Dimensions {
                    columns: 80,
                    rows: 24,
                    pixel_width: 0,
                    pixel_height: 0,
                }),
                encoding: PresentationEncoding::AnsiBytes as i32,
                graphics: Vec::new(),
                content: Some(generated::presentation_frame::Content::Ansi(
                    b"\x1b[2J".to_vec(),
                )),
            }))
            .unwrap();
        let envelope = connection.read_envelope().unwrap().unwrap();
        client.accept_server_envelope(envelope).unwrap();
        assert_eq!(client.presentation.frame_sequence(), 2);

        drop(connection);
        let mut cleanup_ready = false;
        let mut disconnected = false;
        while !(cleanup_ready && disconnected) {
            match tokio::time::timeout(Duration::from_secs(2), event_rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                ServerEvent::LinkOutboundReadyAfterCleanup => cleanup_ready = true,
                ServerEvent::ClientDisconnected { client_id: 7 } => {
                    assert!(cleanup_ready, "cleanup-ready must precede disconnect");
                    disconnected = true;
                }
                ServerEvent::ClientWriterDrained { client_id: 7 } => {}
                event => panic!("unexpected event after FullApp EOF: {event:?}"),
            }
        }
        assert!(runtime.lock().unwrap().attachment_role(attachment).is_err());
        should_quit.store(true, Ordering::Release);
        drop(writer);
        server.join().unwrap();
        let _ = std::fs::remove_file(path);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn link_full_app_product_parity_transparent_bridge_large_frame_input_stays_open() {
        use crate::protocol::axis_link_v1::carrier::LocalEndpoint;
        use crate::protocol::axis_link_v1::client_runtime::ClientLinkRuntime;
        use std::os::unix::fs::PermissionsExt as _;
        use std::os::unix::net::{UnixListener, UnixStream};

        const COLS: u32 = 187;
        const ROWS: u32 = 44;
        const INITIAL_RENDER_BYTES: usize = 197 * 1024;

        let suffix = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let server_path =
            std::env::temp_dir().join(format!("axis-link-full-app-server-{suffix}.sock"));
        let bridge_path =
            std::env::temp_dir().join(format!("axis-link-full-app-bridge-{suffix}.sock"));
        let endpoint = LocalEndpoint::bind_at(server_path.clone()).unwrap();
        let bridge_listener = UnixListener::bind(&bridge_path).unwrap();
        std::fs::set_permissions(&bridge_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        // This is the production carrier shape: the local client socket is copied unchanged
        // through a full-duplex stdio-like bridge before it reaches the server endpoint.
        let bridge_server_path = server_path.clone();
        let bridge = std::thread::spawn(move || {
            let (mut local, _) = bridge_listener.accept().unwrap();
            let mut remote = UnixStream::connect(bridge_server_path).unwrap();
            let mut local_to_remote = local.try_clone().unwrap();
            let mut remote_to_local = remote.try_clone().unwrap();
            let upload = std::thread::spawn(move || {
                crate::protocol::axis_link_v1::carrier::bridge_unchanged(
                    &mut local_to_remote,
                    &mut remote,
                )
            });
            let download = crate::protocol::axis_link_v1::carrier::bridge_unchanged(
                &mut remote_to_local,
                &mut local,
            );
            let _ = upload.join();
            download
        });

        let runtime = new_shared_runtime("transparent-bridge-full-app".into()).unwrap();
        let (event_tx, mut event_rx) = mpsc::channel(16);
        let should_quit = Arc::new(AtomicBool::new(false));
        let server_runtime = runtime.clone();
        let server_quit = should_quit.clone();
        let server_events = event_tx.clone();
        let server = std::thread::spawn(move || {
            handle_client_handshake(
                endpoint.accept().unwrap(),
                1,
                server_runtime,
                &server_events,
                &server_quit,
            )
        });

        let attachment = [0x47; 16];
        let mut client = ClientLinkRuntime::new(
            attachment,
            attachment,
            Role::FullApp,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        let mut connection = LocalConnection::connect_at(&bridge_path).unwrap();
        connection.set_nonblocking().unwrap();
        let handshake_deadline = Instant::now() + Duration::from_secs(5);
        handshake_write_envelope(
            &mut connection,
            &client.hello_envelope(None),
            &should_quit,
            handshake_deadline,
        )
        .unwrap();
        let mut hello = false;
        let mut baseline = false;
        while !(hello && baseline) {
            let envelope =
                handshake_read_envelope(&mut connection, &should_quit, handshake_deadline)
                    .unwrap()
                    .expect("transparent bridge closed during FullApp baseline");
            hello |= matches!(envelope.body, Some(envelope::Body::ServerHello(_)));
            baseline |= matches!(envelope.body, Some(envelope::Body::PresentationBaseline(_)));
            client.accept_server_envelope(envelope).unwrap();
            while let Some(outbound) = client.take_stream_outbound() {
                handshake_write_envelope(
                    &mut connection,
                    &outbound,
                    &should_quit,
                    handshake_deadline,
                )
                .unwrap();
            }
        }
        handshake_write_envelope(
            &mut connection,
            &client
                .presentation_control(generated::PresentationControl {
                    control: Some(generated::presentation_control::Control::KeybindingConfig(
                        generated::KeybindingConfig::default(),
                    )),
                })
                .unwrap(),
            &should_quit,
            handshake_deadline,
        )
        .unwrap();
        let writer = match tokio::time::timeout(Duration::from_secs(2), event_rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            ServerEvent::ClientConnected { writer, .. } => writer,
            event => panic!("expected FullApp connection, got {event:?}"),
        };

        let mut transport = connection.spawn_tasks().unwrap();
        writer
            .render
            .try_send(LinkOutbound::baseline(generated::PresentationBaseline {
                sequence: 2,
                dimensions: Some(generated::Dimensions {
                    columns: COLS,
                    rows: ROWS,
                    pixel_width: 0,
                    pixel_height: 0,
                }),
                encoding: PresentationEncoding::AnsiBytes as i32,
                graphics: Vec::new(),
                content: Some(generated::presentation_baseline::Content::Ansi(vec![
                    b'x';
                    INITIAL_RENDER_BYTES
                ])),
            }))
            .unwrap();
        loop {
            let initial = tokio::time::timeout(Duration::from_secs(5), transport.inbound.recv())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let received_initial = matches!(
                &initial.body,
                Some(envelope::Body::PresentationBaseline(baseline)) if baseline.sequence == 2
            );
            client.accept_server_envelope(initial).unwrap();
            if received_initial {
                break;
            }
        }
        assert_eq!(client.presentation.dimensions().unwrap().columns, COLS);

        let marker = b"transparent-bridge-input".to_vec();
        transport
            .outbound
            .send(
                client
                    .input_batch(
                        client.app_input_target(),
                        1,
                        vec![generated::InputEvent {
                            event: Some(input_event::Event::Raw(generated::RawInput {
                                data: marker.clone(),
                            })),
                        }],
                    )
                    .unwrap(),
            )
            .await
            .unwrap();
        loop {
            match tokio::time::timeout(Duration::from_secs(2), event_rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                ServerEvent::ClientLinkInputEvents { events, .. } => {
                    assert!(matches!(
                        events.as_slice(),
                        [generated::InputEvent {
                            event: Some(input_event::Event::Raw(generated::RawInput { data })),
                            ..
                        }] if data == &marker
                    ));
                    break;
                }
                ServerEvent::ClientWriterDrained { .. } => {}
                event => panic!("unexpected event while dispatching FullApp input: {event:?}"),
            }
        }

        writer
            .render
            .try_send(LinkOutbound::frame(generated::PresentationFrame {
                sequence: 3,
                baseline_sequence: 2,
                dimensions: Some(generated::Dimensions {
                    columns: COLS,
                    rows: ROWS,
                    pixel_width: 0,
                    pixel_height: 0,
                }),
                encoding: PresentationEncoding::AnsiBytes as i32,
                graphics: Vec::new(),
                content: Some(generated::presentation_frame::Content::Ansi(
                    b"render-after-transparent-bridge-input".to_vec(),
                )),
            }))
            .unwrap();
        loop {
            let render = tokio::time::timeout(Duration::from_secs(5), transport.inbound.recv())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let received_render = matches!(
                &render.body,
                Some(envelope::Body::PresentationFrame(frame)) if frame.sequence == 3
            );
            client.accept_server_envelope(render).unwrap();
            if received_render {
                break;
            }
        }
        assert_eq!(client.presentation.frame_sequence(), 3);
        assert_eq!(
            runtime.lock().unwrap().attachment_role(attachment),
            Ok(Role::FullApp)
        );

        should_quit.store(true, Ordering::Release);
        transport.hard_close().await;
        drop(writer);
        for _ in 0..200 {
            if server.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            server.is_finished(),
            "server did not close after client transport shutdown"
        );
        server.join().unwrap().unwrap();
        for _ in 0..200 {
            if bridge.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            bridge.is_finished(),
            "transparent bridge did not close after server shutdown"
        );
        bridge.join().unwrap().unwrap();
        let _ = std::fs::remove_file(bridge_path);
    }
}
