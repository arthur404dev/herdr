use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::mpsc;
use std::time::Duration;

use crate::protocol::axis_link_v1::generated::{self, Capability, HalfCloseDirection, Role};
use crate::protocol::axis_link_v1::request::SystemClock;
use crate::protocol::axis_link_v1::runtime::{CanonicalRuntime, PortStreamEvent};
use crate::protocol::axis_link_v1::stream::{StreamMessage, StreamPeer, DEFAULT_STREAM_CREDIT};
use crate::server::client_transport::ServerStreamEvent;

const MAX_STREAMS: usize = 64;
const MAX_PENDING_DIALS: usize = MAX_STREAMS;
const MAX_PENDING_PER_STREAM: usize = 1024 * 1024;
const MAX_PENDING_TOTAL: usize = 8 * 1024 * 1024;
const IO_CHUNK: usize = 16 * 1024;

type Key = ([u8; 16], u64);

#[derive(Clone, Copy)]
struct RelayIdentity {
    lineage: [u8; 16],
    listener_id: [u8; 32],
    catalog_revision: u64,
    generation: u64,
}

struct Relay {
    client_id: u64,
    identity: RelayIdentity,
    socket: TcpStream,
    pending: VecDeque<u8>,
    credit: u64,
    offset: u64,
    local_eof: bool,
    remote_eof: bool,
    target_write_shutdown: bool,
    complete_emitted: bool,
}

struct Dial {
    client_id: u64,
    identity: RelayIdentity,
    initial_credit_bytes: u64,
    receiver: mpsc::Receiver<io::Result<TcpStream>>,
}

#[derive(Default)]
pub(crate) struct PortRelay {
    relays: BTreeMap<Key, Relay>,
    dials: BTreeMap<Key, Dial>,
    pending_bytes: usize,
    failed_after_apply: Vec<Key>,
    pending_removals: Vec<Key>,
    pending_dials: Vec<(RelayIdentity, mpsc::Sender<io::Result<TcpStream>>)>,
}

pub(crate) enum RelayAction {
    Message {
        key: Key,
        client_id: u64,
        message: StreamMessage,
    },
    Complete {
        key: Key,
        client_id: u64,
    },
    Abort {
        key: Key,
        client_id: u64,
        code: generated::ErrorCode,
    },
}

impl PortRelay {
    pub(crate) fn handle(
        &mut self,
        runtime: &mut CanonicalRuntime<SystemClock>,
        lineage: [u8; 16],
        event: ServerStreamEvent,
    ) {
        let Some(port) = event.dispatch.port else {
            return;
        };
        let key = (event.attachment_id, port.stream_id);
        match port.event {
            PortStreamEvent::Opened {
                purpose,
                direction,
                initial_credit_bytes,
            } => {
                tracing::debug!(
                    stream_id = key.1,
                    catalog_revision = purpose.catalog_revision,
                    "port relay received stream open"
                );
                if !self.can_start_dial() {
                    tracing::debug!(stream_id = key.1, "port relay dial admission limit reached");
                    Self::abort(runtime, key, generated::ErrorCode::ResourceExhausted);
                    return;
                }
                if direction != generated::StreamDirection::Bidirectional
                    || self.active_for_attachment(event.attachment_id) >= MAX_STREAMS
                    || runtime.attachment_role(event.attachment_id) != Ok(Role::FullApp)
                    || runtime
                        .attachment_has_capability(event.attachment_id, Capability::PortMapLoopback)
                        != Ok(true)
                    || runtime.server_instance_id() != Ok(lineage)
                {
                    tracing::debug!(stream_id = key.1, "port relay denied stream open");
                    Self::abort(runtime, key, generated::ErrorCode::PermissionDenied);
                    return;
                }
                let generation = match runtime
                    .snapshot(generated::Domain::PortCatalog)
                    .ok()
                    .and_then(|snapshot| match snapshot.value {
                        Some(generated::snapshot::Value::PortCatalog(catalog))
                            if catalog.catalog_revision == purpose.catalog_revision
                                && catalog.authoritative
                                && catalog.complete =>
                        {
                            catalog
                                .listeners
                                .into_iter()
                                .filter(|record| {
                                    record.listener_id == purpose.listener_id && record.available
                                })
                                .map(|record| record.generation)
                                .reduce(|_, _| 0)
                        }
                        _ => None,
                    }) {
                    Some(generation) if generation != 0 => generation,
                    _ => {
                        tracing::debug!(
                            stream_id = key.1,
                            "port relay could not resolve catalog generation"
                        );
                        Self::abort(runtime, key, generated::ErrorCode::FailedPrecondition);
                        return;
                    }
                };
                let Ok(listener_id) = purpose.listener_id.as_slice().try_into() else {
                    Self::abort(runtime, key, generated::ErrorCode::FailedPrecondition);
                    return;
                };
                let identity = RelayIdentity {
                    lineage,
                    listener_id,
                    catalog_revision: purpose.catalog_revision,
                    generation,
                };
                let endpoint =
                    match crate::server::link_runtime_state::resolve_loopback_port_listener(
                        identity.lineage,
                        &identity.listener_id,
                        identity.catalog_revision,
                        identity.generation,
                    ) {
                        Ok(endpoint) => endpoint,
                        Err(error) => {
                            tracing::debug!(
                                stream_id = key.1,
                                ?error,
                                "port relay listener revalidation failed"
                            );
                            Self::abort(runtime, key, generated::ErrorCode::FailedPrecondition);
                            return;
                        }
                    };
                tracing::debug!(
                    stream_id = key.1,
                    address = %endpoint.address,
                    port = endpoint.port,
                    "port relay scheduling listener dial"
                );
                let (sender, receiver) = mpsc::channel();
                self.pending_dials.push((identity, sender));
                self.dials.insert(
                    key,
                    Dial {
                        client_id: event.client_id,
                        identity,
                        initial_credit_bytes,
                        receiver,
                    },
                );
            }
            PortStreamEvent::Data {
                peer: StreamPeer::Remote,
                bytes,
                ..
            } => {
                let overflow = self.pending_bytes.saturating_add(bytes.len()) > MAX_PENDING_TOTAL
                    || self.relays.get(&key).is_none_or(|relay| {
                        relay.pending.len().saturating_add(bytes.len()) > MAX_PENDING_PER_STREAM
                    });
                if overflow {
                    self.pending_removals.push(key);
                    Self::abort(runtime, key, generated::ErrorCode::ResourceExhausted);
                } else if let Some(relay) = self.relays.get_mut(&key) {
                    self.pending_bytes += bytes.len();
                    relay.pending.extend(bytes);
                }
            }
            PortStreamEvent::Credit {
                peer: StreamPeer::Remote,
                available_bytes,
                ..
            } => {
                if let Some(relay) = self.relays.get_mut(&key) {
                    relay.credit = available_bytes;
                }
            }
            PortStreamEvent::HalfClosed {
                peer: StreamPeer::Remote,
                direction: HalfCloseDirection::SenderToReceiver,
            } => {
                if let Some(relay) = self.relays.get_mut(&key) {
                    tracing::debug!(stream_id = key.1, "port relay applied remote half-close");
                    relay.remote_eof = true;
                }
            }
            PortStreamEvent::Released { .. } | PortStreamEvent::Aborted { .. } => {
                self.pending_removals.push(key);
            }
            _ => {}
        }
    }

    /// Poll sockets without borrowing the canonical runtime.  The owner applies the
    /// returned messages in a separate, short runtime-lock phase.
    pub(crate) fn poll_io(&mut self) -> Vec<RelayAction> {
        for key in std::mem::take(&mut self.pending_removals) {
            self.remove(key);
        }
        for (identity, sender) in std::mem::take(&mut self.pending_dials) {
            let _ = std::thread::Builder::new()
                .name("axis-link-port-dial".into())
                .spawn(move || {
                    let _ = sender.send(dial_loopback_listener(identity));
                });
        }
        let mut actions = Vec::new();
        let ready = self
            .dials
            .iter()
            .filter_map(|(key, dial)| match dial.receiver.try_recv() {
                Ok(result) => Some((*key, dial.client_id, result)),
                Err(mpsc::TryRecvError::Disconnected) => Some((
                    *key,
                    dial.client_id,
                    Err(io::Error::other("dial worker stopped")),
                )),
                Err(mpsc::TryRecvError::Empty) => None,
            })
            .collect::<Vec<_>>();
        for (key, client_id, result) in ready {
            let Some(dial) = self.dials.remove(&key) else {
                continue;
            };
            match result {
                Ok(socket) => {
                    tracing::debug!(stream_id = key.1, "port relay listener dial succeeded");
                    let accepted = StreamMessage::Accept(generated::StreamAccept {
                        stream_id: key.1,
                        initial_credit_bytes: DEFAULT_STREAM_CREDIT,
                    });
                    self.relays.insert(
                        key,
                        Relay {
                            client_id,
                            identity: dial.identity,
                            socket,
                            pending: VecDeque::new(),
                            credit: dial.initial_credit_bytes,
                            offset: 0,
                            local_eof: false,
                            remote_eof: false,
                            target_write_shutdown: false,
                            complete_emitted: false,
                        },
                    );
                    actions.push(RelayAction::Message {
                        key,
                        client_id,
                        message: accepted,
                    });
                }
                Err(error) => {
                    tracing::debug!(stream_id = key.1, ?error, "port relay listener dial failed");
                    actions.push(RelayAction::Abort {
                        key,
                        client_id,
                        code: generated::ErrorCode::Unavailable,
                    });
                }
            }
        }

        let keys = self.relays.keys().copied().collect::<Vec<_>>();
        for key in keys {
            let mut failed = None;
            if let Some(relay) = self.relays.get_mut(&key) {
                while !relay.pending.is_empty() {
                    let (a, b) = relay.pending.as_slices();
                    let bytes = if a.is_empty() { b } else { a };
                    match relay.socket.write(bytes) {
                        Ok(0) => break,
                        Ok(count) => {
                            relay.pending.drain(..count);
                            self.pending_bytes -= count;
                            let message = StreamMessage::Credit(generated::StreamCredit {
                                stream_id: key.1,
                                additional_bytes: count as u64,
                            });
                            actions.push(RelayAction::Message {
                                key,
                                client_id: relay.client_id,
                                message,
                            });
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                        Err(_) => {
                            failed = Some(generated::ErrorCode::Unavailable);
                            break;
                        }
                    }
                }
                if failed.is_none()
                    && relay.remote_eof
                    && relay.pending.is_empty()
                    && !relay.target_write_shutdown
                {
                    match relay.socket.shutdown(Shutdown::Write) {
                        Ok(()) => relay.target_write_shutdown = true,
                        Err(_) => failed = Some(generated::ErrorCode::Unavailable),
                    }
                }
                if failed.is_none() && relay.credit > 0 && !relay.local_eof {
                    let mut bytes = [0; IO_CHUNK];
                    let limit = bytes.len().min(relay.credit as usize);
                    match relay.socket.read(&mut bytes[..limit]) {
                        Ok(0) => {
                            relay.local_eof = true;
                            tracing::debug!(stream_id = key.1, "port relay sent local half-close");
                            let message = StreamMessage::HalfClose(generated::StreamHalfClose {
                                stream_id: key.1,
                                direction: HalfCloseDirection::ReceiverToSender as i32,
                            });
                            actions.push(RelayAction::Message {
                                key,
                                client_id: relay.client_id,
                                message,
                            });
                        }
                        Ok(count) => {
                            let message = StreamMessage::Data(generated::StreamData {
                                stream_id: key.1,
                                offset: relay.offset,
                                data: bytes[..count].to_vec(),
                            });
                            relay.offset += count as u64;
                            relay.credit -= count as u64;
                            actions.push(RelayAction::Message {
                                key,
                                client_id: relay.client_id,
                                message,
                            });
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                        Err(_) => failed = Some(generated::ErrorCode::Unavailable),
                    }
                }
                if failed.is_none()
                    && relay.local_eof
                    && relay.remote_eof
                    && relay.pending.is_empty()
                    && relay.target_write_shutdown
                    && !relay.complete_emitted
                {
                    relay.complete_emitted = true;
                    actions.push(RelayAction::Complete {
                        key,
                        client_id: relay.client_id,
                    });
                    continue;
                }
            }
            if let Some(code) = failed {
                self.remove(key);
                actions.push(RelayAction::Abort {
                    key,
                    client_id: 0,
                    code,
                });
            }
        }
        actions
    }

    pub(crate) fn apply_io(
        &mut self,
        runtime: &mut CanonicalRuntime<SystemClock>,
        actions: Vec<RelayAction>,
    ) -> Vec<u64> {
        let mut wake = Vec::new();
        for action in actions {
            let (key, client_id, remove_after, result) = match action {
                RelayAction::Message {
                    key,
                    client_id,
                    message,
                } => (
                    key,
                    client_id,
                    false,
                    runtime
                        .stream_message(key.0, StreamPeer::Local, message)
                        .map(|_| ()),
                ),
                RelayAction::Complete { key, client_id } => (
                    key,
                    client_id,
                    true,
                    runtime.complete_streaming(key.0, key.1).map(|_| ()),
                ),
                RelayAction::Abort {
                    key,
                    client_id,
                    code,
                } => {
                    Self::abort(runtime, key, code);
                    (key, client_id, true, Ok(()))
                }
            };
            if remove_after || result.is_err() {
                // Socket destruction is deferred until after the owner releases the runtime lock.
                self.failed_after_apply.push(key);
            }
            wake.push(client_id);
        }
        wake.retain(|id| *id != 0);
        wake.sort_unstable();
        wake.dedup();
        wake
    }

    pub(crate) fn finish_apply(&mut self) {
        for key in std::mem::take(&mut self.failed_after_apply) {
            self.remove(key);
        }
    }

    pub(crate) fn reconcile(&mut self, runtime: &mut CanonicalRuntime<SystemClock>) -> Vec<u64> {
        let lineage = runtime.server_instance_id().ok();
        let stale = self
            .relays
            .iter()
            .map(|(key, relay)| (*key, relay.client_id, &relay.identity))
            .chain(
                self.dials
                    .iter()
                    .map(|(key, dial)| (*key, dial.client_id, &dial.identity)),
            )
            .filter(|(key, _, identity)| {
                lineage != Some(identity.lineage)
                    || runtime.attachment_role(key.0) != Ok(Role::FullApp)
                    || runtime.attachment_has_capability(key.0, Capability::PortMapLoopback)
                        != Ok(true)
                    || crate::server::link_runtime_state::resolve_loopback_port_listener(
                        identity.lineage,
                        &identity.listener_id,
                        identity.catalog_revision,
                        identity.generation,
                    )
                    .is_err()
            })
            .map(|(key, client_id, _)| (key, client_id))
            .collect::<Vec<_>>();
        for (key, _) in &stale {
            self.pending_removals.push(*key);
            Self::abort(runtime, *key, generated::ErrorCode::FailedPrecondition);
        }
        stale.into_iter().map(|(_, client_id)| client_id).collect()
    }

    fn can_start_dial(&self) -> bool {
        self.dials.len() < MAX_PENDING_DIALS
    }

    fn active_for_attachment(&self, attachment: [u8; 16]) -> usize {
        self.relays
            .keys()
            .chain(self.dials.keys())
            .filter(|(id, _)| *id == attachment)
            .count()
    }

    #[cfg(test)]
    pub(crate) fn insert_test_dial(&mut self, attachment: [u8; 16]) {
        self.insert_test_dial_with_stream(attachment, 0);
    }

    #[cfg(test)]
    fn insert_test_dial_with_stream(&mut self, attachment: [u8; 16], stream_id: u64) {
        let (_sender, receiver) = mpsc::channel();
        self.dials.insert(
            (attachment, stream_id),
            Dial {
                client_id: 0,
                identity: RelayIdentity {
                    lineage: [0; 16],
                    listener_id: [0; 32],
                    catalog_revision: 0,
                    generation: 0,
                },
                initial_credit_bytes: 0,
                receiver,
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn test_attachment_resource_count(&self, attachment: [u8; 16]) -> usize {
        self.active_for_attachment(attachment)
    }

    pub(crate) fn remove_stream(&mut self, attachment: [u8; 16], stream_id: u64) {
        self.pending_removals
            .retain(|key| *key != (attachment, stream_id));
        self.remove((attachment, stream_id));
    }

    pub(crate) fn remove_attachment(&mut self, attachment: [u8; 16]) {
        let keys = self
            .relays
            .keys()
            .chain(self.dials.keys())
            .filter(|(id, _)| *id == attachment)
            .copied()
            .collect::<Vec<_>>();
        for key in keys {
            self.remove(key);
        }
    }

    pub(crate) fn shutdown(&mut self) {
        self.relays.clear();
        self.dials.clear();
        self.pending_bytes = 0;
    }

    fn remove(&mut self, key: Key) {
        self.dials.remove(&key);
        if let Some(relay) = self.relays.remove(&key) {
            self.pending_bytes = self.pending_bytes.saturating_sub(relay.pending.len());
        }
    }

    fn abort(runtime: &mut CanonicalRuntime<SystemClock>, key: Key, code: generated::ErrorCode) {
        let _ = runtime.stream_message(
            key.0,
            StreamPeer::Local,
            StreamMessage::Abort(generated::StreamAbort {
                stream_id: key.1,
                error: Some(generated::Error {
                    code: code as i32,
                    detail: format!("port relay: {}", code.as_str_name()),
                }),
            }),
        );
    }
}

/// Resolves immediately before connecting, then verifies that the connected
/// endpoint still belongs to the same loopback listener identity.
fn dial_loopback_listener(identity: RelayIdentity) -> io::Result<TcpStream> {
    let endpoint = crate::server::link_runtime_state::resolve_loopback_port_listener(
        identity.lineage,
        &identity.listener_id,
        identity.catalog_revision,
        identity.generation,
    )
    .map_err(|_| io::Error::other("port relay listener is no longer loopback"))?;
    let socket = TcpStream::connect_timeout(
        &SocketAddr::new(endpoint.address, endpoint.port),
        Duration::from_secs(2),
    )?;
    socket.set_nonblocking(true)?;
    let current = crate::server::link_runtime_state::resolve_loopback_port_listener(
        identity.lineage,
        &identity.listener_id,
        identity.catalog_revision,
        identity.generation,
    )
    .map_err(|_| io::Error::other("port relay listener changed during dial"))?;
    if current.address != endpoint.address || current.port != endpoint.port {
        return Err(io::Error::other("port relay listener changed during dial"));
    }
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn socket_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        client.set_nonblocking(true).unwrap();
        server.set_nonblocking(true).unwrap();
        (client, server)
    }

    fn relay(client_id: u64, socket: TcpStream, pending: &[u8]) -> Relay {
        Relay {
            client_id,
            identity: RelayIdentity {
                lineage: [1; 16],
                listener_id: [2; 32],
                catalog_revision: 1,
                generation: 1,
            },
            socket,
            pending: pending.iter().copied().collect(),
            credit: 0,
            offset: 0,
            local_eof: false,
            remote_eof: false,
            target_write_shutdown: false,
            complete_emitted: false,
        }
    }

    #[test]
    fn link_port_relay_backpressure_removal_stale_dial_aborts_without_socket() {
        let lineage = [96; 16];
        let publish = generated::PortPublish {
            port: 43211,
            family: generated::IpFamily::V4 as i32,
            bind_scope: generated::BindScope::Loopback as i32,
            local_address: "127.0.0.1".into(),
        };
        let listener_id =
            crate::server::link_runtime_state::publish_port(lineage, &publish).unwrap();
        let catalog = crate::server::link_runtime_state::current_port_catalog(lineage);
        let identity = RelayIdentity {
            lineage,
            listener_id,
            catalog_revision: catalog.catalog_revision,
            generation: catalog
                .listeners
                .iter()
                .find(|record| record.listener_id == listener_id)
                .unwrap()
                .generation,
        };
        let (sender, receiver) = mpsc::channel();
        crate::server::link_runtime_state::unpublish_port(lineage, &listener_id).unwrap();
        sender.send(dial_loopback_listener(identity)).unwrap();

        let key = ([7; 16], 1);
        let mut owner = PortRelay::default();
        owner.dials.insert(
            key,
            Dial {
                client_id: 1,
                identity,
                initial_credit_bytes: 0,
                receiver,
            },
        );
        assert!(matches!(
            owner.poll_io().as_slice(),
            [RelayAction::Abort { key: actual, code: generated::ErrorCode::Unavailable, .. }]
                if *actual == key
        ));
        assert!(owner.dials.is_empty());
        assert!(owner.relays.is_empty());
    }

    #[test]
    fn link_port_relay_backpressure_removal_socket_polling_is_lock_independent() {
        let runtime = std::sync::Arc::new(std::sync::Mutex::new(CanonicalRuntime::new(
            [1; 16],
            [2; 16],
            SystemClock::default(),
        )));
        let (locked_tx, locked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let runtime_owner = runtime.clone();
        let owner_thread = std::thread::spawn(move || {
            let _guard = runtime_owner.lock().unwrap();
            locked_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });
        locked_rx.recv().unwrap();

        let mut owner = PortRelay::default();
        let (socket, _peer) = socket_pair();
        let mut waiting = relay(1, socket, &[]);
        waiting.credit = 1;
        owner.relays.insert(([3; 16], 1), waiting);

        // A not-ready socket is polled while another thread owns the canonical runtime mutex.
        assert!(owner.poll_io().is_empty());
        release_tx.send(()).unwrap();
        owner_thread.join().unwrap();
    }

    #[test]
    fn attachment_limit_is_per_attachment() {
        let mut owner = PortRelay::default();
        for stream_id in 1..=MAX_STREAMS as u64 {
            let (socket, _) = socket_pair();
            owner
                .relays
                .insert(([3; 16], stream_id), relay(1, socket, &[]));
        }
        let (socket, _) = socket_pair();
        owner.relays.insert(([4; 16], 1), relay(2, socket, &[]));
        assert_eq!(owner.active_for_attachment([3; 16]), MAX_STREAMS);
        assert_eq!(owner.active_for_attachment([4; 16]), 1);
    }

    #[test]
    fn pending_dial_limit_is_global_and_recovers() {
        let mut owner = PortRelay::default();
        for stream_id in 1..=MAX_PENDING_DIALS as u64 {
            owner.insert_test_dial_with_stream([3; 16], stream_id);
        }
        assert_eq!(owner.dials.len(), MAX_PENDING_DIALS);
        assert!(!owner.can_start_dial());
        owner.remove(([3; 16], 1));
        assert!(owner.can_start_dial());
    }

    #[test]
    fn link_port_relay_backpressure_removal_defers_complete_until_backpressure_drains() {
        let key = ([3; 16], 1);
        let (mut socket, mut peer) = socket_pair();
        let mut filler = Vec::new();
        let chunk = [7; 8192];
        let mut blocked = false;
        for _ in 0..512 {
            match socket.write(&chunk) {
                Ok(count) => filler.extend_from_slice(&chunk[..count]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    blocked = true;
                    break;
                }
                Err(error) => panic!("failed to fill socket buffer: {error}"),
            }
        }
        assert!(blocked, "socket send buffer did not fill within bound");

        let payload = b"backpressured client bytes".to_vec();
        let mut owner = PortRelay::default();
        let mut waiting = relay(1, socket, &payload);
        waiting.local_eof = true;
        waiting.remote_eof = true;
        owner.pending_bytes = payload.len();
        owner.relays.insert(key, waiting);

        assert!(!owner
            .poll_io()
            .iter()
            .any(|action| matches!(action, RelayAction::Complete { .. })));
        assert!(!owner.relays[&key].pending.is_empty());
        assert!(!owner.relays[&key].target_write_shutdown);

        let mut received = Vec::new();
        let mut completes = 0;
        for _ in 0..4096 {
            let mut buffer = [0; 8192];
            match peer.read(&mut buffer) {
                Ok(count) if count > 0 => received.extend_from_slice(&buffer[..count]),
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("failed to drain socket peer: {error}"),
            }
            for action in owner.poll_io() {
                if matches!(action, RelayAction::Complete { key: actual, .. } if actual == key) {
                    completes += 1;
                }
            }
            if completes == 1 {
                break;
            }
        }
        assert_eq!(completes, 1);
        assert!(owner.relays[&key].pending.is_empty());
        assert!(owner.relays[&key].target_write_shutdown);
        assert_eq!(owner.pending_bytes, 0);
        owner.remove(key);
        assert_eq!(owner.pending_bytes, 0);

        loop {
            let mut buffer = [0; 8192];
            match peer.read(&mut buffer) {
                Ok(count) if count > 0 => received.extend_from_slice(&buffer[..count]),
                Ok(0) => break,
                Ok(_) => unreachable!(),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Err(error) => panic!("failed to read target EOF: {error}"),
            }
        }
        filler.extend_from_slice(&payload);
        assert_eq!(received, filler);
    }

    #[test]
    fn link_port_relay_backpressure_removal_releases_pending_credit_once() {
        let mut owner = PortRelay::default();
        let (socket, _) = socket_pair();
        owner
            .relays
            .insert(([3; 16], 1), relay(1, socket, b"payload"));
        owner.pending_bytes = 7;
        owner.remove(([3; 16], 1));
        owner.remove(([3; 16], 1));
        assert_eq!(owner.pending_bytes, 0);
    }

    #[test]
    fn link_port_relay_backpressure_removal_discards_late_dial_result() {
        let attachment = [3; 16];
        let (sender, receiver) = mpsc::channel();
        let mut owner = PortRelay::default();
        owner.dials.insert(
            (attachment, 1),
            Dial {
                client_id: 1,
                identity: RelayIdentity {
                    lineage: [0; 16],
                    listener_id: [0; 32],
                    catalog_revision: 0,
                    generation: 0,
                },
                initial_credit_bytes: 0,
                receiver,
            },
        );
        owner.remove_attachment(attachment);
        assert_eq!(owner.test_attachment_resource_count(attachment), 0);
        assert!(sender.send(Err(io::Error::other("late dial"))).is_err());
        assert!(owner.poll_io().is_empty());
    }

    #[test]
    fn link_port_relay_backpressure_removal_disconnect_and_shutdown_close_owned_sockets() {
        let mut owner = PortRelay::default();
        for (attachment, stream_id) in [([3; 16], 1), ([3; 16], 2), ([4; 16], 1)] {
            let (socket, _) = socket_pair();
            owner
                .relays
                .insert((attachment, stream_id), relay(1, socket, &[]));
        }
        owner.remove_attachment([3; 16]);
        assert_eq!(owner.relays.len(), 1);
        owner.shutdown();
        assert!(owner.relays.is_empty());
        assert_eq!(owner.pending_bytes, 0);
    }
}
