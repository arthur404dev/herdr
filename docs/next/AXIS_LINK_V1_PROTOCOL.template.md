# Axis Link v1 protocol contract

Status: **ratification candidate; unreleased; production runtime inactive**
Authoritative wire schema: `proto/axis_link_v1.proto` plus its closed generated API companion `proto/axis_link_v1_api.proto` (`axis.link.v1`)
Machine policy/matrices: `proto/axis_link_v1_contract.json`

This document and its generated tables are the complete Axis Link v1 contract. The plan normative appendix wins over historical behavior. Changing a field, reservation, enum, limit, grant, matrix, bootstrap template, or update rule after approval returns the plan to draft and requires explicit reapproval.

## Scope and architecture invariant

Axis Link is the sole application protocol between one Axis runtime server and any Axis client. Local Unix sockets, the Windows owner-restricted local carrier, OpenSSH, and NetBird carry identical Link bytes and contain no feature semantics. Link v1 has one ordered carrier and no auxiliary feature lane.

The only non-Link protocol exceptions are:

1. local server-to-server replacement handoff using Unix descriptor passing for PTYs and quiesced Link sockets; and
2. finite install-only bootstrap when the canonical endpoint is absent or Link negotiation proves incompatible.

There is no Link-to-legacy adapter, runtime fallback, public JSON socket, feature TCP gateway, generic remote shell, dynamic operation, `Any`, arbitrary JSON payload, caller destination path, or feature-owned framing. `AXIS_SOCKET_PATH` is the sole endpoint override; `AXIS_CLIENT_SOCKET_PATH` and every derived client/API socket are deleted. Normal builds compile committed generated files and never run protoc or modify the tree. Axis Link is the active runtime client/server protocol.

## Wire framing and envelope

* Frame: 4-byte big-endian unsigned length followed by exactly one Protobuf `Envelope`.
* Length excludes the prefix and is `1..=1,048,576` bytes. An oversized prefix is rejected before allocation and is not drained.
* `protocol_major=1`; the negotiated major/minor freeze after `ServerHello`.
* `server_instance_id` and `attachment_id` are exactly 16 bytes. They are empty only on the first `ClientHello`; `ServerHello` and every later envelope carry both.
* `message_id` is nonzero and strictly sender-monotonic per attachment. It is only anti-replay/order identity.
* `Request.request_id` is the sole correlation key. `Response` and `Cancel` carry it; there is no envelope reply ID.
* One transport writer uses weighted round-robin weights 8 control, 4 response/state, 2 stream, 1 presentation.
* Protobuf unknown optional fields are ignored within the negotiated compatible minor. Missing/unknown bodies or semantic enum/oneof values follow the generated failure matrix.

## Handshake, principal, role, and activation

`ClientHello` is the only legal first body. It advertises product/build/target/protocol range, client instance, requested role, supported capabilities, and presentation encodings. These are compatibility/routing facts, never authority.

Authority comes only from server-side transport evidence:

* Linux/macOS verifies owner-only Unix socket mode and peer UID credentials.
* Windows verifies the expected user SID and endpoint ACL.
* OpenSSH/NetBird authenticates the OS account whose local bridge reaches the same canonical endpoint.

`ServerHello` assigns the logical server instance and attachment IDs, reports process epoch/session/limits/principal, and grants the intersection of supported capabilities and the compile-time role matrix. Principal, role, grants, version, limits, and presentation encoding freeze for the attachment. Grants are default-deny and non-delegable. A request is authorized only when the attachment is ACTIVE, its frozen role is listed on the operation row, the operation's exact capability is currently granted, and the operation domain is granted to that role. Stream admission likewise requires ACTIVE state, the exact purpose/direction role row, its capability, and the role stream-purpose grant. Every conjunct is mandatory; broad AUTOMATION capabilities do not grant FULL_APP-only title, notification, browser, clipboard, or graphics effects.

The attachment state machine is `NEW -> NEGOTIATING -> PROVISIONAL|ACTIVE -> DRAINING -> CLOSED`. Named reconnect enters `PROVISIONAL`; it cannot issue operations, receive effectful grants, subscribe, or open streams. One centralized `activate_attachment` transition installs grants/subscriptions, sends complete snapshots, and enables requests/streams exactly once.

## Reconnect nonce

A reconnect nonce is exactly 32 random bytes from the OS CSPRNG. It is issued only by an active authenticated attachment or server-directed replacement, sent only inside encrypted Link, retained in memory only, redacted, and expires after 30 seconds. It is bound to principal UID/SID, client instance ID, role, session ID, destination server lineage, and requested target context. Atomic consume has one winner; concurrent losers fail. Reject/expiry closes the provisional attachment and removes provisional grants. A successful replacement invalidates unused nonces unless an immutable handoff manifest explicitly transfers them. Transfer uses `TransferableReconnectNonce`: every nonce is unique, names exactly one issuer attachment present in the same manifest, and repeats the frozen principal that must byte-match that attachment. Client instance, role, session, lineage, and target bindings must also match; orphan, duplicate, or principal-mismatched nonces reject the entire handoff.

## Pane geometry and directional semantics

Pane coordinates are unsigned terminal cells relative to the tab's outer-area origin. Every rectangle is half-open `[x,x+width) × [y,y+height)`, has nonzero width/height, and must pass checked `u32` addition. `outer_rectangle` includes pane chrome; `content_rectangle` excludes it, is contained by it, and its width/height equal `Dimensions`. `SPLIT_AXIS_HORIZONTAL` maps legacy ratatui `Direction::Horizontal`: first/second are left/right and divide x. `SPLIT_AXIS_VERTICAL` maps `Direction::Vertical`: first/second are top/bottom and divide y.

`ratio_basis_points` is the first child's split-axis span divided by the parent span, is `1..=9999`, and the second child receives the remainder. Paths are root-to-node bits (`false` first, `true` second); root is empty and depth is at most 16. A layout has 1..=24 panes and at most 23 splits/47 total nodes. Root is authoritative; `panes` is exact DFS leaf order with `order=0..n-1`, and `splits` is exact preorder. IDs, paths, rectangles, axes, and ratios must match root exactly. When zoomed, root/lists still describe the complete unzoomed tree; `zoomed_pane_id` exists, equals `focused_pane_id`, and names the sole pane presented in `content_area`.

Directional neighbor/focus/resize considers only rectangles overlapping the source on the orthogonal axis. The deterministic tie-break is smallest forward-axis gap, then largest orthogonal overlap, then smallest center distance, then lowest DFS order. All geometry/list/tree/zoom constraints are validated before handler use and on typed geometry results.

## Requests, responses, errors, cancellation, and idempotency

At most 128 requests are active per attachment. `request_id` is nonzero and unique among them. Deadline is relative to receipt and capped at 30 seconds or the smaller operation-table bound. Each operation has one exact capability, argument oneof arm, result code, affected domain, idempotency declaration, and commit point.

Cancellation races resolve at the server commit point. If a deadline is already elapsed when its timer or a `Cancel` is dequeued, `DEADLINE_EXCEEDED` wins; otherwise a dequeued `Cancel` before commit wins with `CANCELLED`. Once the commit/snapshot fence linearizes, neither can replace the exact real result, which has `committed=true`. Exactly one terminal result is recorded. Late cancellation, deadline, and handler results are ignored and audited. Non-idempotent work never replays after disconnect. Requests on PROVISIONAL and DRAINING attachments are never admitted and receive correlated `FAILED_PRECONDITION` and `UNAVAILABLE` responses respectively.

Idempotency keys are permitted only where the operation table says idempotent. They are scoped to logical server instance, principal, operation, and key; retained 10 minutes; capped at 1,024 entries per principal. Reuse with a different payload is `CONFLICT`.

`Error` has stable symbolic `code` and detail under 1 KiB. Detail never includes nonces, capability material, clipboard/file content, URL query/fragment, environment, artifact bytes, or other secrets. `INVALID_ARGUMENT` is a universal pre-handler outcome for every known operation and is distinct from each row's handler-produced allowed errors. Generated request validation recursively enforces required groups, 4 KiB default strings, 64 repeated/map entries, fixed identifiers, URLs, numeric ranges, and nested unions before handler use. Legacy `usize` values narrow only after proving `value <= u32::MAX`; larger values are `INVALID_ARGUMENT`.

## Revisioned state

The server owns every shared domain. Revisions are unsigned 64-bit, start at 1, and increase monotonically per domain per logical server instance. Overflow creates a new logical server instance and full resync; it never wraps.

Subscribe installs a revision fence before snapshot construction, captures one complete typed `Snapshot(value, revision)`, then emits buffered typed deltas from `revision+1`. Exactly 512 deltas per domain are retained. A gap applies no delta and requires a complete snapshot. Coalescing may replace work with a complete snapshot or `ResyncRequired`, never label a gap as a delta. `Domain` and typed payload mismatch is fatal.

A successful full Unix replacement keeps logical server identity and revisions. Any new runtime identity or reconnect that cannot transfer complete state requires full snapshots.

## Streams and staging

Stream purpose is a closed oneof: port relay, clipboard blob, file object, update artifact, graphics blob, terminal input/output, or event feed. There are no command strings or sender paths.

Credit is additive bytes with checked cumulative granted/sent counters. Legal Data and Credit advance those counters without changing stream state. Data starts at offset 0 and every offset equals the next expected offset. Duplicate/out-of-order/beyond-credit data aborts that stream; arithmetic overflow closes the attachment. `StreamAccept` is unique; a duplicate aborts the stream with `CONFLICT`. Half-close is idempotent only for the same direction. Blob/artifact `Finish` supplies exact final length and SHA-256, acts as sender half-close, and wins a legal HalfClose race by entering FINISHING. `Complete` is receiver confirmation after verification/finalization. Abort wins over every concurrent nonterminal Data/Credit/HalfClose/Finish unless Complete already linearized. Port streams omit object length/digest and finish on dual half-close. Messages after completion/abort are ignored and audited through a bounded tombstone set; a non-Open body for an unknown stream receives one `NOT_FOUND` abort.

Idle stream timeout is 30 seconds. Artifacts may send progress but have a 10-minute absolute cap. Disconnect aborts non-resumable streams.

The staging root is an owner directory mode 0700, verified not to be a symlink. Opaque object IDs use no-follow create-new mode 0600. Exact length/digest are checked while writing. Finalization is same-filesystem rename after flush; update artifacts and transaction journals additionally fsync. Clipboard staging is ephemeral. Export is a separate authorized operation and never overwrites; cross-filesystem export uses temp-copy-verify-rename. Startup garbage collection uses signed/owned metadata and bounded age. Hardlinks, symlinks, and sender paths are rejected.

## Presentation and input

Encoding is exactly `SEMANTIC_CELLS` or `ANSI_BYTES`. Both begin with a complete baseline, then monotonic frames tied to baseline sequence and dimensions. Gap or resize requires a new baseline. Only the latest unsent presentation slot is retained outside reliable queue bytes.

Kitty placement metadata is presentation control. Graphic bytes use a `GRAPHICS_BLOB` stream, at most 16 MiB, and never share clipboard/file semantics. Typed entries cover raw and normalized input, key/mouse/paste/focus, resize, scroll attach, mouse capture, terminal attach/observe/takeover, keybinding/config revision, prefix input source, sound config, title, and notifications. Presentation cannot mutate shared runtime state.

## Port Catalog

`runtime.port_catalog` is server-owned host-level state. `listener_id` hashes protocol, network namespace identity, PID plus start time, socket inode, local address/family/port, and server-instance lineage. It survives only the listener lifetime and changes on process/socket reuse. Catalog revision invalidates stale IDs.

Before every `PORT_CONNECT`, the server rechecks process start time, namespace, FD inode, listener table state, Axis ownership, and endpoint. Ambiguity fails closed. Loopback listeners dial loopback; wildcard listeners dial loopback in matching family; interface-bound listeners dial the exact local address.

A remote FULL_APP attachment with `PORT_MAP_LOOPBACK` automatically subscribes and attempts same-port IPv4 and IPv6 loopback binds independently. Local clients never mirror themselves. Conflicts, permission failures, and partial family success are nonfatal typed telemetry. No automatic LAN/wildcard client exposure exists. Removal, non-authoritative catalog state, disconnect, or revoke removes binds. `axis port publish` is a first-class deterministic producer; macOS/Windows may require it.

## Clipboard, file, browser, and host effects

Clipboard text/media read/write are separate grants. A metadata offer precedes media transfer; the receiver requests content. Every effect carries initiating principal, pane/workspace IDs and ownership generation, target attachment, request ID, and required capability. Clipboard reads require explicit foreground-owner action. Clipboard writes and browser opens require the owning active FULL_APP; denial is audited. Effects never fall back to an arbitrary latest client.

Browser URLs use the project parser, are under 16 KiB, reject userinfo/control characters, allow HTTPS hosts, and allow HTTP only for literal `localhost`, `127.0.0.0/8`, or `::1`. Axis does not follow redirects; the OS browser owns navigation after open. Query and fragment are never logged. Custom schemes, file URLs, and generic local commands are forbidden.

## Logical server identity and atomic replacement

`server_instance_id` is logical runtime identity. `process_epoch` changes each process. Unix/macOS may preserve logical identity only when full runtime, revisions, and all quiesced attachment state transfer atomically. Windows always performs typed drain/reconnect.

Replacement executable selection is server-owned. A Link/API caller may name only expected protocol/version; it cannot provide an executable or filesystem path. The server launches its own installed executable path, whose update transaction has already verified the signed artifact.

Before socket transfer, the old server enters DRAINING, refuses new requests/streams, finishes or aborts all streams and every request that the operation matrix marks `complete_or_abort_before_transfer`, sends `Drain`, receives `DrainReady`, pauses each attachment at a frame boundary, freezes reader/writer, and serializes decoder partial bytes, sequence counters, frozen negotiation/principal/grants, subscriptions/revisions, presentation cursor, bounded queues, and the two explicitly transferable request kinds (`SERVER_LIVE_HANDOFF`, `UPDATE_ACTIVATE_REQUEST`) in an immutable versioned manifest. Ancillary FD order is fixed by `HandoffFd.fd_index`; every Link socket also matches `HandoffAttachmentState.link_fd_index`. No active stream transfers in v1.

Old server remains sole owner and sole holder of an exclusive owner lock until replacement validates state and FDs and reports RESTORED then durable READY. To commit epoch `e+1`, old fsyncs a `HandoffOwnershipRecord(COMMIT,e+1,new_process_epoch)`, permanently disables its readers/writers, and only then releases the lock. The named replacement must acquire that lock, reread the exact durable COMMIT record, become the sole reader/writer, and fsync OWNED before acknowledgment. Old closes duplicates only after matching OWNED. Any failure before COMMIT fsync returns ownership/queues to old server and resumes. Old can never resume after COMMIT. Crash recovery follows the generated matrix: a pre-COMMIT old crash closes transferred FDs and reconnects under a new logical identity; post-COMMIT only the named new epoch may recover, otherwise all transferred FDs close and clients reconnect. If complete transfer is impossible, sockets do not transfer. PTY and Link FD transfer remains server-to-server, never client-server.

## Observability operations and redaction

The closed operation table includes the exact backing operations for `axis link peers`, `axis link inspect`, `axis link capabilities`, `axis link domains`, `axis link streams`, `axis link events`, and `axis link doctor`; `axis port list` and `axis port mappings` use their corresponding port operations. Every command has local ProtoJSON output only. Observability reports attachment state/role, negotiated grants, domain revisions, stream counts/bytes/credit, queue pressure, reconnect/drain state, product/build, and bounded last error. Logs include IDs, operation names, outcomes, sizes, and durations while redacting nonces, capability material, clipboard/file content, URL query/fragment, environment, and artifact bytes.

## Public ProtoJSON and external consumers

There is no JSON server protocol. CLI/SDK JSON is canonical ProtoJSON generated by pinned `pbjson`: 64-bit integers are decimal strings, bytes base64, enums symbolic names, and unknown request fields are rejected. `Error` is stable `{code, detail}`. The public JSON Schema is generated from the descriptor plus `axis_link_v1_contract.json` bounds and `axis_link_v1_validation.json` required-field annotations; map-entry messages become JSON objects with bounded `additionalProperties`. An external-process fixture validates framed Protobuf and ProtoJSON without linking Axis runtime code.

## Code generation contract

`just link-schema` runs the isolated pinned `tools/link-schema` crate with `protoc-bin-vendored`; no system protoc is consulted. It first regenerates `axis-api.schema.json` from current Rust API declarations, then rewrites the closed companion, validation annotations, committed Prost Rust, pbjson serde support, descriptor, JSON Schema, fixtures, migration/allowlist manifests, hashes, and this document. `just link-schema-check` generates into a temporary tree and byte-compares all outputs. `just link-schema-clean-diff` snapshots intended generated outputs into a synthetic baseline, regenerates without consulting git staging or commit state, and fails only on byte drift. Root `build.rs` does not compile Protobuf. Generated files are target-neutral and compile for Linux GNU/musl, macOS, and Windows MSVC.

Dependency rationale:

* `prost` is the Protobuf runtime for committed generated types.
* `pbjson` supplies canonical ProtoJSON serde implementations.
* the isolated tool pins `prost-build`, `protoc-bin-vendored`, `pbjson-build`, and descriptor/JSON utilities solely for explicit regeneration.

`scripts/axis_link_api_schema.py` deterministically projects the captured JSON API declarations into closed Protobuf messages and exact nested operation oneofs; `just link-schema` rewrites that companion before descriptor/Rust/ProtoJSON/JSON Schema/docs generation, and `just link-schema-check` fails if either projection drifts. The companion contains no `Any`, `Struct`, arbitrary JSON, or dynamic operation names.

No runtime behavior, carrier, adapter, dispatcher, or production activation is part of schema ratification.
