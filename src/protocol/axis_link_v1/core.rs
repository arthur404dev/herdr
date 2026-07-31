//! Transport-independent Axis Link v1 framing, validation, flow control, and test transport.

// These primitives are shared by the canonical runtime before endpoint cutover.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::OnceLock;
use std::time::Duration;

use prost::Message;
use prost_types::{
    field_descriptor_proto::{Label, Type},
    DescriptorProto, FileDescriptorSet,
};

#[cfg(test)]
use super::generated;
use super::{
    generated::{envelope::Body, Envelope, Priority},
    MAX_LAYOUT_DEPTH, MAX_LAYOUT_NODES, MAX_LAYOUT_PANES, MAX_LAYOUT_SPLITS,
};

pub const MAX_FRAME_BYTES: usize = 1_048_576;
pub const MAX_STREAM_CHUNK_BYTES: usize = 65_536;
pub const MAX_INBOUND_BYTES: usize = 4_194_304;
pub const MAX_RELIABLE_MESSAGES: usize = 256;
pub const MAX_RELIABLE_BYTES: usize = 2_097_152;
pub const CONTROL_RESERVE_MESSAGES: usize = 16;
pub const CONTROL_RESERVE_BYTES: usize = 131_072;
pub const MAX_REQUESTS: usize = 128;
pub const MAX_STREAMS: usize = 64;
pub const MAX_PORTS: usize = 128;
pub const MAX_CLIENTS: usize = 32;
pub const IDLE_PING: Duration = Duration::from_secs(15);
pub const PONG_TIMEOUT: Duration = Duration::from_secs(45);
pub const SLOW_CONSUMER_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorCode {
    ProtocolViolation,
    ResourceExhausted,
    UnsupportedMessage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fatality {
    Close,
    CloseNoDrain,
    HardClose,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinkError {
    pub fatality: Fatality,
    pub code: ErrorCode,
}

impl LinkError {
    const fn close(code: ErrorCode) -> Self {
        Self {
            fatality: Fatality::Close,
            code,
        }
    }
}

/// Incremental decoder. The length prefix is checked before body allocation.
#[derive(Default)]
pub struct FrameDecoder {
    buffer: Vec<u8>,
    expected: Option<usize>,
}

impl FrameDecoder {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Envelope>, LinkError> {
        if self
            .buffer
            .len()
            .checked_add(bytes.len())
            .is_none_or(|n| n > MAX_INBOUND_BYTES)
        {
            return Err(LinkError {
                fatality: Fatality::CloseNoDrain,
                code: ErrorCode::ResourceExhausted,
            });
        }
        self.buffer.extend_from_slice(bytes);
        let mut frames = Vec::new();
        loop {
            if self.expected.is_none() {
                if self.buffer.len() < 4 {
                    break;
                }
                let len =
                    u32::from_be_bytes(self.buffer[..4].try_into().expect("four bytes")) as usize;
                if len == 0 {
                    return Err(LinkError::close(ErrorCode::ProtocolViolation));
                }
                if len > MAX_FRAME_BYTES {
                    return Err(LinkError {
                        fatality: Fatality::CloseNoDrain,
                        code: ErrorCode::ResourceExhausted,
                    });
                }
                self.buffer.drain(..4);
                self.expected = Some(len);
            }
            let len = self.expected.expect("set above");
            if self.buffer.len() < len {
                break;
            }
            let frame = decode_envelope(&self.buffer[..len])?;
            self.buffer.drain(..len);
            self.expected = None;
            frames.push(frame);
        }
        Ok(frames)
    }

    pub fn finish(self) -> Result<(), LinkError> {
        if self.expected.is_some() || !self.buffer.is_empty() {
            Err(LinkError::close(ErrorCode::ProtocolViolation))
        } else {
            Ok(())
        }
    }

    pub fn buffered_bytes(&self) -> usize {
        self.buffer.len()
    }

    pub fn expected_frame_bytes(&self) -> Option<usize> {
        self.expected
    }
}

pub fn decode_envelope(bytes: &[u8]) -> Result<Envelope, LinkError> {
    protobuf_wire_limits(bytes)?;
    Envelope::decode(bytes).map_err(|_| LinkError::close(ErrorCode::ProtocolViolation))
}

const MAX_KNOWN_EMBEDDED_MESSAGES: usize = MAX_FRAME_BYTES / 2;

#[derive(Clone, Copy)]
enum WireKind {
    Varint,
    Fixed64,
    LengthDelimited,
    Fixed32,
    Message(usize),
}

#[derive(Clone)]
struct WireField {
    kind: WireKind,
    repeated_max: Option<usize>,
    oneof_index: Option<i32>,
}

#[derive(Clone, Copy)]
enum LayoutRole {
    Pane,
    Split,
}

#[derive(Clone)]
struct WireMessage {
    fields: HashMap<u32, WireField>,
    recursive: bool,
    recursive_component: Option<usize>,
    layout: Option<usize>,
    layout_anchor: bool,
    layout_role: Option<LayoutRole>,
}

struct WireMetadata {
    messages: Vec<WireMessage>,
    by_name: HashMap<String, usize>,
}

fn wire_metadata() -> &'static WireMetadata {
    static METADATA: OnceLock<WireMetadata> = OnceLock::new();
    METADATA.get_or_init(|| {
        let descriptor = FileDescriptorSet::decode(
            include_bytes!("../../../proto/generated/axis_link_v1_descriptor.bin").as_slice(),
        )
        .expect("committed Axis Link descriptor is valid");
        let contract: serde_json::Value =
            serde_json::from_slice(include_bytes!("../../../proto/axis_link_v1_contract.json"))
                .expect("committed Axis Link contract is valid");
        let repeated_default = contract["field_defaults"]["repeated_max_items"]
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .expect("repeated_max_items is a usize");
        let overrides = contract["field_overrides"]
            .as_object()
            .expect("field_overrides is an object");
        let mut descriptors = Vec::new();
        for file in descriptor.file {
            let package = format!(".{}", file.package.unwrap_or_default());
            collect_wire_descriptors(&package, &file.message_type, &mut descriptors);
        }
        let by_name: HashMap<String, usize> = descriptors
            .iter()
            .enumerate()
            .map(|(index, (name, _))| (name.clone(), index))
            .collect();
        let mut messages: Vec<WireMessage> = descriptors
            .iter()
            .map(|(message_name, descriptor)| {
                let fields = descriptor
                    .field
                    .iter()
                    .map(|field| {
                        let number = u32::try_from(field.number.expect("field number"))
                            .expect("positive field number");
                        let field_type = Type::try_from(field.r#type.expect("field type"))
                            .expect("known field type");
                        let kind = match field_type {
                            Type::Double | Type::Fixed64 | Type::Sfixed64 => WireKind::Fixed64,
                            Type::Float | Type::Fixed32 | Type::Sfixed32 => WireKind::Fixed32,
                            Type::String | Type::Bytes => WireKind::LengthDelimited,
                            Type::Message => WireKind::Message(
                                *by_name
                                    .get(field.type_name.as_deref().expect("message type name"))
                                    .expect("message type exists in descriptor"),
                            ),
                            Type::Group => panic!("groups are forbidden in Axis Link"),
                            _ => WireKind::Varint,
                        };
                        let repeated_max =
                            (field.label == Some(Label::Repeated as i32)).then(|| {
                                let path = format!(
                                    "{message_name}.{}",
                                    field.name.as_deref().expect("field name")
                                );
                                overrides
                                    .get(&path)
                                    .and_then(|value| value.get("maxItems"))
                                    .and_then(serde_json::Value::as_u64)
                                    .and_then(|value| usize::try_from(value).ok())
                                    .unwrap_or(repeated_default)
                            });
                        (
                            number,
                            WireField {
                                kind,
                                repeated_max,
                                oneof_index: field.oneof_index,
                            },
                        )
                    })
                    .collect();
                WireMessage {
                    fields,
                    recursive: false,
                    recursive_component: None,
                    layout: None,
                    layout_anchor: false,
                    layout_role: None,
                }
            })
            .collect();
        let adjacency: Vec<Vec<usize>> = messages
            .iter()
            .map(|message| {
                message
                    .fields
                    .values()
                    .filter_map(|field| match field.kind {
                        WireKind::Message(child) => Some(child),
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        let reachability: Vec<HashSet<usize>> = (0..messages.len())
            .map(|start| reachable_messages(start, &adjacency))
            .collect();
        for index in 0..messages.len() {
            messages[index].recursive = adjacency[index]
                .iter()
                .any(|child| *child == index || reachability[*child].contains(&index));
        }
        let mut component = 0usize;
        for index in 0..messages.len() {
            if messages[index].recursive && messages[index].recursive_component.is_none() {
                for peer in 0..messages.len() {
                    if messages[peer].recursive
                        && reachability[index].contains(&peer)
                        && reachability[peer].contains(&index)
                    {
                        messages[peer].recursive_component = Some(component);
                    }
                }
                component += 1;
            }
        }

        let mut layout = 0usize;
        for anchor in 0..messages.len() {
            let Some(component) = messages[anchor].recursive_component else {
                continue;
            };
            let mut oneofs: HashMap<i32, Vec<usize>> = HashMap::new();
            for field in messages[anchor].fields.values() {
                if let (Some(oneof), WireKind::Message(child)) = (field.oneof_index, field.kind) {
                    oneofs.entry(oneof).or_default().push(child);
                }
            }
            let Some((pane, split)) = oneofs.values().find_map(|children| {
                if children.len() != 2 {
                    return None;
                }
                let same: Vec<usize> = children
                    .iter()
                    .copied()
                    .filter(|child| messages[*child].recursive_component == Some(component))
                    .collect();
                let outside: Vec<usize> = children
                    .iter()
                    .copied()
                    .filter(|child| messages[*child].recursive_component != Some(component))
                    .collect();
                (same.len() == 1 && outside.len() == 1).then_some((outside[0], same[0]))
            }) else {
                continue;
            };
            for message in &mut messages {
                if message.recursive_component == Some(component) {
                    message.layout = Some(layout);
                }
            }
            messages[pane].layout = Some(layout);
            messages[pane].layout_role = Some(LayoutRole::Pane);
            messages[split].layout_role = Some(LayoutRole::Split);
            messages[anchor].layout_anchor = true;
            layout += 1;
        }
        WireMetadata { messages, by_name }
    })
}

fn collect_wire_descriptors(
    prefix: &str,
    descriptors: &[DescriptorProto],
    messages: &mut Vec<(String, DescriptorProto)>,
) {
    for descriptor in descriptors {
        let full_name = format!(
            "{prefix}.{}",
            descriptor.name.as_deref().expect("message name")
        );
        messages.push((full_name.clone(), descriptor.clone()));
        collect_wire_descriptors(&full_name, &descriptor.nested_type, messages);
    }
}

fn reachable_messages(start: usize, adjacency: &[Vec<usize>]) -> HashSet<usize> {
    let mut reachable = HashSet::new();
    let mut stack = adjacency[start].clone();
    while let Some(message) = stack.pop() {
        if reachable.insert(message) {
            stack.extend(adjacency[message].iter().copied());
        }
    }
    reachable
}

fn protobuf_wire_limits(bytes: &[u8]) -> Result<(), LinkError> {
    protobuf_message_wire_limits(bytes, ".axis.link.v1.Envelope")
}

#[derive(Default)]
struct LayoutCounts {
    layout: usize,
    panes: usize,
    splits: usize,
}

fn protobuf_message_wire_limits(bytes: &[u8], root: &str) -> Result<(), LinkError> {
    let metadata = wire_metadata();
    let root = *metadata
        .by_name
        .get(root)
        .ok_or_else(|| LinkError::close(ErrorCode::ProtocolViolation))?;
    let mut layouts = Vec::new();
    let root_layout = metadata.messages[root].layout_anchor.then(|| {
        layouts.push(LayoutCounts {
            layout: metadata.messages[root]
                .layout
                .expect("layout anchor has layout"),
            ..LayoutCounts::default()
        });
        0
    });
    let root_recursive = metadata.messages[root]
        .recursive
        .then_some(vec![(root, 1usize)])
        .unwrap_or_default();
    let mut stack = vec![(bytes, root, root_recursive, root_layout, 0usize)];
    let mut known_embedded_messages = 0usize;
    let mut next_logical_message = 1usize;
    let mut singular_children = HashMap::<(usize, u32), usize>::new();
    let mut logical_layouts = HashMap::<usize, usize>::new();
    if let Some(layout) = root_layout {
        logical_layouts.insert(0, layout);
    }
    let mut repeated_counts = HashMap::<(usize, u32), usize>::new();
    while let Some((mut input, message_index, recursive_counts, layout_context, logical_message)) =
        stack.pop()
    {
        let message = &metadata.messages[message_index];
        while !input.is_empty() {
            let key = take_varint(&mut input)?;
            let field = key >> 3;
            if field == 0 || field > 0x1fff_ffff {
                return Err(LinkError::close(ErrorCode::ProtocolViolation));
            }
            let field_number = field as u32;
            let wire_type = key & 7;
            let Some(field) = message.fields.get(&field_number) else {
                skip_wire_value(&mut input, wire_type)?;
                continue;
            };
            let entries = match (field.kind, wire_type) {
                (WireKind::Varint, 0) => {
                    take_varint(&mut input)?;
                    1
                }
                (WireKind::Fixed64, 1) => {
                    take_bytes(&mut input, 8)?;
                    1
                }
                (WireKind::LengthDelimited, 2) => {
                    take_length_delimited(&mut input)?;
                    1
                }
                (WireKind::Fixed32, 5) => {
                    take_bytes(&mut input, 4)?;
                    1
                }
                (kind @ (WireKind::Varint | WireKind::Fixed64 | WireKind::Fixed32), 2)
                    if field.repeated_max.is_some() =>
                {
                    packed_entries(take_length_delimited(&mut input)?, kind)?
                }
                (WireKind::Message(child), 2) => {
                    let payload = take_length_delimited(&mut input)?;
                    let child_logical = if field.repeated_max.is_some() {
                        let logical = next_logical_message;
                        next_logical_message += 1;
                        logical
                    } else {
                        *singular_children
                            .entry((logical_message, field_number))
                            .or_insert_with(|| {
                                let logical = next_logical_message;
                                next_logical_message += 1;
                                logical
                            })
                    };
                    known_embedded_messages += 1;
                    if known_embedded_messages > MAX_KNOWN_EMBEDDED_MESSAGES {
                        return Err(LinkError::close(ErrorCode::ProtocolViolation));
                    }
                    let mut child_recursive = recursive_counts.clone();
                    if metadata.messages[child].recursive {
                        let count = child_recursive
                            .iter_mut()
                            .find(|(message, _)| *message == child)
                            .map(|(_, count)| {
                                *count += 1;
                                *count
                            })
                            .unwrap_or_else(|| {
                                child_recursive.push((child, 1));
                                1
                            });
                        if count > MAX_LAYOUT_DEPTH + 1 {
                            return Err(LinkError::close(ErrorCode::ProtocolViolation));
                        }
                    }
                    let child_layout = match layout_context {
                        Some(context)
                            if metadata.messages[child].layout == Some(layouts[context].layout) =>
                        {
                            logical_layouts.insert(child_logical, context);
                            Some(context)
                        }
                        _ if metadata.messages[child].layout_anchor => {
                            if let Some(context) = logical_layouts.get(&child_logical) {
                                Some(*context)
                            } else {
                                layouts.push(LayoutCounts {
                                    layout: metadata.messages[child]
                                        .layout
                                        .expect("layout anchor has layout"),
                                    ..LayoutCounts::default()
                                });
                                let context = layouts.len() - 1;
                                logical_layouts.insert(child_logical, context);
                                Some(context)
                            }
                        }
                        _ => None,
                    };
                    if let (Some(context), Some(role)) =
                        (child_layout, metadata.messages[child].layout_role)
                    {
                        match role {
                            LayoutRole::Pane => layouts[context].panes += 1,
                            LayoutRole::Split => layouts[context].splits += 1,
                        }
                        if layouts[context].panes > MAX_LAYOUT_PANES
                            || layouts[context].splits > MAX_LAYOUT_SPLITS
                            || layouts[context].panes + layouts[context].splits > MAX_LAYOUT_NODES
                        {
                            return Err(LinkError::close(ErrorCode::ProtocolViolation));
                        }
                    }
                    stack.push((payload, child, child_recursive, child_layout, child_logical));
                    1
                }
                _ => return Err(LinkError::close(ErrorCode::ProtocolViolation)),
            };
            if let Some(max) = field.repeated_max {
                let count = repeated_counts
                    .entry((logical_message, field_number))
                    .or_default();
                *count = count
                    .checked_add(entries)
                    .ok_or_else(|| LinkError::close(ErrorCode::ProtocolViolation))?;
                if *count > max {
                    return Err(LinkError::close(ErrorCode::ProtocolViolation));
                }
            }
        }
    }
    Ok(())
}

fn take_length_delimited<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], LinkError> {
    let len = usize::try_from(take_varint(input)?)
        .map_err(|_| LinkError::close(ErrorCode::ProtocolViolation))?;
    take_slice(input, len)
}

fn packed_entries(mut input: &[u8], kind: WireKind) -> Result<usize, LinkError> {
    match kind {
        WireKind::Varint => {
            let mut count = 0usize;
            while !input.is_empty() {
                take_varint(&mut input)?;
                count += 1;
            }
            Ok(count)
        }
        WireKind::Fixed64 if input.len().is_multiple_of(8) => Ok(input.len() / 8),
        WireKind::Fixed32 if input.len().is_multiple_of(4) => Ok(input.len() / 4),
        _ => Err(LinkError::close(ErrorCode::ProtocolViolation)),
    }
}

fn skip_wire_value(input: &mut &[u8], wire_type: u64) -> Result<(), LinkError> {
    match wire_type {
        0 => take_varint(input).map(|_| ()),
        1 => take_bytes(input, 8),
        2 => take_length_delimited(input).map(|_| ()),
        5 => take_bytes(input, 4),
        _ => Err(LinkError::close(ErrorCode::ProtocolViolation)),
    }
}

fn take_varint(input: &mut &[u8]) -> Result<u64, LinkError> {
    let mut value = 0u64;
    for shift in (0..70).step_by(7) {
        let byte = *input
            .first()
            .ok_or_else(|| LinkError::close(ErrorCode::ProtocolViolation))?;
        *input = &input[1..];
        if shift == 63 && byte > 1 {
            return Err(LinkError::close(ErrorCode::ProtocolViolation));
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(LinkError::close(ErrorCode::ProtocolViolation))
}

fn take_slice<'a>(input: &mut &'a [u8], len: usize) -> Result<&'a [u8], LinkError> {
    let (taken, rest) = input
        .split_at_checked(len)
        .ok_or_else(|| LinkError::close(ErrorCode::ProtocolViolation))?;
    *input = rest;
    Ok(taken)
}

fn take_bytes(input: &mut &[u8], len: usize) -> Result<(), LinkError> {
    take_slice(input, len).map(|_| ())
}

pub fn encode_frame(envelope: &Envelope) -> Result<Vec<u8>, LinkError> {
    let len = envelope.encoded_len();
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(LinkError::close(ErrorCode::ResourceExhausted));
    }
    let mut out = Vec::with_capacity(4 + len);
    out.extend_from_slice(&(len as u32).to_be_bytes());
    envelope.encode(&mut out).expect("Vec writes cannot fail");
    Ok(out)
}

#[derive(Clone, Debug)]
pub struct EnvelopeValidator {
    protocol_major: u32,
    protocol_minor: u32,
    server_instance_id: [u8; 16],
    attachment_id: [u8; 16],
    last_message_id: u64,
}

impl EnvelopeValidator {
    pub fn new(protocol_minor: u32, server_instance_id: [u8; 16], attachment_id: [u8; 16]) -> Self {
        Self {
            protocol_major: 1,
            protocol_minor,
            server_instance_id,
            attachment_id,
            last_message_id: 0,
        }
    }

    pub fn validate(&mut self, envelope: &Envelope) -> Result<(), LinkError> {
        if envelope.protocol_major != self.protocol_major
            || envelope.protocol_minor != self.protocol_minor
        {
            return Err(LinkError::close(ErrorCode::ProtocolViolation));
        }
        if envelope.server_instance_id.as_slice() != self.server_instance_id
            || envelope.attachment_id.as_slice() != self.attachment_id
        {
            return Err(LinkError::close(ErrorCode::ProtocolViolation));
        }
        if envelope.message_id == 0 || envelope.message_id <= self.last_message_id {
            return Err(LinkError::close(ErrorCode::ProtocolViolation));
        }
        let Some(body) = &envelope.body else {
            return Err(LinkError::close(ErrorCode::UnsupportedMessage));
        };
        let priority = Priority::try_from(envelope.priority)
            .map_err(|_| LinkError::close(ErrorCode::UnsupportedMessage))?;
        if priority == Priority::Unspecified || priority != body_priority(body) {
            return Err(LinkError::close(ErrorCode::ProtocolViolation));
        }
        if let Body::StreamData(data) = body {
            if data.stream_id == 0 {
                return Err(LinkError::close(ErrorCode::ProtocolViolation));
            }
        }
        self.last_message_id = envelope.message_id;
        Ok(())
    }

    pub fn last_message_id(&self) -> u64 {
        self.last_message_id
    }
}

pub fn body_priority(body: &Body) -> Priority {
    match body {
        Body::Ping(_)
        | Body::Pong(_)
        | Body::CapabilityGrant(_)
        | Body::CapabilityRevoke(_)
        | Body::ReconnectNonceIssue(_)
        | Body::ReconnectAccept(_)
        | Body::ReconnectResult(_)
        | Body::Drain(_)
        | Body::DrainReady(_)
        | Body::Detach(_)
        | Body::Close(_)
        | Body::ProtocolError(_)
        | Body::Cancel(_)
        | Body::StreamAbort(_) => Priority::Control,
        Body::Response(_)
        | Body::Snapshot(_)
        | Body::Delta(_)
        | Body::ResyncRequired(_)
        | Body::Subscribe(_)
        | Body::Request(_)
        | Body::ClientHello(_)
        | Body::ServerHello(_)
        | Body::ClientEffect(_)
        | Body::ClientEffectResult(_)
        | Body::ClientControlPlaneRequest(_)
        | Body::ClientControlPlaneResult(_)
        | Body::InputBatch(_)
        | Body::PresentationControl(_)
        | Body::HandoffPrepare(_)
        | Body::HandoffRestored(_)
        | Body::HandoffReady(_)
        | Body::HandoffCommit(_)
        | Body::HandoffOwned(_)
        | Body::HandoffAbort(_)
        | Body::ObservabilityEvent(_) => Priority::ResponseState,
        Body::StreamOpen(_)
        | Body::StreamAccept(_)
        | Body::StreamData(_)
        | Body::StreamCredit(_)
        | Body::StreamHalfClose(_)
        | Body::StreamFinish(_)
        | Body::StreamComplete(_) => Priority::Stream,
        Body::PresentationBaseline(_) | Body::PresentationFrame(_) => Priority::Presentation,
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum QueueClass {
    Control,
    ResponseState,
    Stream,
    Presentation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CoalesceKey {
    Ping,
    Pong,
    Credit(u64),
    State(i32),
    Presentation,
}

#[derive(Clone, Debug)]
pub struct Outbound {
    pub bytes: Vec<u8>,
    pub class: QueueClass,
    pub reserved: bool,
    pub coalesce: Option<CoalesceKey>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnqueueError {
    Full,
    HardClose,
}

/// Bounded WRR scheduler. Presentation is a separate latest-value slot.
pub struct OutboundScheduler {
    queues: [VecDeque<Outbound>; 3],
    presentation: Option<Outbound>,
    reliable_messages: usize,
    reliable_bytes: usize,
    reserve_messages: usize,
    reserve_bytes: usize,
    class: usize,
    remaining: usize,
    saturated_since_ms: Option<u64>,
}

impl Default for OutboundScheduler {
    fn default() -> Self {
        Self {
            queues: Default::default(),
            presentation: None,
            reliable_messages: 0,
            reliable_bytes: 0,
            reserve_messages: 0,
            reserve_bytes: 0,
            class: 0,
            remaining: 8,
            saturated_since_ms: None,
        }
    }
}

impl OutboundScheduler {
    pub fn enqueue(&mut self, item: Outbound, now_ms: u64) -> Result<(), EnqueueError> {
        if item.class == QueueClass::Presentation {
            if item.bytes.len() > MAX_FRAME_BYTES {
                return Err(EnqueueError::Full);
            }
            self.presentation = Some(item);
            return Ok(());
        }

        let old_location = item.coalesce.as_ref().and_then(|key| {
            self.queues.iter().enumerate().find_map(|(queue, items)| {
                items
                    .iter()
                    .position(|old| old.coalesce.as_ref() == Some(key))
                    .map(|position| (queue, position))
            })
        });
        let old = old_location.map(|(queue, position)| &self.queues[queue][position]);
        let old_bytes = old.map_or(0, |item| item.bytes.len());
        let old_reserved = old.is_some_and(|item| item.reserved);
        let messages = self.reliable_messages - usize::from(old.is_some()) + 1;
        let bytes = self
            .reliable_bytes
            .checked_sub(old_bytes)
            .and_then(|bytes| bytes.checked_add(item.bytes.len()));
        let reserve_messages =
            self.reserve_messages - usize::from(old_reserved) + usize::from(item.reserved);
        let reserve_bytes = self
            .reserve_bytes
            .checked_sub(if old_reserved { old_bytes } else { 0 })
            .and_then(|bytes| bytes.checked_add(if item.reserved { item.bytes.len() } else { 0 }));
        let regular_message_limit = MAX_RELIABLE_MESSAGES - CONTROL_RESERVE_MESSAGES;
        let regular_byte_limit = MAX_RELIABLE_BYTES - CONTROL_RESERVE_BYTES;

        let error = if item.reserved
            && (reserve_messages > CONTROL_RESERVE_MESSAGES
                || reserve_bytes.is_none_or(|bytes| bytes > CONTROL_RESERVE_BYTES))
        {
            Some(EnqueueError::HardClose)
        } else if !item.reserved
            && (messages > regular_message_limit
                || bytes.is_none_or(|bytes| bytes > regular_byte_limit))
        {
            self.saturated_since_ms.get_or_insert(now_ms);
            Some(EnqueueError::Full)
        } else if messages > MAX_RELIABLE_MESSAGES
            || bytes.is_none_or(|bytes| bytes > MAX_RELIABLE_BYTES)
        {
            Some(if item.reserved {
                EnqueueError::HardClose
            } else {
                EnqueueError::Full
            })
        } else {
            None
        };
        if let Some(error) = error {
            return Err(error);
        }

        if let Some((queue, position)) = old_location {
            self.queues[queue].remove(position);
        }
        self.reliable_messages = messages;
        self.reliable_bytes = bytes.expect("capacity checked");
        self.reserve_messages = reserve_messages;
        self.reserve_bytes = reserve_bytes.expect("capacity checked");
        let index = match item.class {
            QueueClass::Control => 0,
            QueueClass::ResponseState => 1,
            QueueClass::Stream => 2,
            QueueClass::Presentation => unreachable!(),
        };
        self.queues[index].push_back(item);
        Ok(())
    }

    pub fn pop(&mut self) -> Option<Outbound> {
        const WEIGHTS: [usize; 4] = [8, 4, 2, 1];
        // Include the exhausted current class plus one visit to every class.
        for _ in 0..5 {
            if self.remaining == 0 {
                self.class = (self.class + 1) % 4;
                self.remaining = WEIGHTS[self.class];
            }
            let item = if self.class == 3 {
                self.presentation.take()
            } else {
                self.queues[self.class].pop_front()
            };
            if let Some(item) = item {
                self.remaining -= 1;
                if item.class != QueueClass::Presentation {
                    self.remove_accounting(&item);
                }
                if self.reliable_messages < MAX_RELIABLE_MESSAGES - CONTROL_RESERVE_MESSAGES {
                    self.saturated_since_ms = None;
                }
                return Some(item);
            }
            self.remaining = 0;
        }
        None
    }

    fn remove_accounting(&mut self, item: &Outbound) {
        self.reliable_messages -= 1;
        self.reliable_bytes -= item.bytes.len();
        if item.reserved && self.reserve_messages > 0 {
            self.reserve_messages -= 1;
            self.reserve_bytes -= item.bytes.len();
        }
    }

    pub fn contains_coalesce(&self, key: &CoalesceKey) -> bool {
        self.queues
            .iter()
            .any(|queue| queue.iter().any(|item| item.coalesce.as_ref() == Some(key)))
            || self
                .presentation
                .as_ref()
                .is_some_and(|item| item.coalesce.as_ref() == Some(key))
    }

    pub fn remove_coalesce(&mut self, key: &CoalesceKey) -> bool {
        for queue in &mut self.queues {
            if let Some(position) = queue
                .iter()
                .position(|item| item.coalesce.as_ref() == Some(key))
            {
                if let Some(item) = queue.remove(position) {
                    self.remove_accounting(&item);
                    return true;
                }
            }
        }
        if self
            .presentation
            .as_ref()
            .is_some_and(|item| item.coalesce.as_ref() == Some(key))
        {
            self.presentation = None;
            return true;
        }
        false
    }

    pub fn remove_class(&mut self, class: QueueClass) {
        if class == QueueClass::Presentation {
            self.presentation = None;
            return;
        }
        let index = match class {
            QueueClass::Control => 0,
            QueueClass::ResponseState => 1,
            QueueClass::Stream => 2,
            QueueClass::Presentation => unreachable!(),
        };
        while let Some(item) = self.queues[index].pop_front() {
            self.remove_accounting(&item);
        }
    }

    pub fn reliable_usage(&self) -> (usize, usize) {
        (self.reliable_messages, self.reliable_bytes)
    }
    pub fn reserve_usage(&self) -> (usize, usize) {
        (self.reserve_messages, self.reserve_bytes)
    }
    pub fn should_close_slow_consumer(&self, now_ms: u64) -> bool {
        self.saturated_since_ms.is_some_and(|since| {
            now_ms.saturating_sub(since) >= SLOW_CONSUMER_TIMEOUT.as_millis() as u64
        })
    }
}

#[derive(Clone, Default)]
pub struct Admission {
    requests: HashSet<u64>,
    ports: HashSet<u64>,
    clients: HashSet<u64>,
}

impl Admission {
    pub fn request(&mut self, id: u64) -> bool {
        admit(&mut self.requests, id, MAX_REQUESTS)
    }
    pub fn port(&mut self, id: u64) -> bool {
        admit(&mut self.ports, id, MAX_PORTS)
    }
    pub fn client(&mut self, id: u64) -> bool {
        admit(&mut self.clients, id, MAX_CLIENTS)
    }
    pub fn release_request(&mut self, id: u64) -> bool {
        self.requests.remove(&id)
    }
    pub fn release_port(&mut self, id: u64) -> bool {
        self.ports.remove(&id)
    }
    pub fn release_client(&mut self, id: u64) -> bool {
        self.clients.remove(&id)
    }
    pub fn usage(&self) -> (usize, usize, usize, usize) {
        (self.requests.len(), 0, self.ports.len(), self.clients.len())
    }
}
fn admit(ids: &mut HashSet<u64>, id: u64, limit: usize) -> bool {
    id != 0 && ids.len() < limit && ids.insert(id)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FakeClock {
    now_ms: u64,
}
impl FakeClock {
    pub fn now_ms(&self) -> u64 {
        self.now_ms
    }
    pub fn advance(&mut self, duration: Duration) {
        self.now_ms = self.now_ms.saturating_add(duration.as_millis() as u64);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LivenessAction {
    None,
    Ping,
    Close,
}
pub struct Liveness {
    last_rx_ms: u64,
    ping_sent_ms: Option<u64>,
}
impl Liveness {
    pub fn new(now_ms: u64) -> Self {
        Self {
            last_rx_ms: now_ms,
            ping_sent_ms: None,
        }
    }
    pub fn received(&mut self, now_ms: u64) {
        self.last_rx_ms = now_ms;
        self.ping_sent_ms = None;
    }
    pub fn poll(&mut self, now_ms: u64) -> LivenessAction {
        if let Some(sent) = self.ping_sent_ms {
            if now_ms.saturating_sub(sent) >= PONG_TIMEOUT.as_millis() as u64 {
                return LivenessAction::Close;
            }
            return LivenessAction::None;
        }
        if now_ms.saturating_sub(self.last_rx_ms) >= IDLE_PING.as_millis() as u64 {
            self.ping_sent_ms = Some(now_ms);
            LivenessAction::Ping
        } else {
            LivenessAction::None
        }
    }
}

#[derive(Clone)]
pub struct MemoryAttachment {
    validator: EnvelopeValidator,
    pub admission: Admission,
}
impl MemoryAttachment {
    pub fn new(protocol_minor: u32, server_instance_id: [u8; 16], attachment_id: [u8; 16]) -> Self {
        Self {
            validator: EnvelopeValidator::new(protocol_minor, server_instance_id, attachment_id),
            admission: Admission::default(),
        }
    }
    pub fn validate(&mut self, envelope: &Envelope) -> Result<(), LinkError> {
        self.validator.validate(envelope)
    }
    pub fn last_message_id(&self) -> u64 {
        self.validator.last_message_id()
    }
    pub fn snapshot(&self) -> Self {
        self.clone()
    }
    pub fn restore(snapshot: Self) -> Self {
        snapshot
    }
}

/// Deterministic in-memory byte transport; callers choose fragmentation and delivery rate.
#[derive(Default)]
pub struct MemoryEndpoint {
    incoming: VecDeque<Vec<u8>>,
    connected: bool,
}
impl MemoryEndpoint {
    pub fn pair() -> (Self, Self) {
        (
            Self {
                connected: true,
                ..Self::default()
            },
            Self {
                connected: true,
                ..Self::default()
            },
        )
    }
    pub fn send_to(&self, peer: &mut Self, bytes: &[u8], fragments: &[usize]) -> bool {
        if !self.connected || !peer.connected {
            return false;
        }
        let mut offset = 0;
        for &size in fragments {
            let end = (offset + size).min(bytes.len());
            if end > offset {
                peer.incoming.push_back(bytes[offset..end].to_vec());
            }
            offset = end;
        }
        if offset < bytes.len() {
            peer.incoming.push_back(bytes[offset..].to_vec());
        }
        true
    }
    pub fn recv(&mut self) -> Option<Vec<u8>> {
        self.incoming.pop_front()
    }
    pub fn disconnect(&mut self) {
        self.connected = false;
    }
    pub fn reconnect(&mut self) {
        self.connected = true;
    }
    pub fn truncate_last(&mut self, bytes: usize) {
        if let Some(last) = self.incoming.back_mut() {
            last.truncate(last.len().saturating_sub(bytes));
        }
    }
    pub fn duplicate_last(&mut self) {
        if let Some(last) = self.incoming.back().cloned() {
            self.incoming.push_back(last);
        }
    }
    pub fn pending_fragments(&self) -> usize {
        self.incoming.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire_varint(mut value: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            bytes.push(byte);
            if value == 0 {
                return bytes;
            }
        }
    }

    fn wire_field(field: u32, wire_type: u8, payload: Vec<u8>) -> Vec<u8> {
        let mut wire = wire_varint((u64::from(field) << 3) | u64::from(wire_type));
        wire.extend(payload);
        wire
    }

    fn length_delimited(field: u32, payload: Vec<u8>) -> Vec<u8> {
        let mut length = wire_varint(payload.len() as u64);
        length.extend(payload);
        wire_field(field, 2, length)
    }

    fn layout_tree(leaves: usize) -> Vec<u8> {
        if leaves == 1 {
            return length_delimited(1, Vec::new());
        }
        let first = leaves / 2;
        let branch = [
            length_delimited(6, layout_tree(first)),
            length_delimited(7, layout_tree(leaves - first)),
        ]
        .concat();
        length_delimited(2, branch)
    }

    fn unary_split_tree(splits: usize) -> Vec<u8> {
        let mut node = length_delimited(1, Vec::new());
        for _ in 0..splits {
            node = length_delimited(2, length_delimited(6, node));
        }
        node
    }

    fn api_layout_tree(leaves: usize) -> Vec<u8> {
        if leaves == 1 {
            return length_delimited(1, Vec::new());
        }
        let first = leaves / 2;
        let split = [
            length_delimited(2, api_layout_tree(first)),
            length_delimited(4, api_layout_tree(leaves - first)),
        ]
        .concat();
        length_delimited(2, split)
    }

    fn api_unary_split_tree(splits: usize) -> Vec<u8> {
        let mut node = length_delimited(1, Vec::new());
        for _ in 0..splits {
            node = length_delimited(2, length_delimited(2, node));
        }
        node
    }

    fn layout_state(flat_panes: usize, flat_splits: usize, root: Vec<u8>) -> Vec<u8> {
        let mut bytes = length_delimited(7, root);
        for _ in 0..flat_panes {
            bytes.extend(length_delimited(8, Vec::new()));
        }
        for _ in 0..flat_splits {
            bytes.extend(length_delimited(9, Vec::new()));
        }
        bytes
    }

    #[test]
    fn descriptor_analysis_finds_both_recursive_layout_sccs() {
        let metadata = wire_metadata();
        for name in [
            ".axis.link.v1.PaneLayoutNode",
            ".axis.link.v1.PaneLayoutBranch",
            ".axis.link.v1.ApiRequestLayoutNode",
            ".axis.link.v1.ApiRequestLayoutNodeSplit",
        ] {
            let message = &metadata.messages[metadata.by_name[name]];
            assert!(message.recursive, "{name}");
            assert!(message.recursive_component.is_some(), "{name}");
        }
    }

    #[test]
    fn recursive_wire_depth_is_rejected_iteratively_for_both_layout_types() {
        for (root, split_child) in [
            (".axis.link.v1.PaneLayoutNode", 6),
            (".axis.link.v1.ApiRequestLayoutNode", 2),
        ] {
            let mut node = length_delimited(1, Vec::new());
            for _ in 0..MAX_LAYOUT_DEPTH {
                node = length_delimited(2, length_delimited(split_child, node));
            }
            protobuf_message_wire_limits(&node, root).unwrap();
            node = length_delimited(2, length_delimited(split_child, node));
            let error = protobuf_message_wire_limits(&node, root).unwrap_err();
            assert_eq!(error.fatality, Fatality::Close);
            assert_eq!(error.code, ErrorCode::ProtocolViolation);
        }
    }

    #[test]
    fn wire_preflight_counts_flat_lists_and_tree_nodes_independently() {
        let root = ".axis.link.v1.PaneLayoutState";
        protobuf_message_wire_limits(&layout_state(24, 23, layout_tree(24)), root).unwrap();
        assert!(
            protobuf_message_wire_limits(&layout_state(25, 23, layout_tree(24)), root,).is_err()
        );
        assert!(
            protobuf_message_wire_limits(&layout_state(24, 24, layout_tree(24)), root,).is_err()
        );
        assert!(
            protobuf_message_wire_limits(&layout_state(24, 23, layout_tree(25)), root,).is_err()
        );
        assert!(
            protobuf_message_wire_limits(&layout_state(24, 23, unary_split_tree(24)), root,)
                .is_err()
        );
        let nodes_48 = [layout_tree(24), length_delimited(2, Vec::new())].concat();
        assert!(protobuf_message_wire_limits(&layout_state(24, 23, nodes_48), root,).is_err());

        let api_root = ".axis.link.v1.ApiRequestLayoutNode";
        protobuf_message_wire_limits(&api_layout_tree(24), api_root).unwrap();
        assert!(protobuf_message_wire_limits(&api_layout_tree(25), api_root).is_err());
        assert!(protobuf_message_wire_limits(&api_unary_split_tree(24), api_root).is_err());
        let api_nodes_48 = [api_layout_tree(24), length_delimited(2, Vec::new())].concat();
        assert!(protobuf_message_wire_limits(&api_nodes_48, api_root).is_err());
    }

    #[test]
    fn wire_preflight_handles_nested_maps_packed_scalars_and_unknowns() {
        let entry = [
            length_delimited(1, b"KEY".to_vec()),
            length_delimited(2, b"VALUE".to_vec()),
        ]
        .concat();
        let pane = |entries: usize| {
            let mut pane = Vec::new();
            for _ in 0..entries {
                pane.extend(length_delimited(3, entry.clone()));
            }
            length_delimited(1, pane)
        };
        protobuf_message_wire_limits(&pane(64), ".axis.link.v1.ApiRequestLayoutNode").unwrap();
        assert!(
            protobuf_message_wire_limits(&pane(65), ".axis.link.v1.ApiRequestLayoutNode",).is_err()
        );
        protobuf_message_wire_limits(
            &[pane(32), pane(32)].concat(),
            ".axis.link.v1.ApiRequestLayoutNode",
        )
        .unwrap();
        assert!(protobuf_message_wire_limits(
            &[pane(32), pane(33)].concat(),
            ".axis.link.v1.ApiRequestLayoutNode",
        )
        .is_err());

        protobuf_message_wire_limits(
            &length_delimited(2, vec![0; 64]),
            ".axis.link.v1.DrainReady",
        )
        .unwrap();
        assert!(protobuf_message_wire_limits(
            &length_delimited(2, vec![0; 65]),
            ".axis.link.v1.DrainReady",
        )
        .is_err());

        let unknown = length_delimited(250, vec![0xff, 0xff]);
        protobuf_message_wire_limits(&unknown, ".axis.link.v1.Envelope").unwrap();
        assert!(protobuf_message_wire_limits(
            &wire_field(250, 2, vec![5, 1]),
            ".axis.link.v1.Envelope",
        )
        .is_err());
    }

    #[test]
    fn wire_preflight_rejects_groups_wrong_wire_types_and_known_node_exhaustion() {
        for wire in [3, 4] {
            let error = protobuf_message_wire_limits(
                &wire_field(1, wire, Vec::new()),
                ".axis.link.v1.Envelope",
            )
            .unwrap_err();
            assert_eq!(error.code, ErrorCode::ProtocolViolation);
        }
        assert!(protobuf_message_wire_limits(
            &wire_field(1, 5, vec![0; 4]),
            ".axis.link.v1.Envelope",
        )
        .is_err());

        let child = length_delimited(20, Vec::new());
        let mut excessive = Vec::with_capacity(child.len() * (MAX_KNOWN_EMBEDDED_MESSAGES + 1));
        for _ in 0..=MAX_KNOWN_EMBEDDED_MESSAGES {
            excessive.extend_from_slice(&child);
        }
        assert!(protobuf_message_wire_limits(&excessive, ".axis.link.v1.Envelope").is_err());
    }

    fn envelope(id: u64, body: Body) -> Envelope {
        Envelope {
            protocol_major: 1,
            protocol_minor: 0,
            server_instance_id: vec![1; 16],
            attachment_id: vec![2; 16],
            message_id: id,
            priority: body_priority(&body).into(),
            body: Some(body),
        }
    }
    fn ping(id: u64) -> Envelope {
        envelope(id, Body::Ping(generated::Ping { token: id }))
    }
    fn item(class: QueueClass, size: usize) -> Outbound {
        Outbound {
            bytes: vec![0; size],
            class,
            reserved: false,
            coalesce: None,
        }
    }

    #[test]
    fn codec_handles_fragmented_and_coalesced_frames() {
        let a = encode_frame(&ping(1)).unwrap();
        let b = encode_frame(&ping(2)).unwrap();
        let mut decoder = FrameDecoder::default();
        assert!(decoder.push(&a[..2]).unwrap().is_empty());
        let mut rest = a[2..].to_vec();
        rest.extend_from_slice(&b);
        let frames = decoder.push(&rest).unwrap();
        assert_eq!(
            frames.iter().map(|f| f.message_id).collect::<Vec<_>>(),
            [1, 2]
        );
        decoder.finish().unwrap();
    }

    #[test]
    fn deterministic_fragmentation_corpus_roundtrips() {
        for payloads in 1..=32 {
            let wire = (1..=payloads)
                .flat_map(|id| encode_frame(&ping(id)).unwrap())
                .collect::<Vec<_>>();
            for stride in 1..=17 {
                let mut decoder = FrameDecoder::default();
                let mut decoded = Vec::new();
                for chunk in wire.chunks(stride) {
                    decoded.extend(decoder.push(chunk).unwrap());
                }
                decoder.finish().unwrap();
                assert_eq!(decoded.len(), payloads as usize);
                assert_eq!(decoded.last().unwrap().message_id, payloads);
            }
        }
    }

    #[test]
    fn codec_rejects_lengths_before_body_allocation_and_truncation() {
        let mut decoder = FrameDecoder::default();
        assert_eq!(
            decoder.push(&0u32.to_be_bytes()).unwrap_err().code,
            ErrorCode::ProtocolViolation
        );
        let mut decoder = FrameDecoder::default();
        let err = decoder
            .push(&((MAX_FRAME_BYTES + 1) as u32).to_be_bytes())
            .unwrap_err();
        assert_eq!(err.fatality, Fatality::CloseNoDrain);
        assert_eq!(decoder.buffered_bytes(), 4);
        let mut decoder = FrameDecoder::default();
        decoder.push(&5u32.to_be_bytes()).unwrap();
        assert_eq!(
            decoder.finish().unwrap_err().code,
            ErrorCode::ProtocolViolation
        );
    }

    #[test]
    fn malformed_and_newer_missing_body_are_fatal() {
        let mut decoder = FrameDecoder::default();
        assert_eq!(
            decoder.push(&[0, 0, 0, 1, 0xff]).unwrap_err().code,
            ErrorCode::ProtocolViolation
        );
        let mut validator = EnvelopeValidator::new(0, [1; 16], [2; 16]);
        let mut missing = ping(1);
        missing.body = None;
        assert_eq!(
            validator.validate(&missing).unwrap_err().code,
            ErrorCode::UnsupportedMessage
        );
    }

    #[test]
    fn semantic_validation_freezes_version_identity_and_sequence() {
        for mutate in 0..6 {
            let mut e = ping(1);
            match mutate {
                0 => e.protocol_major = 2,
                1 => e.protocol_minor = 1,
                2 => e.server_instance_id = vec![1; 15],
                3 => e.attachment_id = vec![3; 16],
                4 => e.message_id = 0,
                _ => e.priority = 0,
            }
            assert!(EnvelopeValidator::new(0, [1; 16], [2; 16])
                .validate(&e)
                .is_err());
        }
        let mut v = EnvelopeValidator::new(0, [1; 16], [2; 16]);
        v.validate(&ping(2)).unwrap();
        assert!(v.validate(&ping(2)).is_err());
        assert!(v.validate(&ping(1)).is_err());
    }

    #[test]
    fn admission_limits_release_and_readmit_are_exact() {
        let mut a = Admission::default();
        for id in 1..=MAX_REQUESTS as u64 {
            assert!(a.request(id));
        }
        assert!(!a.request(MAX_REQUESTS as u64 + 1));
        for id in 1..=MAX_PORTS as u64 {
            assert!(a.port(id));
        }
        assert!(!a.port(MAX_PORTS as u64 + 1));
        for id in 1..=MAX_CLIENTS as u64 {
            assert!(a.client(id));
        }
        assert!(!a.client(MAX_CLIENTS as u64 + 1));
        assert!(a.release_request(1));
        assert!(!a.release_request(1));
        assert!(a.request(MAX_REQUESTS as u64 + 1));
        assert!(a.release_port(1));
        assert!(!a.release_port(1));
        assert!(a.port(MAX_PORTS as u64 + 1));
        assert!(a.release_client(1));
        assert!(!a.release_client(1));
        assert!(a.client(MAX_CLIENTS as u64 + 1));
    }

    #[test]
    fn saturated_coalescing_replaces_atomically_without_spending_reserve() {
        for key in [
            CoalesceKey::Ping,
            CoalesceKey::Pong,
            CoalesceKey::Credit(1),
            CoalesceKey::State(1),
        ] {
            for replacement in [1, 8, 9] {
                let mut q = OutboundScheduler::default();
                let mut old = item(QueueClass::Control, 8);
                old.coalesce = Some(key.clone());
                old.bytes[0] = 1;
                q.enqueue(old, 0).unwrap();
                for _ in 1..(MAX_RELIABLE_MESSAGES - CONTROL_RESERVE_MESSAGES) {
                    q.enqueue(item(QueueClass::Stream, 1), 0).unwrap();
                }
                let before_reserve = q.reserve_usage();
                let mut new = item(QueueClass::Control, replacement);
                new.coalesce = Some(key.clone());
                new.bytes[0] = 2;
                assert_eq!(q.enqueue(new, 1), Ok(()));
                assert_eq!(q.pop().unwrap().bytes[0], 2);
                assert_eq!(q.reserve_usage(), before_reserve);

                q.enqueue(item(QueueClass::Presentation, 8), 1).unwrap();
                q.enqueue(item(QueueClass::Presentation, 9), 1).unwrap();
                assert_eq!(q.presentation.as_ref().unwrap().bytes.len(), 9);
            }
        }

        let mut q = OutboundScheduler::default();
        let mut old = item(QueueClass::Control, 8);
        old.coalesce = Some(CoalesceKey::Ping);
        old.bytes[0] = 1;
        q.enqueue(old, 0).unwrap();
        let mut too_large = item(
            QueueClass::Control,
            MAX_RELIABLE_BYTES - CONTROL_RESERVE_BYTES + 1,
        );
        too_large.coalesce = Some(CoalesceKey::Ping);
        assert_eq!(q.enqueue(too_large, 1), Err(EnqueueError::Full));
        assert_eq!(q.pop().unwrap().bytes[0], 1);
    }

    #[test]
    fn queue_bounds_reserve_coalescing_and_hard_close_without_enqueue() {
        let mut q = OutboundScheduler::default();
        for _ in 0..(MAX_RELIABLE_MESSAGES - CONTROL_RESERVE_MESSAGES) {
            q.enqueue(item(QueueClass::Stream, 1), 0).unwrap();
        }
        assert_eq!(
            q.enqueue(item(QueueClass::Stream, 1), 0),
            Err(EnqueueError::Full)
        );
        for _ in 0..CONTROL_RESERVE_MESSAGES {
            let mut x = item(QueueClass::Control, 1);
            x.reserved = true;
            q.enqueue(x, 0).unwrap();
        }
        let before = q.reliable_usage();
        let mut x = item(QueueClass::Control, 1);
        x.reserved = true;
        assert_eq!(q.enqueue(x, 0), Err(EnqueueError::HardClose));
        assert_eq!(q.reliable_usage(), before);
        let mut q = OutboundScheduler::default();
        for token in 0..20 {
            let mut x = item(QueueClass::Control, 8);
            x.coalesce = Some(CoalesceKey::Ping);
            x.bytes[0] = token;
            q.enqueue(x, 0).unwrap();
        }
        assert_eq!(q.reliable_usage(), (1, 8));
        assert_eq!(q.pop().unwrap().bytes[0], 19);
        q.enqueue(item(QueueClass::Presentation, 4), 0).unwrap();
        q.enqueue(item(QueueClass::Presentation, 5), 0).unwrap();
        while q.pop().is_some() {}
        assert_eq!(q.reliable_usage(), (0, 0));
    }

    #[test]
    fn weighted_round_robin_has_exact_cycle_and_no_starvation() {
        let mut q = OutboundScheduler::default();
        for _ in 0..16 {
            q.enqueue(item(QueueClass::Control, 1), 0).unwrap();
        }
        for _ in 0..8 {
            q.enqueue(item(QueueClass::ResponseState, 1), 0).unwrap();
        }
        for _ in 0..4 {
            q.enqueue(item(QueueClass::Stream, 1), 0).unwrap();
        }
        q.enqueue(item(QueueClass::Presentation, 1), 0).unwrap();
        let classes = (0..15).map(|_| q.pop().unwrap().class).collect::<Vec<_>>();
        assert_eq!(
            classes
                .iter()
                .filter(|&&c| c == QueueClass::Control)
                .count(),
            8
        );
        assert_eq!(
            classes
                .iter()
                .filter(|&&c| c == QueueClass::ResponseState)
                .count(),
            4
        );
        assert_eq!(
            classes.iter().filter(|&&c| c == QueueClass::Stream).count(),
            2
        );
        assert_eq!(
            classes
                .iter()
                .filter(|&&c| c == QueueClass::Presentation)
                .count(),
            1
        );
    }

    #[test]
    fn control_flood_and_bidirectional_saturation_preserve_progress() {
        for _side in 0..2 {
            let mut q = OutboundScheduler::default();
            for _ in 0..200 {
                q.enqueue(item(QueueClass::Control, 1), 0).unwrap();
            }
            for _ in 0..20 {
                q.enqueue(item(QueueClass::Stream, 1), 0).unwrap();
            }
            assert!((0..15).any(|_| q.pop().is_some_and(|x| x.class == QueueClass::Stream)));
        }
    }

    #[test]
    fn fake_time_drives_liveness_and_slow_consumer() {
        let mut clock = FakeClock::default();
        let mut live = Liveness::new(clock.now_ms());
        clock.advance(IDLE_PING - Duration::from_millis(1));
        assert_eq!(live.poll(clock.now_ms()), LivenessAction::None);
        clock.advance(Duration::from_millis(1));
        assert_eq!(live.poll(clock.now_ms()), LivenessAction::Ping);
        clock.advance(PONG_TIMEOUT);
        assert_eq!(live.poll(clock.now_ms()), LivenessAction::Close);
        let mut q = OutboundScheduler::default();
        for _ in 0..(MAX_RELIABLE_MESSAGES - CONTROL_RESERVE_MESSAGES) {
            q.enqueue(item(QueueClass::Stream, 1), 0).unwrap();
        }
        assert_eq!(
            q.enqueue(item(QueueClass::Stream, 1), 0),
            Err(EnqueueError::Full)
        );
        assert!(!q.should_close_slow_consumer(29_999));
        assert!(q.should_close_slow_consumer(30_000));
    }

    #[test]
    fn exact_max_frame_is_valid_and_max_plus_one_rejects_before_allocation() {
        let body = Body::StreamData(generated::StreamData {
            stream_id: 1,
            offset: 0,
            data: vec![0; MAX_FRAME_BYTES - 64],
        });
        let mut exact = envelope(1, body);
        loop {
            let len = exact.encoded_len();
            if len == MAX_FRAME_BYTES {
                break;
            }
            let Body::StreamData(data) = exact.body.as_mut().unwrap() else {
                unreachable!()
            };
            if len < MAX_FRAME_BYTES {
                data.data.push(0);
            } else {
                data.data.pop();
            }
        }
        assert_eq!(encode_frame(&exact).unwrap().len(), MAX_FRAME_BYTES + 4);

        let mut decoder = FrameDecoder::default();
        let err = decoder
            .push(&((MAX_FRAME_BYTES + 1) as u32).to_be_bytes())
            .unwrap_err();
        assert_eq!(err.fatality, Fatality::CloseNoDrain);
        assert_eq!(decoder.buffered_bytes(), 4);
        assert_eq!(decoder.expected_frame_bytes(), None);
    }

    #[test]
    fn reconnect_snapshot_restores_sequence_and_admission() {
        let mut harness = MemoryAttachment::new(0, [1; 16], [2; 16]);
        harness.validate(&ping(7)).unwrap();
        assert!(harness.admission.client(1));
        assert!(harness.admission.port(1));

        let mut restored = MemoryAttachment::restore(harness.snapshot());
        assert_eq!(restored.last_message_id(), 7);
        assert_eq!(restored.admission.usage(), (0, 0, 1, 1));
        assert!(restored.validate(&ping(7)).is_err());
        restored.validate(&ping(8)).unwrap();
    }

    #[test]
    fn memory_harness_faults_are_deterministic() {
        let (a, mut b) = MemoryEndpoint::pair();
        let frame = encode_frame(&ping(1)).unwrap();
        assert!(a.send_to(&mut b, &frame, &[1, 2, 3]));
        assert_eq!(b.pending_fragments(), 4);
        b.duplicate_last();
        assert_eq!(b.pending_fragments(), 5);
        b.truncate_last(1);
        while b.recv().is_some() {}
        b.disconnect();
        assert!(!a.send_to(&mut b, &frame, &[]));
        b.reconnect();
        assert!(a.send_to(&mut b, &frame, &[]));
    }
}
