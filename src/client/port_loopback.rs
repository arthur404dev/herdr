use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};

use crate::protocol::axis_link_v1::client_runtime::{ClientLinkRuntime, ClientStreamEvent};
use crate::protocol::axis_link_v1::generated::{
    self, snapshot, Domain, HalfCloseDirection, IpFamily, TransportProtocol,
};
use crate::protocol::axis_link_v1::stream::{self, StreamMessage};

const MAX_MAPPINGS: usize = 128;
const MAX_STREAMS: usize = 128;
const MAX_PENDING_WRITE: usize = 1024 * 1024;
const IO_CHUNK: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct MappingKey {
    listener_id: Vec<u8>,
    revision: u64,
    generation: u64,
    family: i32,
}

struct Mapping {
    listener: TcpListener,
}

struct Socket {
    mapping: MappingKey,
    stream: TcpStream,
    credit: u64,
    offset: u64,
    pending: VecDeque<u8>,
    read_closed: bool,
    write_close_requested: bool,
    write_closed: bool,
    released: bool,
}

impl Socket {
    fn flush_pending(&mut self) -> io::Result<usize> {
        let mut written = 0;
        while !self.pending.is_empty() {
            let (a, b) = self.pending.as_slices();
            let bytes = if a.is_empty() { b } else { a };
            match self.stream.write(bytes) {
                Ok(0) => break,
                Ok(count) => {
                    self.pending.drain(..count);
                    written += count;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }
        Ok(written)
    }

    fn finish_remote(&mut self) -> io::Result<()> {
        if self.write_close_requested && !self.write_closed && self.pending.is_empty() {
            self.stream.shutdown(Shutdown::Write)?;
            self.write_closed = true;
        }
        Ok(())
    }

    fn ready_to_remove(&self) -> bool {
        self.released
            && self.pending.is_empty()
            && (!self.write_close_requested || self.write_closed)
    }
}

pub(crate) struct PortLoopback {
    enabled: bool,
    next_stream_id: u64,
    mappings: BTreeMap<MappingKey, Mapping>,
    sockets: BTreeMap<u64, Socket>,
    pending_aborts: VecDeque<(u64, generated::ErrorCode)>,
    telemetry: VecDeque<generated::PortMapping>,
}

impl PortLoopback {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            next_stream_id: 1,
            mappings: BTreeMap::new(),
            sockets: BTreeMap::new(),
            pending_aborts: VecDeque::new(),
            telemetry: VecDeque::new(),
        }
    }

    pub(super) fn reconcile(&mut self, runtime: &ClientLinkRuntime) {
        let Some(snapshot::Value::PortCatalog(catalog)) =
            runtime.runtime_state.value(Domain::PortCatalog)
        else {
            tracing::debug!(
                enabled = self.enabled,
                "port mapper has no catalog snapshot"
            );
            self.clear_for_reconcile(generated::ErrorCode::FailedPrecondition);
            return;
        };
        if !self.enabled {
            self.clear_for_reconcile(generated::ErrorCode::Cancelled);
            return;
        }
        if !catalog.authoritative || !catalog.complete {
            self.clear_for_reconcile(generated::ErrorCode::FailedPrecondition);
            return;
        }
        let mut wanted = BTreeMap::new();
        for record in catalog.listeners.iter().take(MAX_MAPPINGS) {
            if !is_loopback_record(record) {
                continue;
            }
            let key = MappingKey {
                listener_id: record.listener_id.clone(),
                revision: catalog.catalog_revision,
                generation: record.generation,
                family: record.family,
            };
            wanted.insert(key, record.port as u16);
        }
        self.mappings.retain(|key, _| wanted.contains_key(key));
        let stale = self
            .sockets
            .iter()
            .filter_map(|(&id, socket)| (!wanted.contains_key(&socket.mapping)).then_some(id))
            .collect::<Vec<_>>();
        for id in stale {
            self.sockets.remove(&id);
            self.queue_abort(id, generated::ErrorCode::FailedPrecondition);
        }
        for (key, port) in wanted {
            if self.mappings.contains_key(&key) {
                continue;
            }
            let address = match IpFamily::try_from(key.family) {
                Ok(IpFamily::V4) => SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
                Ok(IpFamily::V6) => SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port),
                _ => continue,
            };
            match TcpListener::bind(address).and_then(|listener| {
                listener.set_nonblocking(true)?;
                Ok(listener)
            }) {
                Ok(listener) => {
                    tracing::debug!(port, family = key.family, "client loopback mapping active");
                    self.record(&key, port, "active", None);
                    self.mappings.insert(key, Mapping { listener });
                }
                Err(error) => {
                    tracing::debug!(
                        port,
                        family = key.family,
                        error = ?error.kind(),
                        "client loopback mapping unavailable"
                    );
                    self.record(&key, port, "unavailable", Some(error.kind().to_string()))
                }
            }
        }
    }

    pub(super) fn tick(&mut self, runtime: &mut ClientLinkRuntime) -> io::Result<()> {
        while let Some(event) = runtime.take_stream_event() {
            self.apply_event(event)?;
        }
        self.flush_pending_aborts(runtime);
        let mut accepted = Vec::new();
        for (key, mapping) in &self.mappings {
            if self.sockets.len() + accepted.len() >= MAX_STREAMS {
                break;
            }
            match mapping.listener.accept() {
                Ok((stream, _)) => accepted.push((key.clone(), stream)),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => {}
            }
        }
        for (key, stream) in accepted {
            stream.set_nonblocking(true)?;
            let stream_id = self.next_stream_id;
            tracing::debug!(
                stream_id,
                catalog_revision = key.revision,
                generation = key.generation,
                "client loopback accepted local connection"
            );
            self.next_stream_id = self.next_stream_id.saturating_add(1).max(1);
            runtime
                .open_port_connect(
                    stream_id,
                    generated::PortConnectPurpose {
                        listener_id: key.listener_id.clone(),
                        catalog_revision: key.revision,
                    },
                )
                .map_err(super::client_runtime_error)?;
            self.sockets.insert(
                stream_id,
                Socket {
                    mapping: key,
                    stream,
                    credit: 0,
                    offset: 0,
                    pending: VecDeque::new(),
                    read_closed: false,
                    write_close_requested: false,
                    write_closed: false,
                    released: false,
                },
            );
        }

        let ids = self.sockets.keys().copied().collect::<Vec<_>>();
        for id in ids {
            let (failed, ready) = {
                let Some(socket) = self.sockets.get_mut(&id) else {
                    continue;
                };
                let mut failed = false;
                match socket.flush_pending() {
                    Ok(count) if count > 0 => runtime
                        .send_port_stream(StreamMessage::Credit(generated::StreamCredit {
                            stream_id: id,
                            additional_bytes: count as u64,
                        }))
                        .map_err(super::client_runtime_error)?,
                    Ok(_) => {}
                    Err(_) => failed = true,
                }
                if !failed && socket.finish_remote().is_err() {
                    failed = true;
                }
                if !failed && socket.credit > 0 && !socket.read_closed && !socket.released {
                    let mut bytes = [0; IO_CHUNK];
                    let limit = bytes.len().min(socket.credit as usize);
                    match socket.stream.read(&mut bytes[..limit]) {
                        Ok(0) => {
                            socket.read_closed = true;
                            tracing::debug!(
                                stream_id = id,
                                "client loopback sent sender half-close"
                            );
                            runtime
                                .send_port_stream(StreamMessage::HalfClose(
                                    generated::StreamHalfClose {
                                        stream_id: id,
                                        direction: HalfCloseDirection::SenderToReceiver as i32,
                                    },
                                ))
                                .map_err(super::client_runtime_error)?;
                        }
                        Ok(count) => {
                            runtime
                                .send_port_stream(StreamMessage::Data(generated::StreamData {
                                    stream_id: id,
                                    offset: socket.offset,
                                    data: bytes[..count].to_vec(),
                                }))
                                .map_err(super::client_runtime_error)?;
                            socket.offset += count as u64;
                            socket.credit -= count as u64;
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                        Err(_) => failed = true,
                    }
                }
                (failed, socket.ready_to_remove())
            };
            if failed {
                self.abort_and_remove(runtime, id, generated::ErrorCode::Unavailable);
            } else if ready {
                self.sockets.remove(&id);
            }
        }
        Ok(())
    }

    fn apply_event(&mut self, event: ClientStreamEvent) -> io::Result<()> {
        match event {
            ClientStreamEvent::Accepted {
                stream_id,
                initial_credit_bytes,
            } => {
                if let Some(socket) = self.sockets.get_mut(&stream_id) {
                    socket.credit = initial_credit_bytes;
                }
            }
            ClientStreamEvent::Credit {
                stream_id,
                additional_bytes,
            } => {
                if let Some(socket) = self.sockets.get_mut(&stream_id) {
                    socket.credit = socket.credit.saturating_add(additional_bytes);
                }
            }
            ClientStreamEvent::Data {
                stream_id, data, ..
            } => {
                let overflow = self.sockets.get(&stream_id).is_some_and(|socket| {
                    socket.pending.len().saturating_add(data.len()) > MAX_PENDING_WRITE
                });
                if overflow {
                    self.sockets.remove(&stream_id);
                    self.queue_abort(stream_id, generated::ErrorCode::ResourceExhausted);
                } else if let Some(socket) = self.sockets.get_mut(&stream_id) {
                    socket.pending.extend(data);
                }
            }
            ClientStreamEvent::HalfClosed {
                stream_id,
                direction,
            } if direction == HalfCloseDirection::ReceiverToSender as i32 => {
                if let Some(socket) = self.sockets.get_mut(&stream_id) {
                    tracing::debug!(stream_id, "client loopback deferred receiver half-close");
                    socket.write_close_requested = true;
                }
            }
            ClientStreamEvent::Aborted { stream_id, .. } => {
                self.sockets.remove(&stream_id);
            }
            ClientStreamEvent::Released { stream_id } => {
                if let Some(socket) = self.sockets.get_mut(&stream_id) {
                    socket.released = true;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn shutdown(&mut self) {
        self.clear();
    }

    fn clear(&mut self) {
        self.mappings.clear();
        self.sockets.clear();
        self.pending_aborts.clear();
    }

    fn clear_for_reconcile(&mut self, code: generated::ErrorCode) {
        self.mappings.clear();
        for stream_id in self.sockets.keys().copied().collect::<Vec<_>>() {
            self.queue_abort(stream_id, code);
        }
        self.sockets.clear();
    }

    fn abort_and_remove(
        &mut self,
        runtime: &mut ClientLinkRuntime,
        stream_id: u64,
        code: generated::ErrorCode,
    ) {
        let _ = runtime.send_port_stream(StreamMessage::Abort(stream::abort(stream_id, code)));
        self.sockets.remove(&stream_id);
    }

    fn queue_abort(&mut self, stream_id: u64, code: generated::ErrorCode) {
        if self.pending_aborts.len() < MAX_STREAMS
            && !self.pending_aborts.iter().any(|(id, _)| *id == stream_id)
        {
            self.pending_aborts.push_back((stream_id, code));
        }
    }

    fn flush_pending_aborts(&mut self, runtime: &mut ClientLinkRuntime) {
        while let Some((stream_id, code)) = self.pending_aborts.pop_front() {
            let _ = runtime.send_port_stream(StreamMessage::Abort(stream::abort(stream_id, code)));
        }
    }

    fn record(&mut self, key: &MappingKey, port: u16, status: &str, detail: Option<String>) {
        if self.telemetry.len() == MAX_MAPPINGS {
            self.telemetry.pop_front();
        }
        self.telemetry.push_back(generated::PortMapping {
            listener_id: key.listener_id.clone(),
            requested_port: port.into(),
            family: key.family,
            status: status.into(),
            detail,
        });
    }

    /// Bounded client-side telemetry seam for server reporting once the Link
    /// transport accepts client mapping state.
    #[allow(dead_code)]
    pub(crate) fn mapping_state(&self) -> generated::PortMappingState {
        generated::PortMappingState {
            mappings: self.telemetry.iter().cloned().collect(),
        }
    }
}

fn is_loopback_record(record: &generated::PortRecord) -> bool {
    let Ok(family @ (IpFamily::V4 | IpFamily::V6)) = IpFamily::try_from(record.family) else {
        return false;
    };
    let Ok(address) = record.local_address.parse::<IpAddr>() else {
        return false;
    };
    record.available
        && record.protocol == TransportProtocol::Tcp as i32
        && record.bind_scope == generated::BindScope::Loopback as i32
        && record.port != 0
        && record.port <= u16::MAX.into()
        && address.is_loopback()
        && matches!(
            (family, address),
            (IpFamily::V4, IpAddr::V4(_)) | (IpFamily::V6, IpAddr::V6(_))
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn socket_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        client.set_nonblocking(true).unwrap();
        server.set_nonblocking(true).unwrap();
        (client, server)
    }

    #[test]
    fn disabled_mapper_has_no_bindings() {
        let mapper = PortLoopback::new(false);
        assert!(mapper.mappings.is_empty());
        assert!(mapper.mapping_state().mappings.is_empty());
    }

    #[test]
    fn link_port_relay_backpressure_removal_mapper_accepts_only_consistent_loopback_records() {
        let mut record = generated::PortRecord {
            listener_id: vec![1; 32],
            port: 1234,
            family: IpFamily::V4 as i32,
            bind_scope: generated::BindScope::Loopback as i32,
            protocol: TransportProtocol::Tcp as i32,
            generation: 1,
            available: true,
            local_address: "127.0.0.1".into(),
            pane_id: None,
            workspace_id: None,
            process_id: None,
            process_start_time: None,
            socket_inode: None,
            network_namespace_id: None,
        };
        assert!(is_loopback_record(&record));
        record.bind_scope = generated::BindScope::Wildcard as i32;
        assert!(!is_loopback_record(&record));
        record.bind_scope = generated::BindScope::Interface as i32;
        assert!(!is_loopback_record(&record));
        record.bind_scope = generated::BindScope::Loopback as i32;
        record.local_address = "0.0.0.0".into();
        assert!(!is_loopback_record(&record));
        record.local_address = "::1".into();
        assert!(!is_loopback_record(&record));
    }

    #[test]
    fn link_port_relay_backpressure_removal_client_defers_release_until_pending_drains() {
        let (mut stream, mut peer) = socket_pair();
        let mut filler = Vec::new();
        let chunk = [7; 8192];
        let mut blocked = false;
        for _ in 0..512 {
            match stream.write(&chunk) {
                Ok(count) => filler.extend_from_slice(&chunk[..count]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    blocked = true;
                    break;
                }
                Err(error) => panic!("failed to fill socket buffer: {error}"),
            }
        }
        assert!(blocked, "socket send buffer did not fill within bound");

        let mut mapper = PortLoopback::new(true);
        let key = MappingKey {
            listener_id: vec![1; 32],
            revision: 1,
            generation: 1,
            family: IpFamily::V4 as i32,
        };
        let payload = b"backpressured server bytes".to_vec();
        mapper.sockets.insert(
            1,
            Socket {
                mapping: key,
                stream,
                credit: 1,
                offset: 0,
                pending: VecDeque::new(),
                read_closed: false,
                write_close_requested: false,
                write_closed: false,
                released: false,
            },
        );
        mapper
            .apply_event(ClientStreamEvent::Data {
                stream_id: 1,
                offset: 0,
                data: payload.clone(),
            })
            .unwrap();
        mapper
            .apply_event(ClientStreamEvent::HalfClosed {
                stream_id: 1,
                direction: HalfCloseDirection::ReceiverToSender as i32,
            })
            .unwrap();
        mapper
            .apply_event(ClientStreamEvent::Released { stream_id: 1 })
            .unwrap();

        let socket = mapper.sockets.get_mut(&1).unwrap();
        assert_eq!(socket.flush_pending().unwrap(), 0);
        socket.finish_remote().unwrap();
        assert!(!socket.ready_to_remove());
        assert!(socket.released);
        assert!(
            !socket.read_closed,
            "release must stop reads before a local read"
        );

        let mut received = Vec::new();
        for _ in 0..4096 {
            let mut buffer = [0; 8192];
            match peer.read(&mut buffer) {
                Ok(count) if count > 0 => received.extend_from_slice(&buffer[..count]),
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("failed to drain local reader: {error}"),
            }
            let socket = mapper.sockets.get_mut(&1).unwrap();
            socket.flush_pending().unwrap();
            socket.finish_remote().unwrap();
            if socket.ready_to_remove() {
                break;
            }
        }
        assert!(mapper.sockets[&1].ready_to_remove());
        mapper.sockets.remove(&1);

        loop {
            let mut buffer = [0; 8192];
            match peer.read(&mut buffer) {
                Ok(count) if count > 0 => received.extend_from_slice(&buffer[..count]),
                Ok(0) => break,
                Ok(_) => unreachable!(),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Err(error) => panic!("failed to read local EOF: {error}"),
            }
        }
        filler.extend_from_slice(&payload);
        assert_eq!(received, filler);
    }

    fn port_runtime() -> ClientLinkRuntime {
        let mut runtime = ClientLinkRuntime::new(
            [1; 16],
            [1; 16],
            generated::Role::FullApp,
            vec![generated::PresentationEncoding::SemanticCells],
        )
        .unwrap();
        runtime
            .accept_server_envelope(generated::Envelope {
                protocol_major: 1,
                protocol_minor: 0,
                server_instance_id: vec![1; 16],
                attachment_id: vec![1; 16],
                message_id: 1,
                priority: generated::Priority::ResponseState as i32,
                body: Some(generated::envelope::Body::ServerHello(
                    generated::ServerHello {
                        product: None,
                        process_epoch: vec![1; 16],
                        session_id: "test".into(),
                        principal: Some(generated::TransportPrincipal {
                            kind: generated::PrincipalKind::UnixUid as i32,
                            server_evidence: Some(
                                generated::transport_principal::ServerEvidence::UnixUid(1),
                            ),
                        }),
                        role: generated::Role::FullApp as i32,
                        granted_capabilities: vec![generated::Capability::PortMapLoopback as i32],
                        presentation_encoding: generated::PresentationEncoding::SemanticCells
                            as i32,
                        limits: Some(generated::LinkLimits {
                            max_frame_bytes: 1,
                            ..Default::default()
                        }),
                        state: generated::AttachmentState::Active as i32,
                    },
                )),
            })
            .unwrap();
        runtime
    }

    fn socket(key: MappingKey, stream: TcpStream, credit: u64, pending: VecDeque<u8>) -> Socket {
        Socket {
            mapping: key,
            stream,
            credit,
            offset: 0,
            pending,
            read_closed: false,
            write_close_requested: false,
            write_closed: false,
            released: false,
        }
    }

    fn port_purpose() -> generated::PortConnectPurpose {
        generated::PortConnectPurpose {
            listener_id: vec![1; 32],
            catalog_revision: 1,
        }
    }

    fn insert_active_stream(mapper: &mut PortLoopback, runtime: &mut ClientLinkRuntime) {
        let (stream, _) = socket_pair();
        mapper.sockets.insert(
            1,
            socket(
                MappingKey {
                    listener_id: vec![1; 32],
                    revision: 1,
                    generation: 1,
                    family: IpFamily::V4 as i32,
                },
                stream,
                0,
                VecDeque::new(),
            ),
        );
        runtime.open_port_connect(1, port_purpose()).unwrap();
        runtime.take_stream_outbound();
    }

    fn assert_catalog_loss_aborts_once(mut runtime: ClientLinkRuntime) {
        let mut mapper = PortLoopback::new(true);
        insert_active_stream(&mut mapper, &mut runtime);

        mapper.reconcile(&runtime);
        mapper.reconcile(&runtime);
        assert!(!mapper.sockets.contains_key(&1));
        mapper.tick(&mut runtime).unwrap();

        assert!(matches!(
            runtime.take_stream_outbound().and_then(|envelope| envelope.body),
            Some(generated::envelope::Body::StreamAbort(generated::StreamAbort {
                stream_id: 1,
                error: Some(generated::Error { code, .. }),
            })) if code == generated::ErrorCode::FailedPrecondition as i32
        ));
        assert!(runtime.take_stream_outbound().is_none());
    }

    #[test]
    fn link_port_relay_backpressure_removal_absent_catalog_aborts_active_stream_once() {
        assert_catalog_loss_aborts_once(port_runtime());
    }

    #[test]
    fn link_port_relay_backpressure_removal_incomplete_catalog_aborts_active_stream_once() {
        let mut runtime = port_runtime();
        runtime
            .runtime_state
            .apply_snapshot(
                [1; 16],
                generated::Snapshot {
                    domain: Domain::PortCatalog as i32,
                    revision: 1,
                    complete: true,
                    value: Some(snapshot::Value::PortCatalog(generated::PortCatalogState {
                        authoritative: true,
                        complete: false,
                        ..Default::default()
                    })),
                },
            )
            .unwrap();
        assert_catalog_loss_aborts_once(runtime);
    }

    #[test]
    fn link_port_relay_backpressure_removal_overflow_aborts_once_and_removes_socket() {
        let (stream, _) = socket_pair();
        let mut mapper = PortLoopback::new(true);
        mapper.sockets.insert(
            1,
            socket(
                MappingKey {
                    listener_id: vec![1; 32],
                    revision: 1,
                    generation: 1,
                    family: IpFamily::V4 as i32,
                },
                stream,
                0,
                VecDeque::new(),
            ),
        );
        let mut runtime = port_runtime();
        runtime.open_port_connect(1, port_purpose()).unwrap();
        runtime.take_stream_outbound();

        mapper
            .apply_event(ClientStreamEvent::Data {
                stream_id: 1,
                offset: 0,
                data: vec![0; MAX_PENDING_WRITE + 1],
            })
            .unwrap();
        mapper.tick(&mut runtime).unwrap();

        assert!(!mapper.sockets.contains_key(&1));
        assert!(matches!(
            runtime.take_stream_outbound().and_then(|envelope| envelope.body),
            Some(generated::envelope::Body::StreamAbort(generated::StreamAbort {
                stream_id: 1,
                error: Some(generated::Error { code, .. }),
            })) if code == generated::ErrorCode::ResourceExhausted as i32
        ));
        assert!(runtime.take_stream_outbound().is_none());
    }

    #[test]
    fn link_port_relay_backpressure_removal_io_failure_aborts_once_and_removes_socket() {
        let (stream, _) = socket_pair();
        stream.shutdown(Shutdown::Both).unwrap();
        let mut mapper = PortLoopback::new(true);
        mapper.sockets.insert(
            1,
            socket(
                MappingKey {
                    listener_id: vec![1; 32],
                    revision: 1,
                    generation: 1,
                    family: IpFamily::V4 as i32,
                },
                stream,
                0,
                VecDeque::from([0]),
            ),
        );
        let mut runtime = port_runtime();
        runtime.open_port_connect(1, port_purpose()).unwrap();
        runtime.take_stream_outbound();

        mapper.tick(&mut runtime).unwrap();

        assert!(!mapper.sockets.contains_key(&1));
        assert!(matches!(
            runtime.take_stream_outbound().and_then(|envelope| envelope.body),
            Some(generated::envelope::Body::StreamAbort(generated::StreamAbort {
                stream_id: 1,
                error: Some(generated::Error { code, .. }),
            })) if code == generated::ErrorCode::Unavailable as i32
        ));
        assert!(runtime.take_stream_outbound().is_none());
    }

    #[test]
    fn link_port_relay_backpressure_removal_loopback_conflict_and_cleanup() {
        let mut mapper = PortLoopback::new(true);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        mapper.mappings.insert(
            MappingKey {
                listener_id: vec![1; 32],
                revision: 1,
                generation: 1,
                family: IpFamily::V4 as i32,
            },
            Mapping { listener },
        );
        assert!(TcpListener::bind(address).is_err());
        mapper.clear();
        assert!(TcpListener::bind(address).is_ok());
    }

    #[test]
    fn telemetry_is_bounded() {
        let mut mapper = PortLoopback::new(true);
        let key = MappingKey {
            listener_id: vec![1; 32],
            revision: 1,
            generation: 1,
            family: IpFamily::V4 as i32,
        };
        for port in 1..=MAX_MAPPINGS + 2 {
            mapper.record(&key, port as u16, "test", None);
        }
        assert_eq!(mapper.mapping_state().mappings.len(), MAX_MAPPINGS);
    }
}
