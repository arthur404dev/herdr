use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};

use crate::protocol::axis_link_v1::client_runtime::{ClientLinkRuntime, ClientStreamEvent};
use crate::protocol::axis_link_v1::generated::{
    self, snapshot, Domain, HalfCloseDirection, IpFamily, TransportProtocol,
};
use crate::protocol::axis_link_v1::stream::StreamMessage;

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
}

pub(crate) struct PortLoopback {
    enabled: bool,
    next_stream_id: u64,
    mappings: BTreeMap<MappingKey, Mapping>,
    sockets: BTreeMap<u64, Socket>,
    telemetry: VecDeque<generated::PortMapping>,
}

impl PortLoopback {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            next_stream_id: 1,
            mappings: BTreeMap::new(),
            sockets: BTreeMap::new(),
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
            self.clear();
            return;
        };
        if !self.enabled || !catalog.authoritative || !catalog.complete {
            self.clear();
            return;
        }
        let mut wanted = BTreeMap::new();
        for record in catalog.listeners.iter().take(MAX_MAPPINGS) {
            if !record.available
                || record.protocol != TransportProtocol::Tcp as i32
                || record.port == 0
                || record.port > u16::MAX.into()
                || !matches!(
                    IpFamily::try_from(record.family),
                    Ok(IpFamily::V4 | IpFamily::V6)
                )
            {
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
        self.sockets
            .retain(|_, socket| wanted.contains_key(&socket.mapping));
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
                },
            );
        }

        let ids = self.sockets.keys().copied().collect::<Vec<_>>();
        for id in ids {
            let mut failed = false;
            let Some(socket) = self.sockets.get_mut(&id) else {
                continue;
            };
            while !socket.pending.is_empty() {
                let (a, b) = socket.pending.as_slices();
                let bytes = if a.is_empty() { b } else { a };
                match socket.stream.write(bytes) {
                    Ok(0) => break,
                    Ok(count) => {
                        socket.pending.drain(..count);
                        runtime
                            .send_port_stream(StreamMessage::Credit(generated::StreamCredit {
                                stream_id: id,
                                additional_bytes: count as u64,
                            }))
                            .map_err(super::client_runtime_error)?;
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                self.sockets.remove(&id);
                continue;
            }
            let Some(socket) = self.sockets.get_mut(&id) else {
                continue;
            };
            if socket.credit > 0 && !socket.read_closed {
                let mut bytes = [0; IO_CHUNK];
                let limit = bytes.len().min(socket.credit as usize);
                match socket.stream.read(&mut bytes[..limit]) {
                    Ok(0) => {
                        socket.read_closed = true;
                        tracing::debug!(stream_id = id, "client loopback sent sender half-close");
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
            if failed {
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
                } else if let Some(socket) = self.sockets.get_mut(&stream_id) {
                    socket.pending.extend(data);
                }
            }
            ClientStreamEvent::HalfClosed {
                stream_id,
                direction,
            } if direction == HalfCloseDirection::ReceiverToSender as i32 => {
                if let Some(socket) = self.sockets.get_mut(&stream_id) {
                    tracing::debug!(stream_id, "client loopback applied receiver half-close");
                    socket.stream.shutdown(Shutdown::Write)?;
                }
            }
            ClientStreamEvent::Aborted { stream_id, .. }
            | ClientStreamEvent::Released { stream_id } => {
                self.sockets.remove(&stream_id);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_mapper_has_no_bindings() {
        let mapper = PortLoopback::new(false);
        assert!(mapper.mappings.is_empty());
        assert!(mapper.mapping_state().mappings.is_empty());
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
