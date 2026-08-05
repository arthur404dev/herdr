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

## Generated schema identity

| Artifact | SHA-256 |
|---|---|
| `proto/axis_link_v1.proto` | `7950a2e905dfce74f6b08e2352210c4af22e70ed06cd4335d46e3dfc62002979` |
| `proto/axis_link_v1_api.proto` | `d991e8e8b64f2ae169c7a70650e21f6e0066a4b250fd386e8ef60b60adea9f9c` |
| descriptor set | `1a4b93dbb382dae9764c0cceca1e78118d63e153211f6fd6d84098dc26abe50e` |
| public JSON Schema | `7d03a2239b04ce52657247170b077ecbe5e0d96a72a6a5aa808e614239582557` |

## Exact field-number and reservation table

| Message | Field | Number | Cardinality | Type | Oneof |
|---|---|---:|---|---|---|
| `axis.link.v1.ApiOperationArguments` | `ping` | 1 | singular | `.axis.link.v1.ApiRequestPingParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `server_stop` | 2 | singular | `.axis.link.v1.ApiRequestEmptyParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `server_live_handoff` | 3 | singular | `.axis.link.v1.ApiRequestServerLiveHandoffParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `server_reload_config` | 4 | singular | `.axis.link.v1.ApiRequestEmptyParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `server_agent_manifests` | 5 | singular | `.axis.link.v1.ApiRequestEmptyParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `server_reload_agent_manifests` | 6 | singular | `.axis.link.v1.ApiRequestEmptyParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `notification_show` | 7 | singular | `.axis.link.v1.ApiRequestNotificationShowParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `attention_raise` | 8 | singular | `.axis.link.v1.ApiRequestAttentionRaiseParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `attention_clear` | 9 | singular | `.axis.link.v1.ApiRequestAttentionClearParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `attention_list` | 10 | singular | `.axis.link.v1.ApiRequestEmptyParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `client_window_title_set` | 11 | singular | `.axis.link.v1.ApiRequestClientWindowTitleSetParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `client_window_title_clear` | 12 | singular | `.axis.link.v1.ApiRequestEmptyParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `browser_open` | 13 | singular | `.axis.link.v1.ApiRequestBrowserOpenParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `session_snapshot` | 14 | singular | `.axis.link.v1.ApiRequestEmptyParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_create` | 15 | singular | `.axis.link.v1.ApiRequestWorkspaceCreateParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_list` | 16 | singular | `.axis.link.v1.ApiRequestEmptyParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_get` | 18 | singular | `.axis.link.v1.ApiRequestWorkspaceTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_focus` | 19 | singular | `.axis.link.v1.ApiRequestWorkspaceTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_rename` | 20 | singular | `.axis.link.v1.ApiRequestWorkspaceRenameParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_move` | 21 | singular | `.axis.link.v1.ApiRequestWorkspaceMoveParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_close` | 22 | singular | `.axis.link.v1.ApiRequestWorkspaceTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_stop` | 24 | singular | `.axis.link.v1.ApiRequestWorkspaceTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_pin` | 25 | singular | `.axis.link.v1.ApiRequestWorkspaceTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_unpin` | 26 | singular | `.axis.link.v1.ApiRequestWorkspaceTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_extend` | 27 | singular | `.axis.link.v1.ApiRequestWorkspaceExtendParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `workspace_collect` | 28 | singular | `.axis.link.v1.ApiRequestWorkspaceTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `worktree_create` | 30 | singular | `.axis.link.v1.ApiRequestWorktreeCreateParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `worktree_open` | 31 | singular | `.axis.link.v1.ApiRequestWorktreeOpenParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `worktree_remove` | 32 | singular | `.axis.link.v1.ApiRequestWorktreeRemoveParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `tab_create` | 33 | singular | `.axis.link.v1.ApiRequestTabCreateParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `tab_list` | 34 | singular | `.axis.link.v1.ApiRequestTabListParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `tab_get` | 35 | singular | `.axis.link.v1.ApiRequestTabTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `tab_focus` | 36 | singular | `.axis.link.v1.ApiRequestTabTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `tab_rename` | 37 | singular | `.axis.link.v1.ApiRequestTabRenameParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `tab_move` | 38 | singular | `.axis.link.v1.ApiRequestTabMoveParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `tab_close` | 39 | singular | `.axis.link.v1.ApiRequestTabTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `agent_list` | 40 | singular | `.axis.link.v1.ApiRequestEmptyParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `agent_get` | 41 | singular | `.axis.link.v1.ApiRequestAgentTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `agent_read` | 42 | singular | `.axis.link.v1.ApiRequestAgentReadParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `agent_send` | 44 | singular | `.axis.link.v1.ApiRequestAgentSendParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `agent_rename` | 45 | singular | `.axis.link.v1.ApiRequestAgentRenameParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `agent_focus` | 46 | singular | `.axis.link.v1.ApiRequestAgentTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `agent_start` | 47 | singular | `.axis.link.v1.ApiRequestAgentStartParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_split` | 48 | singular | `.axis.link.v1.ApiRequestPaneSplitParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_swap` | 49 | singular | `.axis.link.v1.ApiRequestPaneSwapParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_move` | 50 | singular | `.axis.link.v1.ApiRequestPaneMoveParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_zoom` | 51 | singular | `.axis.link.v1.ApiRequestPaneZoomParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_process_info` | 53 | singular | `.axis.link.v1.ApiRequestPaneProcessInfoParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_tcp_listeners` | 54 | singular | `.axis.link.v1.ApiRequestPaneTcpListenersParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_tcp_listener_resolve` | 55 | singular | `.axis.link.v1.ApiRequestPaneTcpListenerResolveParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `layout_export` | 56 | singular | `.axis.link.v1.ApiRequestLayoutExportParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `layout_apply` | 57 | singular | `.axis.link.v1.ApiRequestLayoutApplyParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `layout_set_split_ratio` | 58 | singular | `.axis.link.v1.ApiRequestLayoutSetSplitRatioParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_list` | 63 | singular | `.axis.link.v1.ApiRequestPaneListParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_current` | 64 | singular | `.axis.link.v1.ApiRequestPaneCurrentParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_get` | 65 | singular | `.axis.link.v1.ApiRequestPaneTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_focus` | 66 | singular | `.axis.link.v1.ApiRequestPaneTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_rename` | 67 | singular | `.axis.link.v1.ApiRequestPaneRenameParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_send_text` | 68 | singular | `.axis.link.v1.ApiRequestPaneSendTextParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_send_keys` | 69 | singular | `.axis.link.v1.ApiRequestPaneSendKeysParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_send_input` | 70 | singular | `.axis.link.v1.ApiRequestPaneSendInputParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_read` | 71 | singular | `.axis.link.v1.ApiRequestPaneReadParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_report_agent` | 72 | singular | `.axis.link.v1.ApiRequestPaneReportAgentParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_report_agent_session` | 73 | singular | `.axis.link.v1.ApiRequestPaneReportAgentSessionParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_report_metadata` | 74 | singular | `.axis.link.v1.ApiRequestPaneReportMetadataParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_clear_agent_authority` | 75 | singular | `.axis.link.v1.ApiRequestPaneClearAgentAuthorityParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_release_agent` | 76 | singular | `.axis.link.v1.ApiRequestPaneReleaseAgentParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_close` | 77 | singular | `.axis.link.v1.ApiRequestPaneTarget` | `value` |
| `axis.link.v1.ApiOperationArguments` | `events_subscribe` | 78 | singular | `.axis.link.v1.ApiRequestEventsSubscribeParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `events_wait` | 79 | singular | `.axis.link.v1.ApiRequestEventsWaitParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `pane_wait_for_output` | 80 | singular | `.axis.link.v1.ApiRequestPaneWaitForOutputParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `integration_install` | 81 | singular | `.axis.link.v1.ApiRequestIntegrationInstallParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `integration_uninstall` | 82 | singular | `.axis.link.v1.ApiRequestIntegrationUninstallParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `plugin_link` | 83 | singular | `.axis.link.v1.ApiRequestPluginLinkParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `plugin_list` | 84 | singular | `.axis.link.v1.ApiRequestPluginListParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `plugin_unlink` | 85 | singular | `.axis.link.v1.ApiRequestPluginUnlinkParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `plugin_enable` | 86 | singular | `.axis.link.v1.ApiRequestPluginSetEnabledParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `plugin_disable` | 87 | singular | `.axis.link.v1.ApiRequestPluginSetEnabledParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `plugin_action_list` | 88 | singular | `.axis.link.v1.ApiRequestPluginActionListParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `plugin_action_invoke` | 89 | singular | `.axis.link.v1.ApiRequestPluginActionInvokeParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `plugin_log_list` | 90 | singular | `.axis.link.v1.ApiRequestPluginLogListParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `plugin_pane_open` | 91 | singular | `.axis.link.v1.ApiRequestPluginPaneOpenParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `plugin_pane_focus` | 92 | singular | `.axis.link.v1.ApiRequestPluginPaneFocusParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `plugin_pane_close` | 93 | singular | `.axis.link.v1.ApiRequestPluginPaneCloseParams` | `value` |
| `axis.link.v1.ApiOperationArguments` | `authority` | 200 | optional | `.axis.link.v1.ApiOperationAuthority` | `_authority` |
| `axis.link.v1.ApiOperationArguments` | **reserved** | 17..18 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationArguments` | **reserved** | 23..24 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationArguments` | **reserved** | 29..30 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationArguments` | **reserved** | 43..44 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationArguments` | **reserved** | 52..53 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationArguments` | **reserved** | 59..63 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationArguments` | **reserved** | 94..200 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationArguments` | **reserved** | 201..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationAuthority` | `workspace_id` | 1 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiOperationAuthority` | `tab_id` | 2 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiOperationAuthority` | `pane_id` | 3 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiOperationAuthority` | `ownership_generation` | 4 | optional | `uint64` | `_ownership_generation` |
| `axis.link.v1.ApiOperationAuthority` | `target_attachment_id` | 5 | optional | `bytes` | `_target_attachment_id` |
| `axis.link.v1.ApiOperationAuthority` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationResult` | `pong` | 1 | singular | `.axis.link.v1.ApiResultResponsePong` | `value` |
| `axis.link.v1.ApiOperationResult` | `session_snapshot` | 2 | singular | `.axis.link.v1.ApiResultResponseSessionSnapshot` | `value` |
| `axis.link.v1.ApiOperationResult` | `workspace_info` | 3 | singular | `.axis.link.v1.ApiResultResponseWorkspaceInfo` | `value` |
| `axis.link.v1.ApiOperationResult` | `workspace_created` | 4 | singular | `.axis.link.v1.ApiResultResponseWorkspaceCreated` | `value` |
| `axis.link.v1.ApiOperationResult` | `workspace_list` | 5 | singular | `.axis.link.v1.ApiResultResponseWorkspaceList` | `value` |
| `axis.link.v1.ApiOperationResult` | `workspace_resources` | 7 | singular | `.axis.link.v1.ApiResultResponseWorkspaceResources` | `value` |
| `axis.link.v1.ApiOperationResult` | `worktree_created` | 9 | singular | `.axis.link.v1.ApiResultResponseWorktreeCreated` | `value` |
| `axis.link.v1.ApiOperationResult` | `worktree_opened` | 10 | singular | `.axis.link.v1.ApiResultResponseWorktreeOpened` | `value` |
| `axis.link.v1.ApiOperationResult` | `worktree_removed` | 11 | singular | `.axis.link.v1.ApiResultResponseWorktreeRemoved` | `value` |
| `axis.link.v1.ApiOperationResult` | `tab_info` | 12 | singular | `.axis.link.v1.ApiResultResponseTabInfo` | `value` |
| `axis.link.v1.ApiOperationResult` | `tab_created` | 13 | singular | `.axis.link.v1.ApiResultResponseTabCreated` | `value` |
| `axis.link.v1.ApiOperationResult` | `tab_list` | 14 | singular | `.axis.link.v1.ApiResultResponseTabList` | `value` |
| `axis.link.v1.ApiOperationResult` | `agent_info` | 15 | singular | `.axis.link.v1.ApiResultResponseAgentInfo` | `value` |
| `axis.link.v1.ApiOperationResult` | `agent_started` | 16 | singular | `.axis.link.v1.ApiResultResponseAgentStarted` | `value` |
| `axis.link.v1.ApiOperationResult` | `agent_list` | 17 | singular | `.axis.link.v1.ApiResultResponseAgentList` | `value` |
| `axis.link.v1.ApiOperationResult` | `pane_info` | 18 | singular | `.axis.link.v1.ApiResultResponsePaneInfo` | `value` |
| `axis.link.v1.ApiOperationResult` | `pane_list` | 19 | singular | `.axis.link.v1.ApiResultResponsePaneList` | `value` |
| `axis.link.v1.ApiOperationResult` | `pane_current` | 20 | singular | `.axis.link.v1.ApiResultResponsePaneCurrent` | `value` |
| `axis.link.v1.ApiOperationResult` | `pane_swap` | 21 | singular | `.axis.link.v1.ApiResultResponsePaneSwap` | `value` |
| `axis.link.v1.ApiOperationResult` | `pane_move` | 22 | singular | `.axis.link.v1.ApiResultResponsePaneMove` | `value` |
| `axis.link.v1.ApiOperationResult` | `pane_zoom` | 23 | singular | `.axis.link.v1.ApiResultResponsePaneZoom` | `value` |
| `axis.link.v1.ApiOperationResult` | `pane_process_info` | 25 | singular | `.axis.link.v1.ApiResultResponsePaneProcessInfo` | `value` |
| `axis.link.v1.ApiOperationResult` | `pane_tcp_listeners` | 26 | singular | `.axis.link.v1.ApiResultResponsePaneTcpListeners` | `value` |
| `axis.link.v1.ApiOperationResult` | `pane_tcp_listener_resolved` | 27 | singular | `.axis.link.v1.ApiResultResponsePaneTcpListenerResolved` | `value` |
| `axis.link.v1.ApiOperationResult` | `layout_export` | 28 | singular | `.axis.link.v1.ApiResultResponseLayoutExport` | `value` |
| `axis.link.v1.ApiOperationResult` | `layout_apply` | 29 | singular | `.axis.link.v1.ApiResultResponseLayoutApply` | `value` |
| `axis.link.v1.ApiOperationResult` | `layout_split_ratio_set` | 30 | singular | `.axis.link.v1.ApiResultResponseLayoutSplitRatioSet` | `value` |
| `axis.link.v1.ApiOperationResult` | `pane_read` | 35 | singular | `.axis.link.v1.ApiResultResponsePaneRead` | `value` |
| `axis.link.v1.ApiOperationResult` | `subscription_started` | 37 | singular | `.axis.link.v1.ApiResultResponseSubscriptionStarted` | `value` |
| `axis.link.v1.ApiOperationResult` | `wait_matched` | 38 | singular | `.axis.link.v1.ApiResultResponseWaitMatched` | `value` |
| `axis.link.v1.ApiOperationResult` | `output_matched` | 39 | singular | `.axis.link.v1.ApiResultResponseOutputMatched` | `value` |
| `axis.link.v1.ApiOperationResult` | `notification_show` | 40 | singular | `.axis.link.v1.ApiResultResponseNotificationShow` | `value` |
| `axis.link.v1.ApiOperationResult` | `attention_raised` | 41 | singular | `.axis.link.v1.ApiResultResponseAttentionRaised` | `value` |
| `axis.link.v1.ApiOperationResult` | `attention_cleared` | 42 | singular | `.axis.link.v1.ApiResultResponseAttentionCleared` | `value` |
| `axis.link.v1.ApiOperationResult` | `attention_list` | 43 | singular | `.axis.link.v1.ApiResultResponseAttentionList` | `value` |
| `axis.link.v1.ApiOperationResult` | `client_window_title` | 44 | singular | `.axis.link.v1.ApiResultResponseClientWindowTitle` | `value` |
| `axis.link.v1.ApiOperationResult` | `integration_install` | 45 | singular | `.axis.link.v1.ApiResultResponseIntegrationInstall` | `value` |
| `axis.link.v1.ApiOperationResult` | `integration_uninstall` | 46 | singular | `.axis.link.v1.ApiResultResponseIntegrationUninstall` | `value` |
| `axis.link.v1.ApiOperationResult` | `agent_manifest_reload` | 47 | singular | `.axis.link.v1.ApiResultResponseAgentManifestReload` | `value` |
| `axis.link.v1.ApiOperationResult` | `agent_manifest_status` | 48 | singular | `.axis.link.v1.ApiResultResponseAgentManifestStatus` | `value` |
| `axis.link.v1.ApiOperationResult` | `plugin_linked` | 49 | singular | `.axis.link.v1.ApiResultResponsePluginLinked` | `value` |
| `axis.link.v1.ApiOperationResult` | `plugin_list` | 50 | singular | `.axis.link.v1.ApiResultResponsePluginList` | `value` |
| `axis.link.v1.ApiOperationResult` | `plugin_unlinked` | 51 | singular | `.axis.link.v1.ApiResultResponsePluginUnlinked` | `value` |
| `axis.link.v1.ApiOperationResult` | `plugin_enabled` | 52 | singular | `.axis.link.v1.ApiResultResponsePluginEnabled` | `value` |
| `axis.link.v1.ApiOperationResult` | `plugin_disabled` | 53 | singular | `.axis.link.v1.ApiResultResponsePluginDisabled` | `value` |
| `axis.link.v1.ApiOperationResult` | `plugin_action_list` | 54 | singular | `.axis.link.v1.ApiResultResponsePluginActionList` | `value` |
| `axis.link.v1.ApiOperationResult` | `plugin_action_invoked` | 55 | singular | `.axis.link.v1.ApiResultResponsePluginActionInvoked` | `value` |
| `axis.link.v1.ApiOperationResult` | `plugin_log_list` | 56 | singular | `.axis.link.v1.ApiResultResponsePluginLogList` | `value` |
| `axis.link.v1.ApiOperationResult` | `plugin_pane_opened` | 57 | singular | `.axis.link.v1.ApiResultResponsePluginPaneOpened` | `value` |
| `axis.link.v1.ApiOperationResult` | `plugin_pane_focused` | 58 | singular | `.axis.link.v1.ApiResultResponsePluginPaneFocused` | `value` |
| `axis.link.v1.ApiOperationResult` | `plugin_pane_closed` | 59 | singular | `.axis.link.v1.ApiResultResponsePluginPaneClosed` | `value` |
| `axis.link.v1.ApiOperationResult` | `config_reload` | 60 | singular | `.axis.link.v1.ApiResultResponseConfigReload` | `value` |
| `axis.link.v1.ApiOperationResult` | `ok` | 61 | singular | `.axis.link.v1.ApiResultResponseOk` | `value` |
| `axis.link.v1.ApiOperationResult` | **reserved** | 6..7 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationResult` | **reserved** | 8..9 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationResult` | **reserved** | 24..25 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationResult` | **reserved** | 31..35 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationResult` | **reserved** | 36..37 (end exclusive) | - | - | - |
| `axis.link.v1.ApiOperationResult` | **reserved** | 62..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePong` | `capabilities` | 1 | optional | `.axis.link.v1.ApiResultServerCapabilities` | `_capabilities` |
| `axis.link.v1.ApiResultResponsePong` | `protocol` | 2 | optional | `uint32` | `_protocol` |
| `axis.link.v1.ApiResultResponsePong` | `version` | 3 | optional | `string` | `_version` |
| `axis.link.v1.ApiResultResponsePong` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseSessionSnapshot` | `snapshot` | 1 | optional | `.axis.link.v1.ApiResultSessionSnapshot` | `_snapshot` |
| `axis.link.v1.ApiResultResponseSessionSnapshot` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseWorkspaceInfo` | `workspace` | 1 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_workspace` |
| `axis.link.v1.ApiResultResponseWorkspaceInfo` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseWorkspaceCreated` | `root_pane` | 1 | optional | `.axis.link.v1.ApiResultPaneInfo` | `_root_pane` |
| `axis.link.v1.ApiResultResponseWorkspaceCreated` | `tab` | 2 | optional | `.axis.link.v1.ApiResultTabInfo` | `_tab` |
| `axis.link.v1.ApiResultResponseWorkspaceCreated` | `workspace` | 3 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_workspace` |
| `axis.link.v1.ApiResultResponseWorkspaceCreated` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseWorkspaceList` | `workspaces` | 1 | repeated | `.axis.link.v1.ApiResultWorkspaceInfo` | `-` |
| `axis.link.v1.ApiResultResponseWorkspaceList` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseWorkspaceResources` | `resources` | 1 | optional | `.axis.link.v1.ApiResultWorkspaceResources` | `_resources` |
| `axis.link.v1.ApiResultResponseWorkspaceResources` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseWorktreeCreated` | `root_pane` | 1 | optional | `.axis.link.v1.ApiResultPaneInfo` | `_root_pane` |
| `axis.link.v1.ApiResultResponseWorktreeCreated` | `tab` | 2 | optional | `.axis.link.v1.ApiResultTabInfo` | `_tab` |
| `axis.link.v1.ApiResultResponseWorktreeCreated` | `workspace` | 3 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_workspace` |
| `axis.link.v1.ApiResultResponseWorktreeCreated` | `worktree` | 4 | optional | `.axis.link.v1.ApiResultWorktreeInfo` | `_worktree` |
| `axis.link.v1.ApiResultResponseWorktreeCreated` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseWorktreeOpened` | `already_open` | 1 | optional | `bool` | `_already_open` |
| `axis.link.v1.ApiResultResponseWorktreeOpened` | `root_pane` | 2 | optional | `.axis.link.v1.ApiResultPaneInfo` | `_root_pane` |
| `axis.link.v1.ApiResultResponseWorktreeOpened` | `tab` | 3 | optional | `.axis.link.v1.ApiResultTabInfo` | `_tab` |
| `axis.link.v1.ApiResultResponseWorktreeOpened` | `workspace` | 4 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_workspace` |
| `axis.link.v1.ApiResultResponseWorktreeOpened` | `worktree` | 5 | optional | `.axis.link.v1.ApiResultWorktreeInfo` | `_worktree` |
| `axis.link.v1.ApiResultResponseWorktreeOpened` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseWorktreeRemoved` | `forced` | 1 | optional | `bool` | `_forced` |
| `axis.link.v1.ApiResultResponseWorktreeRemoved` | `path` | 2 | optional | `string` | `_path` |
| `axis.link.v1.ApiResultResponseWorktreeRemoved` | `workspace_id` | 3 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultResponseWorktreeRemoved` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseTabInfo` | `tab` | 1 | optional | `.axis.link.v1.ApiResultTabInfo` | `_tab` |
| `axis.link.v1.ApiResultResponseTabInfo` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseTabCreated` | `root_pane` | 1 | optional | `.axis.link.v1.ApiResultPaneInfo` | `_root_pane` |
| `axis.link.v1.ApiResultResponseTabCreated` | `tab` | 2 | optional | `.axis.link.v1.ApiResultTabInfo` | `_tab` |
| `axis.link.v1.ApiResultResponseTabCreated` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseTabList` | `tabs` | 1 | repeated | `.axis.link.v1.ApiResultTabInfo` | `-` |
| `axis.link.v1.ApiResultResponseTabList` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseAgentInfo` | `agent` | 1 | optional | `.axis.link.v1.ApiResultAgentInfo` | `_agent` |
| `axis.link.v1.ApiResultResponseAgentInfo` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseAgentStarted` | `agent` | 1 | optional | `.axis.link.v1.ApiResultAgentInfo` | `_agent` |
| `axis.link.v1.ApiResultResponseAgentStarted` | `argv` | 2 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultResponseAgentStarted` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseAgentList` | `agents` | 1 | repeated | `.axis.link.v1.ApiResultAgentInfo` | `-` |
| `axis.link.v1.ApiResultResponseAgentList` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePaneInfo` | `pane` | 1 | optional | `.axis.link.v1.ApiResultPaneInfo` | `_pane` |
| `axis.link.v1.ApiResultResponsePaneInfo` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePaneList` | `panes` | 1 | repeated | `.axis.link.v1.ApiResultPaneInfo` | `-` |
| `axis.link.v1.ApiResultResponsePaneList` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePaneCurrent` | `pane` | 1 | optional | `.axis.link.v1.ApiResultPaneInfo` | `_pane` |
| `axis.link.v1.ApiResultResponsePaneCurrent` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePaneSwap` | `swap` | 1 | optional | `.axis.link.v1.ApiResultPaneSwapResult` | `_swap` |
| `axis.link.v1.ApiResultResponsePaneSwap` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePaneMove` | `move_result` | 1 | optional | `.axis.link.v1.ApiResultPaneMoveResult` | `_move_result` |
| `axis.link.v1.ApiResultResponsePaneMove` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePaneZoom` | `zoom` | 1 | optional | `.axis.link.v1.ApiResultPaneZoomResult` | `_zoom` |
| `axis.link.v1.ApiResultResponsePaneZoom` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePaneProcessInfo` | `process_info` | 1 | optional | `.axis.link.v1.ApiResultPaneProcessInfo` | `_process_info` |
| `axis.link.v1.ApiResultResponsePaneProcessInfo` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePaneTcpListeners` | `snapshot` | 1 | optional | `.axis.link.v1.ApiResultPaneTcpListenerSnapshot` | `_snapshot` |
| `axis.link.v1.ApiResultResponsePaneTcpListeners` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePaneTcpListenerResolved` | `endpoint` | 1 | optional | `.axis.link.v1.ApiResultPaneTcpDialEndpoint` | `_endpoint` |
| `axis.link.v1.ApiResultResponsePaneTcpListenerResolved` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseLayoutExport` | `layout` | 1 | optional | `.axis.link.v1.ApiResultLayoutDescription` | `_layout` |
| `axis.link.v1.ApiResultResponseLayoutExport` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseLayoutApply` | `layout` | 1 | optional | `.axis.link.v1.ApiResultLayoutDescription` | `_layout` |
| `axis.link.v1.ApiResultResponseLayoutApply` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseLayoutSplitRatioSet` | `layout` | 1 | optional | `.axis.link.v1.ApiResultLayoutDescription` | `_layout` |
| `axis.link.v1.ApiResultResponseLayoutSplitRatioSet` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePaneRead` | `read` | 1 | optional | `.axis.link.v1.ApiResultPaneReadResult` | `_read` |
| `axis.link.v1.ApiResultResponsePaneRead` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseSubscriptionStarted` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseWaitMatched` | `event` | 1 | optional | `.axis.link.v1.ApiResultEventEnvelope` | `_event` |
| `axis.link.v1.ApiResultResponseWaitMatched` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseOutputMatched` | `matched_line` | 1 | optional | `string` | `_matched_line` |
| `axis.link.v1.ApiResultResponseOutputMatched` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultResponseOutputMatched` | `read` | 3 | optional | `.axis.link.v1.ApiResultPaneReadResult` | `_read` |
| `axis.link.v1.ApiResultResponseOutputMatched` | `revision` | 4 | optional | `uint64` | `_revision` |
| `axis.link.v1.ApiResultResponseOutputMatched` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseNotificationShow` | `reason` | 1 | optional | `.axis.link.v1.ApiResultNotificationShowReason` | `_reason` |
| `axis.link.v1.ApiResultResponseNotificationShow` | `shown` | 2 | optional | `bool` | `_shown` |
| `axis.link.v1.ApiResultResponseNotificationShow` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseAttentionRaised` | `created` | 1 | optional | `bool` | `_created` |
| `axis.link.v1.ApiResultResponseAttentionRaised` | `item` | 2 | optional | `.axis.link.v1.ApiResultAttentionItem` | `_item` |
| `axis.link.v1.ApiResultResponseAttentionRaised` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseAttentionCleared` | `cleared` | 1 | optional | `bool` | `_cleared` |
| `axis.link.v1.ApiResultResponseAttentionCleared` | `item` | 2 | optional | `.axis.link.v1.ApiResultAttentionItem` | `_item` |
| `axis.link.v1.ApiResultResponseAttentionCleared` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseAttentionList` | `items` | 1 | repeated | `.axis.link.v1.ApiResultAttentionItem` | `-` |
| `axis.link.v1.ApiResultResponseAttentionList` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseClientWindowTitle` | `changed` | 1 | optional | `bool` | `_changed` |
| `axis.link.v1.ApiResultResponseClientWindowTitle` | `reason` | 2 | optional | `.axis.link.v1.ApiResultClientWindowTitleReason` | `_reason` |
| `axis.link.v1.ApiResultResponseClientWindowTitle` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseIntegrationInstall` | `details` | 1 | optional | `.axis.link.v1.ApiResultIntegrationInstallResult` | `_details` |
| `axis.link.v1.ApiResultResponseIntegrationInstall` | `target` | 2 | optional | `.axis.link.v1.ApiResultIntegrationTarget` | `_target` |
| `axis.link.v1.ApiResultResponseIntegrationInstall` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseIntegrationUninstall` | `details` | 1 | optional | `.axis.link.v1.ApiResultIntegrationUninstallResult` | `_details` |
| `axis.link.v1.ApiResultResponseIntegrationUninstall` | `target` | 2 | optional | `.axis.link.v1.ApiResultIntegrationTarget` | `_target` |
| `axis.link.v1.ApiResultResponseIntegrationUninstall` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseAgentManifestReload` | `manifests` | 1 | repeated | `.axis.link.v1.ApiResultAgentManifestInfo` | `-` |
| `axis.link.v1.ApiResultResponseAgentManifestReload` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseAgentManifestStatus` | `last_check_unix` | 1 | optional | `uint64` | `_last_check_unix` |
| `axis.link.v1.ApiResultResponseAgentManifestStatus` | `last_result` | 2 | optional | `string` | `_last_result` |
| `axis.link.v1.ApiResultResponseAgentManifestStatus` | `manifests` | 3 | repeated | `.axis.link.v1.ApiResultAgentManifestInfo` | `-` |
| `axis.link.v1.ApiResultResponseAgentManifestStatus` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePluginLinked` | `plugin` | 1 | optional | `.axis.link.v1.ApiResultInstalledPluginInfo` | `_plugin` |
| `axis.link.v1.ApiResultResponsePluginLinked` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePluginList` | `plugins` | 1 | repeated | `.axis.link.v1.ApiResultInstalledPluginInfo` | `-` |
| `axis.link.v1.ApiResultResponsePluginList` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePluginUnlinked` | `plugin_id` | 1 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiResultResponsePluginUnlinked` | `removed` | 2 | optional | `bool` | `_removed` |
| `axis.link.v1.ApiResultResponsePluginUnlinked` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePluginEnabled` | `plugin` | 1 | optional | `.axis.link.v1.ApiResultInstalledPluginInfo` | `_plugin` |
| `axis.link.v1.ApiResultResponsePluginEnabled` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePluginDisabled` | `plugin` | 1 | optional | `.axis.link.v1.ApiResultInstalledPluginInfo` | `_plugin` |
| `axis.link.v1.ApiResultResponsePluginDisabled` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePluginActionList` | `actions` | 1 | repeated | `.axis.link.v1.ApiResultPluginActionInfo` | `-` |
| `axis.link.v1.ApiResultResponsePluginActionList` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePluginActionInvoked` | `action` | 1 | optional | `.axis.link.v1.ApiResultPluginActionInfo` | `_action` |
| `axis.link.v1.ApiResultResponsePluginActionInvoked` | `context` | 2 | optional | `.axis.link.v1.ApiResultPluginInvocationContext` | `_context` |
| `axis.link.v1.ApiResultResponsePluginActionInvoked` | `log` | 3 | optional | `.axis.link.v1.ApiResultPluginCommandLogInfo` | `_log` |
| `axis.link.v1.ApiResultResponsePluginActionInvoked` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePluginLogList` | `logs` | 1 | repeated | `.axis.link.v1.ApiResultPluginCommandLogInfo` | `-` |
| `axis.link.v1.ApiResultResponsePluginLogList` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePluginPaneOpened` | `plugin_pane` | 1 | optional | `.axis.link.v1.ApiResultPluginPaneInfo` | `_plugin_pane` |
| `axis.link.v1.ApiResultResponsePluginPaneOpened` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePluginPaneFocused` | `plugin_pane` | 1 | optional | `.axis.link.v1.ApiResultPluginPaneInfo` | `_plugin_pane` |
| `axis.link.v1.ApiResultResponsePluginPaneFocused` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponsePluginPaneClosed` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultResponsePluginPaneClosed` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseConfigReload` | `diagnostics` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultResponseConfigReload` | `status` | 2 | optional | `.axis.link.v1.ApiResultConfigReloadStatus` | `_status` |
| `axis.link.v1.ApiResultResponseConfigReload` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultResponseOk` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestAgentReadParams` | `format` | 1 | optional | `.axis.link.v1.ApiRequestReadFormat` | `_format` |
| `axis.link.v1.ApiRequestAgentReadParams` | `lines` | 2 | optional | `uint32` | `_lines` |
| `axis.link.v1.ApiRequestAgentReadParams` | `source` | 3 | optional | `.axis.link.v1.ApiRequestReadSource` | `_source` |
| `axis.link.v1.ApiRequestAgentReadParams` | `strip_ansi` | 4 | optional | `bool` | `_strip_ansi` |
| `axis.link.v1.ApiRequestAgentReadParams` | `target` | 5 | optional | `string` | `_target` |
| `axis.link.v1.ApiRequestAgentReadParams` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestAgentRenameParams` | `name` | 1 | optional | `string` | `_name` |
| `axis.link.v1.ApiRequestAgentRenameParams` | `target` | 2 | optional | `string` | `_target` |
| `axis.link.v1.ApiRequestAgentRenameParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestAgentSendParams` | `target` | 1 | optional | `string` | `_target` |
| `axis.link.v1.ApiRequestAgentSendParams` | `text` | 2 | optional | `string` | `_text` |
| `axis.link.v1.ApiRequestAgentSendParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestAgentStartParams` | `argv` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiRequestAgentStartParams` | `cwd` | 2 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiRequestAgentStartParams` | `env` | 3 | repeated | `.axis.link.v1.ApiRequestAgentStartParams.EnvEntry` | `-` |
| `axis.link.v1.ApiRequestAgentStartParams` | `focus` | 4 | optional | `bool` | `_focus` |
| `axis.link.v1.ApiRequestAgentStartParams` | `name` | 5 | optional | `string` | `_name` |
| `axis.link.v1.ApiRequestAgentStartParams` | `split` | 6 | optional | `.axis.link.v1.ApiRequestSplitDirection` | `_split` |
| `axis.link.v1.ApiRequestAgentStartParams` | `tab_id` | 7 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestAgentStartParams` | `workspace_id` | 8 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestAgentStartParams` | **reserved** | 9..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestAgentTarget` | `target` | 1 | optional | `string` | `_target` |
| `axis.link.v1.ApiRequestAgentTarget` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestAttentionClearParams` | `key` | 1 | optional | `string` | `_key` |
| `axis.link.v1.ApiRequestAttentionClearParams` | `source` | 2 | optional | `string` | `_source` |
| `axis.link.v1.ApiRequestAttentionClearParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestAttentionRaiseParams` | `body` | 1 | optional | `string` | `_body` |
| `axis.link.v1.ApiRequestAttentionRaiseParams` | `key` | 2 | optional | `string` | `_key` |
| `axis.link.v1.ApiRequestAttentionRaiseParams` | `pane_id` | 3 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestAttentionRaiseParams` | `severity` | 4 | optional | `.axis.link.v1.ApiRequestAttentionSeverity` | `_severity` |
| `axis.link.v1.ApiRequestAttentionRaiseParams` | `source` | 5 | optional | `string` | `_source` |
| `axis.link.v1.ApiRequestAttentionRaiseParams` | `tab_id` | 6 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestAttentionRaiseParams` | `title` | 7 | optional | `string` | `_title` |
| `axis.link.v1.ApiRequestAttentionRaiseParams` | `workspace_id` | 8 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestAttentionRaiseParams` | **reserved** | 9..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestBrowserOpenParams` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestBrowserOpenParams` | `url` | 3 | optional | `string` | `_url` |
| `axis.link.v1.ApiRequestBrowserOpenParams` | **reserved** | 1..2 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestBrowserOpenParams` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestClientWindowTitleSetParams` | `title` | 1 | optional | `string` | `_title` |
| `axis.link.v1.ApiRequestClientWindowTitleSetParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEmptyParams` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatch` | `workspace_created` | 1 | singular | `.axis.link.v1.ApiRequestEventMatchWorkspaceCreated` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `workspace_updated` | 2 | singular | `.axis.link.v1.ApiRequestEventMatchWorkspaceUpdated` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `workspace_closed` | 3 | singular | `.axis.link.v1.ApiRequestEventMatchWorkspaceClosed` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `workspace_renamed` | 4 | singular | `.axis.link.v1.ApiRequestEventMatchWorkspaceRenamed` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `workspace_moved` | 5 | singular | `.axis.link.v1.ApiRequestEventMatchWorkspaceMoved` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `workspace_focused` | 6 | singular | `.axis.link.v1.ApiRequestEventMatchWorkspaceFocused` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `tab_created` | 7 | singular | `.axis.link.v1.ApiRequestEventMatchTabCreated` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `tab_closed` | 8 | singular | `.axis.link.v1.ApiRequestEventMatchTabClosed` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `tab_renamed` | 9 | singular | `.axis.link.v1.ApiRequestEventMatchTabRenamed` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `tab_moved` | 10 | singular | `.axis.link.v1.ApiRequestEventMatchTabMoved` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `tab_focused` | 11 | singular | `.axis.link.v1.ApiRequestEventMatchTabFocused` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `pane_created` | 12 | singular | `.axis.link.v1.ApiRequestEventMatchPaneCreated` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `pane_closed` | 13 | singular | `.axis.link.v1.ApiRequestEventMatchPaneClosed` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `pane_focused` | 14 | singular | `.axis.link.v1.ApiRequestEventMatchPaneFocused` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `pane_moved` | 15 | singular | `.axis.link.v1.ApiRequestEventMatchPaneMoved` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `pane_output_changed` | 16 | singular | `.axis.link.v1.ApiRequestEventMatchPaneOutputChanged` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `pane_exited` | 17 | singular | `.axis.link.v1.ApiRequestEventMatchPaneExited` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `pane_agent_detected` | 18 | singular | `.axis.link.v1.ApiRequestEventMatchPaneAgentDetected` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | `pane_agent_status_changed` | 19 | singular | `.axis.link.v1.ApiRequestEventMatchPaneAgentStatusChanged` | `value` |
| `axis.link.v1.ApiRequestEventMatch` | **reserved** | 20..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchWorkspaceCreated` | `workspace_id` | 1 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestEventMatchWorkspaceCreated` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchWorkspaceUpdated` | `workspace_id` | 1 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestEventMatchWorkspaceUpdated` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchWorkspaceClosed` | `workspace_id` | 1 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestEventMatchWorkspaceClosed` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchWorkspaceRenamed` | `label` | 1 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestEventMatchWorkspaceRenamed` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestEventMatchWorkspaceRenamed` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchWorkspaceMoved` | `workspace_id` | 1 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestEventMatchWorkspaceMoved` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchWorkspaceFocused` | `workspace_id` | 1 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestEventMatchWorkspaceFocused` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchTabCreated` | `tab_id` | 1 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestEventMatchTabCreated` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestEventMatchTabCreated` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchTabClosed` | `tab_id` | 1 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestEventMatchTabClosed` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchTabRenamed` | `label` | 1 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestEventMatchTabRenamed` | `tab_id` | 2 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestEventMatchTabRenamed` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchTabMoved` | `tab_id` | 1 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestEventMatchTabMoved` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchTabFocused` | `tab_id` | 1 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestEventMatchTabFocused` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchPaneCreated` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestEventMatchPaneCreated` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestEventMatchPaneCreated` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchPaneClosed` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestEventMatchPaneClosed` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchPaneFocused` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestEventMatchPaneFocused` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchPaneMoved` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestEventMatchPaneMoved` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchPaneOutputChanged` | `min_revision` | 1 | optional | `uint64` | `_min_revision` |
| `axis.link.v1.ApiRequestEventMatchPaneOutputChanged` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestEventMatchPaneOutputChanged` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchPaneExited` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestEventMatchPaneExited` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchPaneAgentDetected` | `agent` | 1 | optional | `string` | `_agent` |
| `axis.link.v1.ApiRequestEventMatchPaneAgentDetected` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestEventMatchPaneAgentDetected` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventMatchPaneAgentStatusChanged` | `agent_status` | 1 | optional | `.axis.link.v1.ApiRequestAgentStatus` | `_agent_status` |
| `axis.link.v1.ApiRequestEventMatchPaneAgentStatusChanged` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestEventMatchPaneAgentStatusChanged` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventsSubscribeParams` | `subscriptions` | 1 | repeated | `.axis.link.v1.ApiRequestSubscription` | `-` |
| `axis.link.v1.ApiRequestEventsSubscribeParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestEventsWaitParams` | `match_event` | 1 | optional | `.axis.link.v1.ApiRequestEventMatch` | `_match_event` |
| `axis.link.v1.ApiRequestEventsWaitParams` | `timeout_ms` | 2 | optional | `uint64` | `_timeout_ms` |
| `axis.link.v1.ApiRequestEventsWaitParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestIntegrationInstallParams` | `target` | 1 | optional | `.axis.link.v1.ApiRequestIntegrationTarget` | `_target` |
| `axis.link.v1.ApiRequestIntegrationInstallParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestIntegrationUninstallParams` | `target` | 1 | optional | `.axis.link.v1.ApiRequestIntegrationTarget` | `_target` |
| `axis.link.v1.ApiRequestIntegrationUninstallParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestLayoutApplyParams` | `focus` | 1 | optional | `bool` | `_focus` |
| `axis.link.v1.ApiRequestLayoutApplyParams` | `root` | 2 | optional | `.axis.link.v1.ApiRequestLayoutNode` | `_root` |
| `axis.link.v1.ApiRequestLayoutApplyParams` | `tab_id` | 3 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestLayoutApplyParams` | `tab_label` | 4 | optional | `string` | `_tab_label` |
| `axis.link.v1.ApiRequestLayoutApplyParams` | `workspace_id` | 5 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestLayoutApplyParams` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestLayoutExportParams` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestLayoutExportParams` | `tab_id` | 2 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestLayoutExportParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestLayoutNode` | `pane` | 1 | singular | `.axis.link.v1.ApiRequestLayoutNodePane` | `value` |
| `axis.link.v1.ApiRequestLayoutNode` | `split` | 2 | singular | `.axis.link.v1.ApiRequestLayoutNodeSplit` | `value` |
| `axis.link.v1.ApiRequestLayoutNode` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestLayoutNodePane` | `command` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiRequestLayoutNodePane` | `cwd` | 2 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiRequestLayoutNodePane` | `env` | 3 | repeated | `.axis.link.v1.ApiRequestLayoutNodePane.EnvEntry` | `-` |
| `axis.link.v1.ApiRequestLayoutNodePane` | `label` | 4 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestLayoutNodePane` | `pane_id` | 5 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestLayoutNodePane` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestLayoutNodeSplit` | `direction` | 1 | optional | `.axis.link.v1.ApiRequestSplitDirection` | `_direction` |
| `axis.link.v1.ApiRequestLayoutNodeSplit` | `first` | 2 | optional | `.axis.link.v1.ApiRequestLayoutNode` | `_first` |
| `axis.link.v1.ApiRequestLayoutNodeSplit` | `ratio` | 3 | optional | `double` | `_ratio` |
| `axis.link.v1.ApiRequestLayoutNodeSplit` | `second` | 4 | optional | `.axis.link.v1.ApiRequestLayoutNode` | `_second` |
| `axis.link.v1.ApiRequestLayoutNodeSplit` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestLayoutSetSplitRatioParams` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestLayoutSetSplitRatioParams` | `path` | 2 | repeated | `bool` | `-` |
| `axis.link.v1.ApiRequestLayoutSetSplitRatioParams` | `ratio` | 3 | optional | `double` | `_ratio` |
| `axis.link.v1.ApiRequestLayoutSetSplitRatioParams` | `tab_id` | 4 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestLayoutSetSplitRatioParams` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestNotificationShowParams` | `body` | 1 | optional | `string` | `_body` |
| `axis.link.v1.ApiRequestNotificationShowParams` | `position` | 2 | optional | `.axis.link.v1.ApiRequestToastAxisPosition` | `_position` |
| `axis.link.v1.ApiRequestNotificationShowParams` | `sound` | 3 | optional | `.axis.link.v1.ApiRequestNotificationShowSound` | `_sound` |
| `axis.link.v1.ApiRequestNotificationShowParams` | `title` | 4 | optional | `string` | `_title` |
| `axis.link.v1.ApiRequestNotificationShowParams` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestOutputMatch` | `substring` | 1 | singular | `.axis.link.v1.ApiRequestOutputMatchSubstring` | `value` |
| `axis.link.v1.ApiRequestOutputMatch` | `regex` | 2 | singular | `.axis.link.v1.ApiRequestOutputMatchRegex` | `value` |
| `axis.link.v1.ApiRequestOutputMatch` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestOutputMatchSubstring` | `value` | 1 | optional | `string` | `_value` |
| `axis.link.v1.ApiRequestOutputMatchSubstring` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestOutputMatchRegex` | `value` | 1 | optional | `string` | `_value` |
| `axis.link.v1.ApiRequestOutputMatchRegex` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneClearAgentAuthorityParams` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneClearAgentAuthorityParams` | `seq` | 2 | optional | `uint64` | `_seq` |
| `axis.link.v1.ApiRequestPaneClearAgentAuthorityParams` | `source` | 3 | optional | `string` | `_source` |
| `axis.link.v1.ApiRequestPaneClearAgentAuthorityParams` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneCurrentParams` | `caller_pane_id` | 1 | optional | `string` | `_caller_pane_id` |
| `axis.link.v1.ApiRequestPaneCurrentParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneEdgesParams` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneEdgesParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneFocusDirectionParams` | `direction` | 1 | optional | `.axis.link.v1.ApiRequestPaneDirection` | `_direction` |
| `axis.link.v1.ApiRequestPaneFocusDirectionParams` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneFocusDirectionParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneLayoutParams` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneLayoutParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneListParams` | `workspace_id` | 1 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestPaneListParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneMoveDestination` | `tab` | 1 | singular | `.axis.link.v1.ApiRequestPaneMoveDestinationTab` | `value` |
| `axis.link.v1.ApiRequestPaneMoveDestination` | `new_tab` | 2 | singular | `.axis.link.v1.ApiRequestPaneMoveDestinationNewTab` | `value` |
| `axis.link.v1.ApiRequestPaneMoveDestination` | `new_workspace` | 3 | singular | `.axis.link.v1.ApiRequestPaneMoveDestinationNewWorkspace` | `value` |
| `axis.link.v1.ApiRequestPaneMoveDestination` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneMoveDestinationTab` | `ratio` | 1 | optional | `double` | `_ratio` |
| `axis.link.v1.ApiRequestPaneMoveDestinationTab` | `split` | 2 | optional | `.axis.link.v1.ApiRequestSplitDirection` | `_split` |
| `axis.link.v1.ApiRequestPaneMoveDestinationTab` | `tab_id` | 3 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestPaneMoveDestinationTab` | `target_pane_id` | 4 | optional | `string` | `_target_pane_id` |
| `axis.link.v1.ApiRequestPaneMoveDestinationTab` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneMoveDestinationNewTab` | `label` | 1 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestPaneMoveDestinationNewTab` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestPaneMoveDestinationNewTab` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneMoveDestinationNewWorkspace` | `label` | 1 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestPaneMoveDestinationNewWorkspace` | `tab_label` | 2 | optional | `string` | `_tab_label` |
| `axis.link.v1.ApiRequestPaneMoveDestinationNewWorkspace` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneMoveParams` | `destination` | 1 | optional | `.axis.link.v1.ApiRequestPaneMoveDestination` | `_destination` |
| `axis.link.v1.ApiRequestPaneMoveParams` | `focus` | 2 | optional | `bool` | `_focus` |
| `axis.link.v1.ApiRequestPaneMoveParams` | `pane_id` | 3 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneMoveParams` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneNeighborParams` | `direction` | 1 | optional | `.axis.link.v1.ApiRequestPaneDirection` | `_direction` |
| `axis.link.v1.ApiRequestPaneNeighborParams` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneNeighborParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneProcessInfoParams` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneProcessInfoParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneReadParams` | `format` | 1 | optional | `.axis.link.v1.ApiRequestReadFormat` | `_format` |
| `axis.link.v1.ApiRequestPaneReadParams` | `lines` | 2 | optional | `uint32` | `_lines` |
| `axis.link.v1.ApiRequestPaneReadParams` | `pane_id` | 3 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneReadParams` | `source` | 4 | optional | `.axis.link.v1.ApiRequestReadSource` | `_source` |
| `axis.link.v1.ApiRequestPaneReadParams` | `strip_ansi` | 5 | optional | `bool` | `_strip_ansi` |
| `axis.link.v1.ApiRequestPaneReadParams` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneReleaseAgentParams` | `agent` | 1 | optional | `string` | `_agent` |
| `axis.link.v1.ApiRequestPaneReleaseAgentParams` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneReleaseAgentParams` | `seq` | 3 | optional | `uint64` | `_seq` |
| `axis.link.v1.ApiRequestPaneReleaseAgentParams` | `source` | 4 | optional | `string` | `_source` |
| `axis.link.v1.ApiRequestPaneReleaseAgentParams` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneRenameParams` | `label` | 1 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestPaneRenameParams` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneRenameParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneReportAgentParams` | `agent` | 1 | optional | `string` | `_agent` |
| `axis.link.v1.ApiRequestPaneReportAgentParams` | `agent_session_id` | 2 | optional | `string` | `_agent_session_id` |
| `axis.link.v1.ApiRequestPaneReportAgentParams` | `agent_session_path` | 3 | optional | `string` | `_agent_session_path` |
| `axis.link.v1.ApiRequestPaneReportAgentParams` | `custom_status` | 4 | optional | `string` | `_custom_status` |
| `axis.link.v1.ApiRequestPaneReportAgentParams` | `message` | 5 | optional | `string` | `_message` |
| `axis.link.v1.ApiRequestPaneReportAgentParams` | `pane_id` | 6 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneReportAgentParams` | `seq` | 7 | optional | `uint64` | `_seq` |
| `axis.link.v1.ApiRequestPaneReportAgentParams` | `source` | 8 | optional | `string` | `_source` |
| `axis.link.v1.ApiRequestPaneReportAgentParams` | `state` | 9 | optional | `.axis.link.v1.ApiRequestPaneAgentState` | `_state` |
| `axis.link.v1.ApiRequestPaneReportAgentParams` | **reserved** | 10..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneReportAgentSessionParams` | `agent` | 1 | optional | `string` | `_agent` |
| `axis.link.v1.ApiRequestPaneReportAgentSessionParams` | `agent_session_id` | 2 | optional | `string` | `_agent_session_id` |
| `axis.link.v1.ApiRequestPaneReportAgentSessionParams` | `agent_session_path` | 3 | optional | `string` | `_agent_session_path` |
| `axis.link.v1.ApiRequestPaneReportAgentSessionParams` | `pane_id` | 4 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneReportAgentSessionParams` | `seq` | 5 | optional | `uint64` | `_seq` |
| `axis.link.v1.ApiRequestPaneReportAgentSessionParams` | `session_start_source` | 6 | optional | `string` | `_session_start_source` |
| `axis.link.v1.ApiRequestPaneReportAgentSessionParams` | `source` | 7 | optional | `string` | `_source` |
| `axis.link.v1.ApiRequestPaneReportAgentSessionParams` | **reserved** | 8..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `agent` | 1 | optional | `string` | `_agent` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `applies_to_source` | 2 | optional | `string` | `_applies_to_source` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `clear_custom_status` | 3 | optional | `bool` | `_clear_custom_status` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `clear_display_agent` | 4 | optional | `bool` | `_clear_display_agent` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `clear_state_labels` | 5 | optional | `bool` | `_clear_state_labels` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `clear_title` | 6 | optional | `bool` | `_clear_title` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `custom_status` | 7 | optional | `string` | `_custom_status` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `display_agent` | 8 | optional | `string` | `_display_agent` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `pane_id` | 9 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `seq` | 10 | optional | `uint64` | `_seq` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `source` | 11 | optional | `string` | `_source` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `state_labels` | 12 | repeated | `.axis.link.v1.ApiRequestPaneReportMetadataParams.StateLabelsEntry` | `-` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `title` | 13 | optional | `string` | `_title` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | `ttl_ms` | 14 | optional | `uint64` | `_ttl_ms` |
| `axis.link.v1.ApiRequestPaneReportMetadataParams` | **reserved** | 15..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneResizeParams` | `amount` | 1 | optional | `double` | `_amount` |
| `axis.link.v1.ApiRequestPaneResizeParams` | `direction` | 2 | optional | `.axis.link.v1.ApiRequestPaneDirection` | `_direction` |
| `axis.link.v1.ApiRequestPaneResizeParams` | `pane_id` | 3 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneResizeParams` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneSendInputParams` | `keys` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiRequestPaneSendInputParams` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneSendInputParams` | `text` | 3 | optional | `string` | `_text` |
| `axis.link.v1.ApiRequestPaneSendInputParams` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneSendKeysParams` | `keys` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiRequestPaneSendKeysParams` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneSendKeysParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneSendTextParams` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneSendTextParams` | `text` | 2 | optional | `string` | `_text` |
| `axis.link.v1.ApiRequestPaneSendTextParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneSplitParams` | `cwd` | 1 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiRequestPaneSplitParams` | `direction` | 2 | optional | `.axis.link.v1.ApiRequestSplitDirection` | `_direction` |
| `axis.link.v1.ApiRequestPaneSplitParams` | `env` | 3 | repeated | `.axis.link.v1.ApiRequestPaneSplitParams.EnvEntry` | `-` |
| `axis.link.v1.ApiRequestPaneSplitParams` | `focus` | 4 | optional | `bool` | `_focus` |
| `axis.link.v1.ApiRequestPaneSplitParams` | `ratio` | 5 | optional | `double` | `_ratio` |
| `axis.link.v1.ApiRequestPaneSplitParams` | `target_pane_id` | 6 | optional | `string` | `_target_pane_id` |
| `axis.link.v1.ApiRequestPaneSplitParams` | `workspace_id` | 7 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestPaneSplitParams` | **reserved** | 8..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneSwapParams` | `direction` | 1 | optional | `.axis.link.v1.ApiRequestPaneDirection` | `_direction` |
| `axis.link.v1.ApiRequestPaneSwapParams` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneSwapParams` | `source_pane_id` | 3 | optional | `string` | `_source_pane_id` |
| `axis.link.v1.ApiRequestPaneSwapParams` | `target_pane_id` | 4 | optional | `string` | `_target_pane_id` |
| `axis.link.v1.ApiRequestPaneSwapParams` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneTarget` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneTarget` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneTcpListenerResolveParams` | `listener_id` | 1 | optional | `string` | `_listener_id` |
| `axis.link.v1.ApiRequestPaneTcpListenerResolveParams` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneTcpListenerResolveParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneTcpListenersParams` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneTcpListenersParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneWaitForOutputParams` | `lines` | 1 | optional | `uint32` | `_lines` |
| `axis.link.v1.ApiRequestPaneWaitForOutputParams` | `match` | 2 | optional | `.axis.link.v1.ApiRequestOutputMatch` | `_match` |
| `axis.link.v1.ApiRequestPaneWaitForOutputParams` | `pane_id` | 3 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneWaitForOutputParams` | `source` | 4 | optional | `.axis.link.v1.ApiRequestReadSource` | `_source` |
| `axis.link.v1.ApiRequestPaneWaitForOutputParams` | `strip_ansi` | 5 | optional | `bool` | `_strip_ansi` |
| `axis.link.v1.ApiRequestPaneWaitForOutputParams` | `timeout_ms` | 6 | optional | `uint64` | `_timeout_ms` |
| `axis.link.v1.ApiRequestPaneWaitForOutputParams` | **reserved** | 7..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPaneZoomParams` | `mode` | 1 | optional | `.axis.link.v1.ApiRequestPaneZoomMode` | `_mode` |
| `axis.link.v1.ApiRequestPaneZoomParams` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPaneZoomParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPingParams` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginActionInvokeParams` | `action_id` | 1 | optional | `string` | `_action_id` |
| `axis.link.v1.ApiRequestPluginActionInvokeParams` | `context` | 2 | optional | `.axis.link.v1.ApiRequestPluginInvocationContext` | `_context` |
| `axis.link.v1.ApiRequestPluginActionInvokeParams` | `plugin_id` | 3 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiRequestPluginActionInvokeParams` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginActionListParams` | `plugin_id` | 1 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiRequestPluginActionListParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `clicked_url` | 1 | optional | `string` | `_clicked_url` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `correlation_id` | 2 | optional | `string` | `_correlation_id` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `focused_pane_agent` | 3 | optional | `string` | `_focused_pane_agent` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `focused_pane_cwd` | 4 | optional | `string` | `_focused_pane_cwd` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `focused_pane_id` | 5 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `focused_pane_status` | 6 | optional | `.axis.link.v1.ApiRequestAgentStatus` | `_focused_pane_status` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `invocation_source` | 7 | optional | `string` | `_invocation_source` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `link_handler_id` | 8 | optional | `string` | `_link_handler_id` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `selected_text` | 9 | optional | `string` | `_selected_text` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `tab_id` | 10 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `tab_label` | 11 | optional | `string` | `_tab_label` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `workspace_cwd` | 12 | optional | `string` | `_workspace_cwd` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `workspace_id` | 13 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `workspace_label` | 14 | optional | `string` | `_workspace_label` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | `worktree` | 15 | optional | `.axis.link.v1.ApiRequestWorkspaceWorktreeInfo` | `_worktree` |
| `axis.link.v1.ApiRequestPluginInvocationContext` | **reserved** | 16..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginLinkParams` | `enabled` | 1 | optional | `bool` | `_enabled` |
| `axis.link.v1.ApiRequestPluginLinkParams` | `path` | 2 | optional | `string` | `_path` |
| `axis.link.v1.ApiRequestPluginLinkParams` | `source` | 3 | optional | `.axis.link.v1.ApiRequestPluginSourceInfo` | `_source` |
| `axis.link.v1.ApiRequestPluginLinkParams` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginListParams` | `plugin_id` | 1 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiRequestPluginListParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginLogListParams` | `limit` | 1 | optional | `uint32` | `_limit` |
| `axis.link.v1.ApiRequestPluginLogListParams` | `plugin_id` | 2 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiRequestPluginLogListParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginPaneCloseParams` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPluginPaneCloseParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginPaneFocusParams` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestPluginPaneFocusParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginPaneOpenParams` | `cwd` | 1 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiRequestPluginPaneOpenParams` | `direction` | 2 | optional | `.axis.link.v1.ApiRequestSplitDirection` | `_direction` |
| `axis.link.v1.ApiRequestPluginPaneOpenParams` | `entrypoint` | 3 | optional | `string` | `_entrypoint` |
| `axis.link.v1.ApiRequestPluginPaneOpenParams` | `env` | 4 | repeated | `.axis.link.v1.ApiRequestPluginPaneOpenParams.EnvEntry` | `-` |
| `axis.link.v1.ApiRequestPluginPaneOpenParams` | `focus` | 5 | optional | `bool` | `_focus` |
| `axis.link.v1.ApiRequestPluginPaneOpenParams` | `placement` | 6 | optional | `.axis.link.v1.ApiRequestPluginPanePlacement` | `_placement` |
| `axis.link.v1.ApiRequestPluginPaneOpenParams` | `plugin_id` | 7 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiRequestPluginPaneOpenParams` | `target_pane_id` | 8 | optional | `string` | `_target_pane_id` |
| `axis.link.v1.ApiRequestPluginPaneOpenParams` | `workspace_id` | 9 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestPluginPaneOpenParams` | **reserved** | 10..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginSetEnabledParams` | `plugin_id` | 1 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiRequestPluginSetEnabledParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginSourceInfo` | `installed_unix_ms` | 1 | optional | `uint64` | `_installed_unix_ms` |
| `axis.link.v1.ApiRequestPluginSourceInfo` | `kind` | 2 | optional | `.axis.link.v1.ApiRequestPluginSourceKind` | `_kind` |
| `axis.link.v1.ApiRequestPluginSourceInfo` | `managed_path` | 3 | optional | `string` | `_managed_path` |
| `axis.link.v1.ApiRequestPluginSourceInfo` | `owner` | 4 | optional | `string` | `_owner` |
| `axis.link.v1.ApiRequestPluginSourceInfo` | `repo` | 5 | optional | `string` | `_repo` |
| `axis.link.v1.ApiRequestPluginSourceInfo` | `requested_ref` | 6 | optional | `string` | `_requested_ref` |
| `axis.link.v1.ApiRequestPluginSourceInfo` | `resolved_commit` | 7 | optional | `string` | `_resolved_commit` |
| `axis.link.v1.ApiRequestPluginSourceInfo` | `subdir` | 8 | optional | `string` | `_subdir` |
| `axis.link.v1.ApiRequestPluginSourceInfo` | **reserved** | 9..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestPluginUnlinkParams` | `plugin_id` | 1 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiRequestPluginUnlinkParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestServerLiveHandoffParams` | `expected_protocol` | 1 | optional | `uint32` | `_expected_protocol` |
| `axis.link.v1.ApiRequestServerLiveHandoffParams` | `expected_version` | 2 | optional | `string` | `_expected_version` |
| `axis.link.v1.ApiRequestServerLiveHandoffParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscription` | `workspace_created` | 1 | singular | `.axis.link.v1.ApiRequestSubscriptionWorkspaceCreated` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `workspace_updated` | 2 | singular | `.axis.link.v1.ApiRequestSubscriptionWorkspaceUpdated` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `workspace_renamed` | 3 | singular | `.axis.link.v1.ApiRequestSubscriptionWorkspaceRenamed` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `workspace_moved` | 4 | singular | `.axis.link.v1.ApiRequestSubscriptionWorkspaceMoved` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `workspace_closed` | 5 | singular | `.axis.link.v1.ApiRequestSubscriptionWorkspaceClosed` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `workspace_focused` | 6 | singular | `.axis.link.v1.ApiRequestSubscriptionWorkspaceFocused` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `workspace_resources_changed` | 7 | singular | `.axis.link.v1.ApiRequestSubscriptionWorkspaceResourcesChanged` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `workspace_pin_changed` | 8 | singular | `.axis.link.v1.ApiRequestSubscriptionWorkspacePinChanged` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `workspace_lifecycle_changed` | 9 | singular | `.axis.link.v1.ApiRequestSubscriptionWorkspaceLifecycleChanged` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `worktree_created` | 10 | singular | `.axis.link.v1.ApiRequestSubscriptionWorktreeCreated` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `worktree_opened` | 11 | singular | `.axis.link.v1.ApiRequestSubscriptionWorktreeOpened` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `worktree_removed` | 12 | singular | `.axis.link.v1.ApiRequestSubscriptionWorktreeRemoved` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `tab_created` | 13 | singular | `.axis.link.v1.ApiRequestSubscriptionTabCreated` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `tab_closed` | 14 | singular | `.axis.link.v1.ApiRequestSubscriptionTabClosed` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `tab_focused` | 15 | singular | `.axis.link.v1.ApiRequestSubscriptionTabFocused` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `tab_renamed` | 16 | singular | `.axis.link.v1.ApiRequestSubscriptionTabRenamed` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `tab_moved` | 17 | singular | `.axis.link.v1.ApiRequestSubscriptionTabMoved` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `pane_created` | 18 | singular | `.axis.link.v1.ApiRequestSubscriptionPaneCreated` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `pane_closed` | 19 | singular | `.axis.link.v1.ApiRequestSubscriptionPaneClosed` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `pane_focused` | 20 | singular | `.axis.link.v1.ApiRequestSubscriptionPaneFocused` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `pane_moved` | 21 | singular | `.axis.link.v1.ApiRequestSubscriptionPaneMoved` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `pane_exited` | 22 | singular | `.axis.link.v1.ApiRequestSubscriptionPaneExited` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `pane_agent_detected` | 23 | singular | `.axis.link.v1.ApiRequestSubscriptionPaneAgentDetected` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `pane_output_matched` | 24 | singular | `.axis.link.v1.ApiRequestSubscriptionPaneOutputMatched` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `pane_agent_status_changed` | 25 | singular | `.axis.link.v1.ApiRequestSubscriptionPaneAgentStatusChanged` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `pane_scroll_changed` | 26 | singular | `.axis.link.v1.ApiRequestSubscriptionPaneScrollChanged` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `pane_tcp_listeners_changed` | 27 | singular | `.axis.link.v1.ApiRequestSubscriptionPaneTcpListenersChanged` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `layout_updated` | 28 | singular | `.axis.link.v1.ApiRequestSubscriptionLayoutUpdated` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `attention_raised` | 29 | singular | `.axis.link.v1.ApiRequestSubscriptionAttentionRaised` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `attention_updated` | 30 | singular | `.axis.link.v1.ApiRequestSubscriptionAttentionUpdated` | `value` |
| `axis.link.v1.ApiRequestSubscription` | `attention_cleared` | 31 | singular | `.axis.link.v1.ApiRequestSubscriptionAttentionCleared` | `value` |
| `axis.link.v1.ApiRequestSubscription` | **reserved** | 32..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorkspaceCreated` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorkspaceUpdated` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorkspaceRenamed` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorkspaceMoved` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorkspaceClosed` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorkspaceFocused` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorkspaceResourcesChanged` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorkspacePinChanged` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorkspaceLifecycleChanged` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorktreeCreated` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorktreeOpened` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionWorktreeRemoved` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionTabCreated` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionTabClosed` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionTabFocused` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionTabRenamed` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionTabMoved` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionPaneCreated` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionPaneClosed` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionPaneFocused` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionPaneMoved` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionPaneExited` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionPaneAgentDetected` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionPaneOutputMatched` | `lines` | 1 | optional | `uint32` | `_lines` |
| `axis.link.v1.ApiRequestSubscriptionPaneOutputMatched` | `match` | 2 | optional | `.axis.link.v1.ApiRequestOutputMatch` | `_match` |
| `axis.link.v1.ApiRequestSubscriptionPaneOutputMatched` | `pane_id` | 3 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestSubscriptionPaneOutputMatched` | `source` | 4 | optional | `.axis.link.v1.ApiRequestReadSource` | `_source` |
| `axis.link.v1.ApiRequestSubscriptionPaneOutputMatched` | `strip_ansi` | 5 | optional | `bool` | `_strip_ansi` |
| `axis.link.v1.ApiRequestSubscriptionPaneOutputMatched` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionPaneAgentStatusChanged` | `agent_status` | 1 | optional | `.axis.link.v1.ApiRequestAgentStatus` | `_agent_status` |
| `axis.link.v1.ApiRequestSubscriptionPaneAgentStatusChanged` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestSubscriptionPaneAgentStatusChanged` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionPaneScrollChanged` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiRequestSubscriptionPaneScrollChanged` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionPaneTcpListenersChanged` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionLayoutUpdated` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionAttentionRaised` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionAttentionUpdated` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestSubscriptionAttentionCleared` | **reserved** | 1..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestTabCreateParams` | `cwd` | 1 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiRequestTabCreateParams` | `env` | 2 | repeated | `.axis.link.v1.ApiRequestTabCreateParams.EnvEntry` | `-` |
| `axis.link.v1.ApiRequestTabCreateParams` | `focus` | 3 | optional | `bool` | `_focus` |
| `axis.link.v1.ApiRequestTabCreateParams` | `label` | 4 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestTabCreateParams` | `workspace_id` | 5 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestTabCreateParams` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestTabListParams` | `workspace_id` | 1 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestTabListParams` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestTabMoveParams` | `insert_index` | 1 | optional | `uint32` | `_insert_index` |
| `axis.link.v1.ApiRequestTabMoveParams` | `tab_id` | 2 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestTabMoveParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestTabRenameParams` | `label` | 1 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestTabRenameParams` | `tab_id` | 2 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestTabRenameParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestTabTarget` | `tab_id` | 1 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiRequestTabTarget` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestWorkspaceCandidatesParams` | `limit` | 1 | optional | `uint32` | `_limit` |
| `axis.link.v1.ApiRequestWorkspaceCandidatesParams` | `max_depth` | 2 | optional | `uint32` | `_max_depth` |
| `axis.link.v1.ApiRequestWorkspaceCandidatesParams` | `roots` | 3 | repeated | `string` | `-` |
| `axis.link.v1.ApiRequestWorkspaceCandidatesParams` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestWorkspaceCreateParams` | `cwd` | 1 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiRequestWorkspaceCreateParams` | `env` | 2 | repeated | `.axis.link.v1.ApiRequestWorkspaceCreateParams.EnvEntry` | `-` |
| `axis.link.v1.ApiRequestWorkspaceCreateParams` | `focus` | 3 | optional | `bool` | `_focus` |
| `axis.link.v1.ApiRequestWorkspaceCreateParams` | `label` | 4 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestWorkspaceCreateParams` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestWorkspaceExtendParams` | `seconds` | 1 | optional | `uint64` | `_seconds` |
| `axis.link.v1.ApiRequestWorkspaceExtendParams` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestWorkspaceExtendParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestWorkspaceMoveParams` | `insert_index` | 1 | optional | `uint32` | `_insert_index` |
| `axis.link.v1.ApiRequestWorkspaceMoveParams` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestWorkspaceMoveParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestWorkspaceRenameParams` | `label` | 1 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestWorkspaceRenameParams` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestWorkspaceRenameParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestWorkspaceTarget` | `workspace_id` | 1 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestWorkspaceTarget` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestWorkspaceWorktreeInfo` | `checkout_path` | 1 | optional | `string` | `_checkout_path` |
| `axis.link.v1.ApiRequestWorkspaceWorktreeInfo` | `is_linked_worktree` | 2 | optional | `bool` | `_is_linked_worktree` |
| `axis.link.v1.ApiRequestWorkspaceWorktreeInfo` | `repo_key` | 3 | optional | `string` | `_repo_key` |
| `axis.link.v1.ApiRequestWorkspaceWorktreeInfo` | `repo_name` | 4 | optional | `string` | `_repo_name` |
| `axis.link.v1.ApiRequestWorkspaceWorktreeInfo` | `repo_root` | 5 | optional | `string` | `_repo_root` |
| `axis.link.v1.ApiRequestWorkspaceWorktreeInfo` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestWorktreeCreateParams` | `base` | 1 | optional | `string` | `_base` |
| `axis.link.v1.ApiRequestWorktreeCreateParams` | `branch` | 2 | optional | `string` | `_branch` |
| `axis.link.v1.ApiRequestWorktreeCreateParams` | `cwd` | 3 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiRequestWorktreeCreateParams` | `focus` | 4 | optional | `bool` | `_focus` |
| `axis.link.v1.ApiRequestWorktreeCreateParams` | `label` | 5 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestWorktreeCreateParams` | `path` | 6 | optional | `string` | `_path` |
| `axis.link.v1.ApiRequestWorktreeCreateParams` | `workspace_id` | 7 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestWorktreeCreateParams` | **reserved** | 8..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestWorktreeListParams` | `cwd` | 1 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiRequestWorktreeListParams` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestWorktreeListParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestWorktreeOpenParams` | `branch` | 1 | optional | `string` | `_branch` |
| `axis.link.v1.ApiRequestWorktreeOpenParams` | `cwd` | 2 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiRequestWorktreeOpenParams` | `focus` | 3 | optional | `bool` | `_focus` |
| `axis.link.v1.ApiRequestWorktreeOpenParams` | `label` | 4 | optional | `string` | `_label` |
| `axis.link.v1.ApiRequestWorktreeOpenParams` | `path` | 5 | optional | `string` | `_path` |
| `axis.link.v1.ApiRequestWorktreeOpenParams` | `workspace_id` | 6 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestWorktreeOpenParams` | **reserved** | 7..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiRequestWorktreeRemoveParams` | `force` | 1 | optional | `bool` | `_force` |
| `axis.link.v1.ApiRequestWorktreeRemoveParams` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiRequestWorktreeRemoveParams` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultAgentInfo` | `agent` | 1 | optional | `string` | `_agent` |
| `axis.link.v1.ApiResultAgentInfo` | `agent_session` | 2 | optional | `.axis.link.v1.ApiResultAgentSessionInfo` | `_agent_session` |
| `axis.link.v1.ApiResultAgentInfo` | `agent_status` | 3 | optional | `.axis.link.v1.ApiResultAgentStatus` | `_agent_status` |
| `axis.link.v1.ApiResultAgentInfo` | `custom_status` | 4 | optional | `string` | `_custom_status` |
| `axis.link.v1.ApiResultAgentInfo` | `cwd` | 5 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiResultAgentInfo` | `display_agent` | 6 | optional | `string` | `_display_agent` |
| `axis.link.v1.ApiResultAgentInfo` | `focused` | 7 | optional | `bool` | `_focused` |
| `axis.link.v1.ApiResultAgentInfo` | `foreground_cwd` | 8 | optional | `string` | `_foreground_cwd` |
| `axis.link.v1.ApiResultAgentInfo` | `name` | 9 | optional | `string` | `_name` |
| `axis.link.v1.ApiResultAgentInfo` | `pane_id` | 10 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultAgentInfo` | `revision` | 11 | optional | `uint64` | `_revision` |
| `axis.link.v1.ApiResultAgentInfo` | `screen_detection_skipped` | 12 | optional | `bool` | `_screen_detection_skipped` |
| `axis.link.v1.ApiResultAgentInfo` | `state_labels` | 13 | repeated | `.axis.link.v1.ApiResultAgentInfo.StateLabelsEntry` | `-` |
| `axis.link.v1.ApiResultAgentInfo` | `tab_id` | 14 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultAgentInfo` | `terminal_id` | 15 | optional | `string` | `_terminal_id` |
| `axis.link.v1.ApiResultAgentInfo` | `title` | 16 | optional | `string` | `_title` |
| `axis.link.v1.ApiResultAgentInfo` | `workspace_id` | 17 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultAgentInfo` | **reserved** | 18..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultAgentManifestInfo` | `active_version` | 1 | optional | `string` | `_active_version` |
| `axis.link.v1.ApiResultAgentManifestInfo` | `agent` | 2 | optional | `string` | `_agent` |
| `axis.link.v1.ApiResultAgentManifestInfo` | `cached_remote_version` | 3 | optional | `string` | `_cached_remote_version` |
| `axis.link.v1.ApiResultAgentManifestInfo` | `local_override_shadowing_remote` | 4 | optional | `bool` | `_local_override_shadowing_remote` |
| `axis.link.v1.ApiResultAgentManifestInfo` | `remote_last_checked_unix` | 5 | optional | `uint64` | `_remote_last_checked_unix` |
| `axis.link.v1.ApiResultAgentManifestInfo` | `remote_update_error` | 6 | optional | `string` | `_remote_update_error` |
| `axis.link.v1.ApiResultAgentManifestInfo` | `remote_update_result` | 7 | optional | `string` | `_remote_update_result` |
| `axis.link.v1.ApiResultAgentManifestInfo` | `source` | 8 | optional | `string` | `_source` |
| `axis.link.v1.ApiResultAgentManifestInfo` | `source_kind` | 9 | optional | `string` | `_source_kind` |
| `axis.link.v1.ApiResultAgentManifestInfo` | `warning` | 10 | optional | `string` | `_warning` |
| `axis.link.v1.ApiResultAgentManifestInfo` | **reserved** | 11..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultAgentSessionInfo` | `agent` | 1 | optional | `string` | `_agent` |
| `axis.link.v1.ApiResultAgentSessionInfo` | `kind` | 2 | optional | `.axis.link.v1.ApiResultAgentSessionRefKind` | `_kind` |
| `axis.link.v1.ApiResultAgentSessionInfo` | `source` | 3 | optional | `string` | `_source` |
| `axis.link.v1.ApiResultAgentSessionInfo` | `value` | 4 | optional | `string` | `_value` |
| `axis.link.v1.ApiResultAgentSessionInfo` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultAttentionItem` | `body` | 1 | optional | `string` | `_body` |
| `axis.link.v1.ApiResultAttentionItem` | `created_at_unix_ms` | 2 | optional | `uint64` | `_created_at_unix_ms` |
| `axis.link.v1.ApiResultAttentionItem` | `key` | 3 | optional | `string` | `_key` |
| `axis.link.v1.ApiResultAttentionItem` | `pane_id` | 4 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultAttentionItem` | `severity` | 5 | optional | `.axis.link.v1.ApiResultAttentionSeverity` | `_severity` |
| `axis.link.v1.ApiResultAttentionItem` | `source` | 6 | optional | `string` | `_source` |
| `axis.link.v1.ApiResultAttentionItem` | `tab_id` | 7 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultAttentionItem` | `title` | 8 | optional | `string` | `_title` |
| `axis.link.v1.ApiResultAttentionItem` | `updated_at_unix_ms` | 9 | optional | `uint64` | `_updated_at_unix_ms` |
| `axis.link.v1.ApiResultAttentionItem` | `workspace_id` | 10 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultAttentionItem` | **reserved** | 11..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventData` | `workspace_created` | 1 | singular | `.axis.link.v1.ApiResultEventDataWorkspaceCreated` | `value` |
| `axis.link.v1.ApiResultEventData` | `workspace_updated` | 2 | singular | `.axis.link.v1.ApiResultEventDataWorkspaceUpdated` | `value` |
| `axis.link.v1.ApiResultEventData` | `workspace_closed` | 3 | singular | `.axis.link.v1.ApiResultEventDataWorkspaceClosed` | `value` |
| `axis.link.v1.ApiResultEventData` | `workspace_renamed` | 4 | singular | `.axis.link.v1.ApiResultEventDataWorkspaceRenamed` | `value` |
| `axis.link.v1.ApiResultEventData` | `workspace_moved` | 5 | singular | `.axis.link.v1.ApiResultEventDataWorkspaceMoved` | `value` |
| `axis.link.v1.ApiResultEventData` | `workspace_focused` | 6 | singular | `.axis.link.v1.ApiResultEventDataWorkspaceFocused` | `value` |
| `axis.link.v1.ApiResultEventData` | `workspace_resources_changed` | 7 | singular | `.axis.link.v1.ApiResultEventDataWorkspaceResourcesChanged` | `value` |
| `axis.link.v1.ApiResultEventData` | `workspace_pin_changed` | 8 | singular | `.axis.link.v1.ApiResultEventDataWorkspacePinChanged` | `value` |
| `axis.link.v1.ApiResultEventData` | `workspace_lifecycle_changed` | 9 | singular | `.axis.link.v1.ApiResultEventDataWorkspaceLifecycleChanged` | `value` |
| `axis.link.v1.ApiResultEventData` | `worktree_created` | 10 | singular | `.axis.link.v1.ApiResultEventDataWorktreeCreated` | `value` |
| `axis.link.v1.ApiResultEventData` | `worktree_opened` | 11 | singular | `.axis.link.v1.ApiResultEventDataWorktreeOpened` | `value` |
| `axis.link.v1.ApiResultEventData` | `worktree_removed` | 12 | singular | `.axis.link.v1.ApiResultEventDataWorktreeRemoved` | `value` |
| `axis.link.v1.ApiResultEventData` | `tab_created` | 13 | singular | `.axis.link.v1.ApiResultEventDataTabCreated` | `value` |
| `axis.link.v1.ApiResultEventData` | `tab_closed` | 14 | singular | `.axis.link.v1.ApiResultEventDataTabClosed` | `value` |
| `axis.link.v1.ApiResultEventData` | `tab_renamed` | 15 | singular | `.axis.link.v1.ApiResultEventDataTabRenamed` | `value` |
| `axis.link.v1.ApiResultEventData` | `tab_moved` | 16 | singular | `.axis.link.v1.ApiResultEventDataTabMoved` | `value` |
| `axis.link.v1.ApiResultEventData` | `tab_focused` | 17 | singular | `.axis.link.v1.ApiResultEventDataTabFocused` | `value` |
| `axis.link.v1.ApiResultEventData` | `pane_created` | 18 | singular | `.axis.link.v1.ApiResultEventDataPaneCreated` | `value` |
| `axis.link.v1.ApiResultEventData` | `pane_closed` | 19 | singular | `.axis.link.v1.ApiResultEventDataPaneClosed` | `value` |
| `axis.link.v1.ApiResultEventData` | `pane_focused` | 20 | singular | `.axis.link.v1.ApiResultEventDataPaneFocused` | `value` |
| `axis.link.v1.ApiResultEventData` | `pane_moved` | 21 | singular | `.axis.link.v1.ApiResultEventDataPaneMoved` | `value` |
| `axis.link.v1.ApiResultEventData` | `pane_output_changed` | 22 | singular | `.axis.link.v1.ApiResultEventDataPaneOutputChanged` | `value` |
| `axis.link.v1.ApiResultEventData` | `pane_exited` | 23 | singular | `.axis.link.v1.ApiResultEventDataPaneExited` | `value` |
| `axis.link.v1.ApiResultEventData` | `pane_agent_detected` | 24 | singular | `.axis.link.v1.ApiResultEventDataPaneAgentDetected` | `value` |
| `axis.link.v1.ApiResultEventData` | `pane_agent_status_changed` | 25 | singular | `.axis.link.v1.ApiResultEventDataPaneAgentStatusChanged` | `value` |
| `axis.link.v1.ApiResultEventData` | `pane_tcp_listeners_changed` | 26 | singular | `.axis.link.v1.ApiResultEventDataPaneTcpListenersChanged` | `value` |
| `axis.link.v1.ApiResultEventData` | `layout_updated` | 27 | singular | `.axis.link.v1.ApiResultEventDataLayoutUpdated` | `value` |
| `axis.link.v1.ApiResultEventData` | `attention_raised` | 28 | singular | `.axis.link.v1.ApiResultEventDataAttentionRaised` | `value` |
| `axis.link.v1.ApiResultEventData` | `attention_updated` | 29 | singular | `.axis.link.v1.ApiResultEventDataAttentionUpdated` | `value` |
| `axis.link.v1.ApiResultEventData` | `attention_cleared` | 30 | singular | `.axis.link.v1.ApiResultEventDataAttentionCleared` | `value` |
| `axis.link.v1.ApiResultEventData` | **reserved** | 31..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorkspaceCreated` | `workspace` | 1 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_workspace` |
| `axis.link.v1.ApiResultEventDataWorkspaceCreated` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorkspaceUpdated` | `workspace` | 1 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_workspace` |
| `axis.link.v1.ApiResultEventDataWorkspaceUpdated` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorkspaceClosed` | `workspace` | 1 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_workspace` |
| `axis.link.v1.ApiResultEventDataWorkspaceClosed` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataWorkspaceClosed` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorkspaceRenamed` | `label` | 1 | optional | `string` | `_label` |
| `axis.link.v1.ApiResultEventDataWorkspaceRenamed` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataWorkspaceRenamed` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorkspaceMoved` | `insert_index` | 1 | optional | `uint32` | `_insert_index` |
| `axis.link.v1.ApiResultEventDataWorkspaceMoved` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataWorkspaceMoved` | `workspaces` | 3 | repeated | `.axis.link.v1.ApiResultWorkspaceInfo` | `-` |
| `axis.link.v1.ApiResultEventDataWorkspaceMoved` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorkspaceFocused` | `workspace_id` | 1 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataWorkspaceFocused` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorkspaceResourcesChanged` | `action` | 1 | optional | `string` | `_action` |
| `axis.link.v1.ApiResultEventDataWorkspaceResourcesChanged` | `resources` | 2 | optional | `.axis.link.v1.ApiResultWorkspaceResources` | `_resources` |
| `axis.link.v1.ApiResultEventDataWorkspaceResourcesChanged` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorkspacePinChanged` | `pinned` | 1 | optional | `bool` | `_pinned` |
| `axis.link.v1.ApiResultEventDataWorkspacePinChanged` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataWorkspacePinChanged` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorkspaceLifecycleChanged` | `from` | 1 | optional | `.axis.link.v1.ApiResultLifecyclePhase` | `_from` |
| `axis.link.v1.ApiResultEventDataWorkspaceLifecycleChanged` | `lifecycle` | 2 | optional | `.axis.link.v1.ApiResultWorkspaceLifecycle` | `_lifecycle` |
| `axis.link.v1.ApiResultEventDataWorkspaceLifecycleChanged` | `reason` | 3 | optional | `string` | `_reason` |
| `axis.link.v1.ApiResultEventDataWorkspaceLifecycleChanged` | `workspace_id` | 4 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataWorkspaceLifecycleChanged` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorktreeCreated` | `workspace` | 1 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_workspace` |
| `axis.link.v1.ApiResultEventDataWorktreeCreated` | `worktree` | 2 | optional | `.axis.link.v1.ApiResultWorktreeInfo` | `_worktree` |
| `axis.link.v1.ApiResultEventDataWorktreeCreated` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorktreeOpened` | `already_open` | 1 | optional | `bool` | `_already_open` |
| `axis.link.v1.ApiResultEventDataWorktreeOpened` | `workspace` | 2 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_workspace` |
| `axis.link.v1.ApiResultEventDataWorktreeOpened` | `worktree` | 3 | optional | `.axis.link.v1.ApiResultWorktreeInfo` | `_worktree` |
| `axis.link.v1.ApiResultEventDataWorktreeOpened` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataWorktreeRemoved` | `forced` | 1 | optional | `bool` | `_forced` |
| `axis.link.v1.ApiResultEventDataWorktreeRemoved` | `workspace` | 2 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_workspace` |
| `axis.link.v1.ApiResultEventDataWorktreeRemoved` | `workspace_id` | 3 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataWorktreeRemoved` | `worktree` | 4 | optional | `.axis.link.v1.ApiResultWorktreeInfo` | `_worktree` |
| `axis.link.v1.ApiResultEventDataWorktreeRemoved` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataTabCreated` | `tab` | 1 | optional | `.axis.link.v1.ApiResultTabInfo` | `_tab` |
| `axis.link.v1.ApiResultEventDataTabCreated` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataTabClosed` | `tab_id` | 1 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultEventDataTabClosed` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataTabClosed` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataTabRenamed` | `label` | 1 | optional | `string` | `_label` |
| `axis.link.v1.ApiResultEventDataTabRenamed` | `tab_id` | 2 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultEventDataTabRenamed` | `workspace_id` | 3 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataTabRenamed` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataTabMoved` | `insert_index` | 1 | optional | `uint32` | `_insert_index` |
| `axis.link.v1.ApiResultEventDataTabMoved` | `tab_id` | 2 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultEventDataTabMoved` | `tabs` | 3 | repeated | `.axis.link.v1.ApiResultTabInfo` | `-` |
| `axis.link.v1.ApiResultEventDataTabMoved` | `workspace_id` | 4 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataTabMoved` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataTabFocused` | `tab_id` | 1 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultEventDataTabFocused` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataTabFocused` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataPaneCreated` | `pane` | 1 | optional | `.axis.link.v1.ApiResultPaneInfo` | `_pane` |
| `axis.link.v1.ApiResultEventDataPaneCreated` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataPaneClosed` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultEventDataPaneClosed` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataPaneClosed` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataPaneFocused` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultEventDataPaneFocused` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataPaneFocused` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataPaneMoved` | `closed_tab_id` | 1 | optional | `string` | `_closed_tab_id` |
| `axis.link.v1.ApiResultEventDataPaneMoved` | `closed_workspace_id` | 2 | optional | `string` | `_closed_workspace_id` |
| `axis.link.v1.ApiResultEventDataPaneMoved` | `created_tab` | 3 | optional | `.axis.link.v1.ApiResultTabInfo` | `_created_tab` |
| `axis.link.v1.ApiResultEventDataPaneMoved` | `created_workspace` | 4 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_created_workspace` |
| `axis.link.v1.ApiResultEventDataPaneMoved` | `pane` | 5 | optional | `.axis.link.v1.ApiResultPaneInfo` | `_pane` |
| `axis.link.v1.ApiResultEventDataPaneMoved` | `previous_pane_id` | 6 | optional | `string` | `_previous_pane_id` |
| `axis.link.v1.ApiResultEventDataPaneMoved` | `previous_tab_id` | 7 | optional | `string` | `_previous_tab_id` |
| `axis.link.v1.ApiResultEventDataPaneMoved` | `previous_workspace_id` | 8 | optional | `string` | `_previous_workspace_id` |
| `axis.link.v1.ApiResultEventDataPaneMoved` | **reserved** | 9..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataPaneOutputChanged` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultEventDataPaneOutputChanged` | `revision` | 2 | optional | `uint64` | `_revision` |
| `axis.link.v1.ApiResultEventDataPaneOutputChanged` | `workspace_id` | 3 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataPaneOutputChanged` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataPaneExited` | `pane_id` | 1 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultEventDataPaneExited` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataPaneExited` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataPaneAgentDetected` | `agent` | 1 | optional | `string` | `_agent` |
| `axis.link.v1.ApiResultEventDataPaneAgentDetected` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultEventDataPaneAgentDetected` | `workspace_id` | 3 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataPaneAgentDetected` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataPaneAgentStatusChanged` | `agent` | 1 | optional | `string` | `_agent` |
| `axis.link.v1.ApiResultEventDataPaneAgentStatusChanged` | `agent_status` | 2 | optional | `.axis.link.v1.ApiResultAgentStatus` | `_agent_status` |
| `axis.link.v1.ApiResultEventDataPaneAgentStatusChanged` | `custom_status` | 3 | optional | `string` | `_custom_status` |
| `axis.link.v1.ApiResultEventDataPaneAgentStatusChanged` | `display_agent` | 4 | optional | `string` | `_display_agent` |
| `axis.link.v1.ApiResultEventDataPaneAgentStatusChanged` | `pane_id` | 5 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultEventDataPaneAgentStatusChanged` | `state_labels` | 6 | repeated | `.axis.link.v1.ApiResultEventDataPaneAgentStatusChanged.StateLabelsEntry` | `-` |
| `axis.link.v1.ApiResultEventDataPaneAgentStatusChanged` | `title` | 7 | optional | `string` | `_title` |
| `axis.link.v1.ApiResultEventDataPaneAgentStatusChanged` | `workspace_id` | 8 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataPaneAgentStatusChanged` | **reserved** | 9..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataPaneTcpListenersChanged` | `generation` | 1 | optional | `uint64` | `_generation` |
| `axis.link.v1.ApiResultEventDataPaneTcpListenersChanged` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultEventDataPaneTcpListenersChanged` | `workspace_id` | 3 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultEventDataPaneTcpListenersChanged` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataLayoutUpdated` | `layout` | 1 | optional | `.axis.link.v1.ApiResultPaneLayoutSnapshot` | `_layout` |
| `axis.link.v1.ApiResultEventDataLayoutUpdated` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataAttentionRaised` | `item` | 1 | optional | `.axis.link.v1.ApiResultAttentionItem` | `_item` |
| `axis.link.v1.ApiResultEventDataAttentionRaised` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataAttentionUpdated` | `item` | 1 | optional | `.axis.link.v1.ApiResultAttentionItem` | `_item` |
| `axis.link.v1.ApiResultEventDataAttentionUpdated` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventDataAttentionCleared` | `item` | 1 | optional | `.axis.link.v1.ApiResultAttentionItem` | `_item` |
| `axis.link.v1.ApiResultEventDataAttentionCleared` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultEventEnvelope` | `data` | 1 | optional | `.axis.link.v1.ApiResultEventData` | `_data` |
| `axis.link.v1.ApiResultEventEnvelope` | `event` | 2 | optional | `.axis.link.v1.ApiResultEventKind` | `_event` |
| `axis.link.v1.ApiResultEventEnvelope` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `actions` | 1 | repeated | `.axis.link.v1.ApiResultPluginManifestAction` | `-` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `build` | 2 | repeated | `.axis.link.v1.ApiResultPluginManifestBuild` | `-` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `description` | 3 | optional | `string` | `_description` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `enabled` | 4 | optional | `bool` | `_enabled` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `events` | 5 | repeated | `.axis.link.v1.ApiResultPluginManifestEventHook` | `-` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `link_handlers` | 6 | repeated | `.axis.link.v1.ApiResultPluginManifestLinkHandler` | `-` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `manifest_path` | 7 | optional | `string` | `_manifest_path` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `min_axis_version` | 8 | optional | `string` | `_min_axis_version` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `name` | 9 | optional | `string` | `_name` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `panes` | 10 | repeated | `.axis.link.v1.ApiResultPluginManifestPane` | `-` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `platforms` | 11 | repeated | `.axis.link.v1.ApiResultPluginPlatform` | `-` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `plugin_id` | 12 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `plugin_root` | 13 | optional | `string` | `_plugin_root` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `source` | 14 | optional | `.axis.link.v1.ApiResultPluginSourceInfo` | `_source` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `version` | 15 | optional | `string` | `_version` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | `warnings` | 16 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultInstalledPluginInfo` | **reserved** | 17..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultIntegrationInstallResult` | `messages` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultIntegrationInstallResult` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultIntegrationUninstallResult` | `messages` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultIntegrationUninstallResult` | **reserved** | 2..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultLayoutDescription` | `focused_pane_id` | 1 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.ApiResultLayoutDescription` | `root` | 2 | optional | `.axis.link.v1.ApiResultLayoutNode` | `_root` |
| `axis.link.v1.ApiResultLayoutDescription` | `tab_id` | 3 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultLayoutDescription` | `workspace_id` | 4 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultLayoutDescription` | `zoomed` | 5 | optional | `bool` | `_zoomed` |
| `axis.link.v1.ApiResultLayoutDescription` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultLayoutNode` | `pane` | 1 | singular | `.axis.link.v1.ApiResultLayoutNodePane` | `value` |
| `axis.link.v1.ApiResultLayoutNode` | `split` | 2 | singular | `.axis.link.v1.ApiResultLayoutNodeSplit` | `value` |
| `axis.link.v1.ApiResultLayoutNode` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultLayoutNodePane` | `command` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultLayoutNodePane` | `cwd` | 2 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiResultLayoutNodePane` | `env` | 3 | repeated | `.axis.link.v1.ApiResultLayoutNodePane.EnvEntry` | `-` |
| `axis.link.v1.ApiResultLayoutNodePane` | `label` | 4 | optional | `string` | `_label` |
| `axis.link.v1.ApiResultLayoutNodePane` | `pane_id` | 5 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultLayoutNodePane` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultLayoutNodeSplit` | `direction` | 1 | optional | `.axis.link.v1.ApiResultSplitDirection` | `_direction` |
| `axis.link.v1.ApiResultLayoutNodeSplit` | `first` | 2 | optional | `.axis.link.v1.ApiResultLayoutNode` | `_first` |
| `axis.link.v1.ApiResultLayoutNodeSplit` | `ratio` | 3 | optional | `double` | `_ratio` |
| `axis.link.v1.ApiResultLayoutNodeSplit` | `second` | 4 | optional | `.axis.link.v1.ApiResultLayoutNode` | `_second` |
| `axis.link.v1.ApiResultLayoutNodeSplit` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneEdgesResult` | `down` | 1 | optional | `bool` | `_down` |
| `axis.link.v1.ApiResultPaneEdgesResult` | `layout` | 2 | optional | `.axis.link.v1.ApiResultPaneLayoutSnapshot` | `_layout` |
| `axis.link.v1.ApiResultPaneEdgesResult` | `left` | 3 | optional | `bool` | `_left` |
| `axis.link.v1.ApiResultPaneEdgesResult` | `pane_id` | 4 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultPaneEdgesResult` | `right` | 5 | optional | `bool` | `_right` |
| `axis.link.v1.ApiResultPaneEdgesResult` | `up` | 6 | optional | `bool` | `_up` |
| `axis.link.v1.ApiResultPaneEdgesResult` | **reserved** | 7..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneFocusDirectionResult` | `changed` | 1 | optional | `bool` | `_changed` |
| `axis.link.v1.ApiResultPaneFocusDirectionResult` | `focused_pane_id` | 2 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.ApiResultPaneFocusDirectionResult` | `layout` | 3 | optional | `.axis.link.v1.ApiResultPaneLayoutSnapshot` | `_layout` |
| `axis.link.v1.ApiResultPaneFocusDirectionResult` | `reason` | 4 | optional | `.axis.link.v1.ApiResultPaneFocusDirectionReason` | `_reason` |
| `axis.link.v1.ApiResultPaneFocusDirectionResult` | `source_pane_id` | 5 | optional | `string` | `_source_pane_id` |
| `axis.link.v1.ApiResultPaneFocusDirectionResult` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneInfo` | `agent` | 1 | optional | `string` | `_agent` |
| `axis.link.v1.ApiResultPaneInfo` | `agent_session` | 2 | optional | `.axis.link.v1.ApiResultAgentSessionInfo` | `_agent_session` |
| `axis.link.v1.ApiResultPaneInfo` | `agent_status` | 3 | optional | `.axis.link.v1.ApiResultAgentStatus` | `_agent_status` |
| `axis.link.v1.ApiResultPaneInfo` | `custom_status` | 4 | optional | `string` | `_custom_status` |
| `axis.link.v1.ApiResultPaneInfo` | `cwd` | 5 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiResultPaneInfo` | `display_agent` | 6 | optional | `string` | `_display_agent` |
| `axis.link.v1.ApiResultPaneInfo` | `focused` | 7 | optional | `bool` | `_focused` |
| `axis.link.v1.ApiResultPaneInfo` | `foreground_cwd` | 8 | optional | `string` | `_foreground_cwd` |
| `axis.link.v1.ApiResultPaneInfo` | `label` | 9 | optional | `string` | `_label` |
| `axis.link.v1.ApiResultPaneInfo` | `pane_id` | 10 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultPaneInfo` | `revision` | 11 | optional | `uint64` | `_revision` |
| `axis.link.v1.ApiResultPaneInfo` | `scroll` | 12 | optional | `.axis.link.v1.ApiResultPaneScrollInfo` | `_scroll` |
| `axis.link.v1.ApiResultPaneInfo` | `state_labels` | 13 | repeated | `.axis.link.v1.ApiResultPaneInfo.StateLabelsEntry` | `-` |
| `axis.link.v1.ApiResultPaneInfo` | `tab_id` | 14 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultPaneInfo` | `terminal_id` | 15 | optional | `string` | `_terminal_id` |
| `axis.link.v1.ApiResultPaneInfo` | `title` | 16 | optional | `string` | `_title` |
| `axis.link.v1.ApiResultPaneInfo` | `workspace_id` | 17 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultPaneInfo` | **reserved** | 18..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneLayoutPane` | `focused` | 1 | optional | `bool` | `_focused` |
| `axis.link.v1.ApiResultPaneLayoutPane` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultPaneLayoutPane` | `rect` | 3 | optional | `.axis.link.v1.ApiResultPaneLayoutRect` | `_rect` |
| `axis.link.v1.ApiResultPaneLayoutPane` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneLayoutRect` | `height` | 1 | optional | `uint32` | `_height` |
| `axis.link.v1.ApiResultPaneLayoutRect` | `width` | 2 | optional | `uint32` | `_width` |
| `axis.link.v1.ApiResultPaneLayoutRect` | `x` | 3 | optional | `uint32` | `_x` |
| `axis.link.v1.ApiResultPaneLayoutRect` | `y` | 4 | optional | `uint32` | `_y` |
| `axis.link.v1.ApiResultPaneLayoutRect` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneLayoutSnapshot` | `area` | 1 | optional | `.axis.link.v1.ApiResultPaneLayoutRect` | `_area` |
| `axis.link.v1.ApiResultPaneLayoutSnapshot` | `focused_pane_id` | 2 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.ApiResultPaneLayoutSnapshot` | `panes` | 3 | repeated | `.axis.link.v1.ApiResultPaneLayoutPane` | `-` |
| `axis.link.v1.ApiResultPaneLayoutSnapshot` | `splits` | 4 | repeated | `.axis.link.v1.ApiResultPaneLayoutSplit` | `-` |
| `axis.link.v1.ApiResultPaneLayoutSnapshot` | `tab_id` | 5 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultPaneLayoutSnapshot` | `workspace_id` | 6 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultPaneLayoutSnapshot` | `zoomed` | 7 | optional | `bool` | `_zoomed` |
| `axis.link.v1.ApiResultPaneLayoutSnapshot` | **reserved** | 8..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneLayoutSplit` | `direction` | 1 | optional | `.axis.link.v1.ApiResultSplitDirection` | `_direction` |
| `axis.link.v1.ApiResultPaneLayoutSplit` | `id` | 2 | optional | `string` | `_id` |
| `axis.link.v1.ApiResultPaneLayoutSplit` | `ratio` | 3 | optional | `double` | `_ratio` |
| `axis.link.v1.ApiResultPaneLayoutSplit` | `rect` | 4 | optional | `.axis.link.v1.ApiResultPaneLayoutRect` | `_rect` |
| `axis.link.v1.ApiResultPaneLayoutSplit` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneMoveResult` | `changed` | 1 | optional | `bool` | `_changed` |
| `axis.link.v1.ApiResultPaneMoveResult` | `closed_tab_id` | 2 | optional | `string` | `_closed_tab_id` |
| `axis.link.v1.ApiResultPaneMoveResult` | `closed_workspace_id` | 3 | optional | `string` | `_closed_workspace_id` |
| `axis.link.v1.ApiResultPaneMoveResult` | `created_tab` | 4 | optional | `.axis.link.v1.ApiResultTabInfo` | `_created_tab` |
| `axis.link.v1.ApiResultPaneMoveResult` | `created_workspace` | 5 | optional | `.axis.link.v1.ApiResultWorkspaceInfo` | `_created_workspace` |
| `axis.link.v1.ApiResultPaneMoveResult` | `focused_pane_id` | 6 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.ApiResultPaneMoveResult` | `pane` | 7 | optional | `.axis.link.v1.ApiResultPaneInfo` | `_pane` |
| `axis.link.v1.ApiResultPaneMoveResult` | `previous_pane_id` | 8 | optional | `string` | `_previous_pane_id` |
| `axis.link.v1.ApiResultPaneMoveResult` | `previous_tab_id` | 9 | optional | `string` | `_previous_tab_id` |
| `axis.link.v1.ApiResultPaneMoveResult` | `previous_workspace_id` | 10 | optional | `string` | `_previous_workspace_id` |
| `axis.link.v1.ApiResultPaneMoveResult` | `reason` | 11 | optional | `.axis.link.v1.ApiResultPaneMoveReason` | `_reason` |
| `axis.link.v1.ApiResultPaneMoveResult` | `source_layout` | 12 | optional | `.axis.link.v1.ApiResultPaneLayoutSnapshot` | `_source_layout` |
| `axis.link.v1.ApiResultPaneMoveResult` | `target_layout` | 13 | optional | `.axis.link.v1.ApiResultPaneLayoutSnapshot` | `_target_layout` |
| `axis.link.v1.ApiResultPaneMoveResult` | **reserved** | 14..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneNeighborResult` | `direction` | 1 | optional | `.axis.link.v1.ApiResultPaneDirection` | `_direction` |
| `axis.link.v1.ApiResultPaneNeighborResult` | `layout` | 2 | optional | `.axis.link.v1.ApiResultPaneLayoutSnapshot` | `_layout` |
| `axis.link.v1.ApiResultPaneNeighborResult` | `neighbor_pane_id` | 3 | optional | `string` | `_neighbor_pane_id` |
| `axis.link.v1.ApiResultPaneNeighborResult` | `pane_id` | 4 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultPaneNeighborResult` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneProcess` | `depth` | 1 | optional | `uint32` | `_depth` |
| `axis.link.v1.ApiResultPaneProcess` | `executable` | 2 | optional | `string` | `_executable` |
| `axis.link.v1.ApiResultPaneProcess` | `parent_pid` | 3 | optional | `uint32` | `_parent_pid` |
| `axis.link.v1.ApiResultPaneProcess` | `pid` | 4 | optional | `uint32` | `_pid` |
| `axis.link.v1.ApiResultPaneProcess` | **reserved** | 5..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneProcessInfo` | `foreground_process_group_id` | 1 | optional | `uint32` | `_foreground_process_group_id` |
| `axis.link.v1.ApiResultPaneProcessInfo` | `foreground_processes` | 2 | repeated | `.axis.link.v1.ApiResultPaneProcessInfoProcess` | `-` |
| `axis.link.v1.ApiResultPaneProcessInfo` | `pane_id` | 3 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultPaneProcessInfo` | `process_snapshot_authoritative` | 4 | optional | `bool` | `_process_snapshot_authoritative` |
| `axis.link.v1.ApiResultPaneProcessInfo` | `process_snapshot_complete` | 5 | optional | `bool` | `_process_snapshot_complete` |
| `axis.link.v1.ApiResultPaneProcessInfo` | `process_snapshot_supported` | 6 | optional | `bool` | `_process_snapshot_supported` |
| `axis.link.v1.ApiResultPaneProcessInfo` | `processes` | 7 | repeated | `.axis.link.v1.ApiResultPaneProcess` | `-` |
| `axis.link.v1.ApiResultPaneProcessInfo` | `shell_pid` | 8 | optional | `uint32` | `_shell_pid` |
| `axis.link.v1.ApiResultPaneProcessInfo` | `tty` | 9 | optional | `string` | `_tty` |
| `axis.link.v1.ApiResultPaneProcessInfo` | **reserved** | 10..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneProcessInfoProcess` | `argv` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultPaneProcessInfoProcess` | `argv0` | 2 | optional | `string` | `_argv0` |
| `axis.link.v1.ApiResultPaneProcessInfoProcess` | `cmdline` | 3 | optional | `string` | `_cmdline` |
| `axis.link.v1.ApiResultPaneProcessInfoProcess` | `cwd` | 4 | optional | `string` | `_cwd` |
| `axis.link.v1.ApiResultPaneProcessInfoProcess` | `name` | 5 | optional | `string` | `_name` |
| `axis.link.v1.ApiResultPaneProcessInfoProcess` | `pid` | 6 | optional | `uint32` | `_pid` |
| `axis.link.v1.ApiResultPaneProcessInfoProcess` | **reserved** | 7..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneReadResult` | `format` | 1 | optional | `.axis.link.v1.ApiResultReadFormat` | `_format` |
| `axis.link.v1.ApiResultPaneReadResult` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultPaneReadResult` | `revision` | 3 | optional | `uint64` | `_revision` |
| `axis.link.v1.ApiResultPaneReadResult` | `source` | 4 | optional | `.axis.link.v1.ApiResultReadSource` | `_source` |
| `axis.link.v1.ApiResultPaneReadResult` | `tab_id` | 5 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultPaneReadResult` | `text` | 6 | optional | `string` | `_text` |
| `axis.link.v1.ApiResultPaneReadResult` | `truncated` | 7 | optional | `bool` | `_truncated` |
| `axis.link.v1.ApiResultPaneReadResult` | `workspace_id` | 8 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultPaneReadResult` | **reserved** | 9..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneResizeResult` | `changed` | 1 | optional | `bool` | `_changed` |
| `axis.link.v1.ApiResultPaneResizeResult` | `focused_pane_id` | 2 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.ApiResultPaneResizeResult` | `layout` | 3 | optional | `.axis.link.v1.ApiResultPaneLayoutSnapshot` | `_layout` |
| `axis.link.v1.ApiResultPaneResizeResult` | `pane_id` | 4 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultPaneResizeResult` | `reason` | 5 | optional | `.axis.link.v1.ApiResultPaneResizeReason` | `_reason` |
| `axis.link.v1.ApiResultPaneResizeResult` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneScrollInfo` | `max_offset_from_bottom` | 1 | optional | `uint64` | `_max_offset_from_bottom` |
| `axis.link.v1.ApiResultPaneScrollInfo` | `offset_from_bottom` | 2 | optional | `uint64` | `_offset_from_bottom` |
| `axis.link.v1.ApiResultPaneScrollInfo` | `viewport_rows` | 3 | optional | `uint64` | `_viewport_rows` |
| `axis.link.v1.ApiResultPaneScrollInfo` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneSwapResult` | `changed` | 1 | optional | `bool` | `_changed` |
| `axis.link.v1.ApiResultPaneSwapResult` | `focused_pane_id` | 2 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.ApiResultPaneSwapResult` | `layout` | 3 | optional | `.axis.link.v1.ApiResultPaneLayoutSnapshot` | `_layout` |
| `axis.link.v1.ApiResultPaneSwapResult` | `reason` | 4 | optional | `.axis.link.v1.ApiResultPaneSwapReason` | `_reason` |
| `axis.link.v1.ApiResultPaneSwapResult` | `source_pane_id` | 5 | optional | `string` | `_source_pane_id` |
| `axis.link.v1.ApiResultPaneSwapResult` | `target_pane_id` | 6 | optional | `string` | `_target_pane_id` |
| `axis.link.v1.ApiResultPaneSwapResult` | **reserved** | 7..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneTcpDialEndpoint` | `address` | 1 | optional | `string` | `_address` |
| `axis.link.v1.ApiResultPaneTcpDialEndpoint` | `port` | 2 | optional | `uint32` | `_port` |
| `axis.link.v1.ApiResultPaneTcpDialEndpoint` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneTcpListener` | `bind` | 1 | optional | `.axis.link.v1.ApiResultTcpListenerBind` | `_bind` |
| `axis.link.v1.ApiResultPaneTcpListener` | `family` | 2 | optional | `.axis.link.v1.ApiResultTcpListenerFamily` | `_family` |
| `axis.link.v1.ApiResultPaneTcpListener` | `id` | 3 | optional | `string` | `_id` |
| `axis.link.v1.ApiResultPaneTcpListener` | `pid` | 4 | optional | `uint32` | `_pid` |
| `axis.link.v1.ApiResultPaneTcpListener` | `port` | 5 | optional | `uint32` | `_port` |
| `axis.link.v1.ApiResultPaneTcpListener` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneTcpListenerSnapshot` | `authoritative` | 1 | optional | `bool` | `_authoritative` |
| `axis.link.v1.ApiResultPaneTcpListenerSnapshot` | `complete` | 2 | optional | `bool` | `_complete` |
| `axis.link.v1.ApiResultPaneTcpListenerSnapshot` | `generation` | 3 | optional | `uint64` | `_generation` |
| `axis.link.v1.ApiResultPaneTcpListenerSnapshot` | `listeners` | 4 | repeated | `.axis.link.v1.ApiResultPaneTcpListener` | `-` |
| `axis.link.v1.ApiResultPaneTcpListenerSnapshot` | `pane_id` | 5 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultPaneTcpListenerSnapshot` | `supported` | 6 | optional | `bool` | `_supported` |
| `axis.link.v1.ApiResultPaneTcpListenerSnapshot` | **reserved** | 7..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPaneZoomResult` | `changed` | 1 | optional | `bool` | `_changed` |
| `axis.link.v1.ApiResultPaneZoomResult` | `focus_changed` | 2 | optional | `bool` | `_focus_changed` |
| `axis.link.v1.ApiResultPaneZoomResult` | `focused_pane_id` | 3 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.ApiResultPaneZoomResult` | `layout` | 4 | optional | `.axis.link.v1.ApiResultPaneLayoutSnapshot` | `_layout` |
| `axis.link.v1.ApiResultPaneZoomResult` | `pane_id` | 5 | optional | `string` | `_pane_id` |
| `axis.link.v1.ApiResultPaneZoomResult` | `reason` | 6 | optional | `.axis.link.v1.ApiResultPaneZoomReason` | `_reason` |
| `axis.link.v1.ApiResultPaneZoomResult` | `zoom_changed` | 7 | optional | `bool` | `_zoom_changed` |
| `axis.link.v1.ApiResultPaneZoomResult` | `zoomed` | 8 | optional | `bool` | `_zoomed` |
| `axis.link.v1.ApiResultPaneZoomResult` | **reserved** | 9..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPluginActionInfo` | `action_id` | 1 | optional | `string` | `_action_id` |
| `axis.link.v1.ApiResultPluginActionInfo` | `command` | 2 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultPluginActionInfo` | `contexts` | 3 | repeated | `.axis.link.v1.ApiResultPluginActionContext` | `-` |
| `axis.link.v1.ApiResultPluginActionInfo` | `description` | 4 | optional | `string` | `_description` |
| `axis.link.v1.ApiResultPluginActionInfo` | `platforms` | 5 | repeated | `.axis.link.v1.ApiResultPluginPlatform` | `-` |
| `axis.link.v1.ApiResultPluginActionInfo` | `plugin_id` | 6 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiResultPluginActionInfo` | `title` | 7 | optional | `string` | `_title` |
| `axis.link.v1.ApiResultPluginActionInfo` | **reserved** | 8..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `action_id` | 1 | optional | `string` | `_action_id` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `command` | 2 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `error` | 3 | optional | `string` | `_error` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `event` | 4 | optional | `string` | `_event` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `exit_code` | 5 | optional | `int32` | `_exit_code` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `finished_unix_ms` | 6 | optional | `uint64` | `_finished_unix_ms` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `log_id` | 7 | optional | `string` | `_log_id` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `plugin_id` | 8 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `started_unix_ms` | 9 | optional | `uint64` | `_started_unix_ms` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `status` | 10 | optional | `.axis.link.v1.ApiResultPluginCommandStatus` | `_status` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `stderr` | 11 | optional | `string` | `_stderr` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | `stdout` | 12 | optional | `string` | `_stdout` |
| `axis.link.v1.ApiResultPluginCommandLogInfo` | **reserved** | 13..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPluginInvocationContext` | `clicked_url` | 1 | optional | `string` | `_clicked_url` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `correlation_id` | 2 | optional | `string` | `_correlation_id` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `focused_pane_agent` | 3 | optional | `string` | `_focused_pane_agent` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `focused_pane_cwd` | 4 | optional | `string` | `_focused_pane_cwd` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `focused_pane_id` | 5 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `focused_pane_status` | 6 | optional | `.axis.link.v1.ApiResultAgentStatus` | `_focused_pane_status` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `invocation_source` | 7 | optional | `string` | `_invocation_source` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `link_handler_id` | 8 | optional | `string` | `_link_handler_id` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `selected_text` | 9 | optional | `string` | `_selected_text` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `tab_id` | 10 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `tab_label` | 11 | optional | `string` | `_tab_label` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `workspace_cwd` | 12 | optional | `string` | `_workspace_cwd` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `workspace_id` | 13 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `workspace_label` | 14 | optional | `string` | `_workspace_label` |
| `axis.link.v1.ApiResultPluginInvocationContext` | `worktree` | 15 | optional | `.axis.link.v1.ApiResultWorkspaceWorktreeInfo` | `_worktree` |
| `axis.link.v1.ApiResultPluginInvocationContext` | **reserved** | 16..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPluginManifestAction` | `command` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultPluginManifestAction` | `contexts` | 2 | repeated | `.axis.link.v1.ApiResultPluginActionContext` | `-` |
| `axis.link.v1.ApiResultPluginManifestAction` | `description` | 3 | optional | `string` | `_description` |
| `axis.link.v1.ApiResultPluginManifestAction` | `id` | 4 | optional | `string` | `_id` |
| `axis.link.v1.ApiResultPluginManifestAction` | `platforms` | 5 | repeated | `.axis.link.v1.ApiResultPluginPlatform` | `-` |
| `axis.link.v1.ApiResultPluginManifestAction` | `title` | 6 | optional | `string` | `_title` |
| `axis.link.v1.ApiResultPluginManifestAction` | **reserved** | 7..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPluginManifestBuild` | `command` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultPluginManifestBuild` | `platforms` | 2 | repeated | `.axis.link.v1.ApiResultPluginPlatform` | `-` |
| `axis.link.v1.ApiResultPluginManifestBuild` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPluginManifestEventHook` | `command` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultPluginManifestEventHook` | `on` | 2 | optional | `string` | `_on` |
| `axis.link.v1.ApiResultPluginManifestEventHook` | `platforms` | 3 | repeated | `.axis.link.v1.ApiResultPluginPlatform` | `-` |
| `axis.link.v1.ApiResultPluginManifestEventHook` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPluginManifestLinkHandler` | `action` | 1 | optional | `string` | `_action` |
| `axis.link.v1.ApiResultPluginManifestLinkHandler` | `id` | 2 | optional | `string` | `_id` |
| `axis.link.v1.ApiResultPluginManifestLinkHandler` | `pattern` | 3 | optional | `string` | `_pattern` |
| `axis.link.v1.ApiResultPluginManifestLinkHandler` | `platforms` | 4 | repeated | `.axis.link.v1.ApiResultPluginPlatform` | `-` |
| `axis.link.v1.ApiResultPluginManifestLinkHandler` | `title` | 5 | optional | `string` | `_title` |
| `axis.link.v1.ApiResultPluginManifestLinkHandler` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPluginManifestPane` | `command` | 1 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultPluginManifestPane` | `description` | 2 | optional | `string` | `_description` |
| `axis.link.v1.ApiResultPluginManifestPane` | `id` | 3 | optional | `string` | `_id` |
| `axis.link.v1.ApiResultPluginManifestPane` | `placement` | 4 | optional | `.axis.link.v1.ApiResultPluginPanePlacement` | `_placement` |
| `axis.link.v1.ApiResultPluginManifestPane` | `platforms` | 5 | repeated | `.axis.link.v1.ApiResultPluginPlatform` | `-` |
| `axis.link.v1.ApiResultPluginManifestPane` | `title` | 6 | optional | `string` | `_title` |
| `axis.link.v1.ApiResultPluginManifestPane` | **reserved** | 7..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPluginPaneInfo` | `entrypoint` | 1 | optional | `string` | `_entrypoint` |
| `axis.link.v1.ApiResultPluginPaneInfo` | `pane` | 2 | optional | `.axis.link.v1.ApiResultPaneInfo` | `_pane` |
| `axis.link.v1.ApiResultPluginPaneInfo` | `plugin_id` | 3 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ApiResultPluginPaneInfo` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultPluginSourceInfo` | `installed_unix_ms` | 1 | optional | `uint64` | `_installed_unix_ms` |
| `axis.link.v1.ApiResultPluginSourceInfo` | `kind` | 2 | optional | `.axis.link.v1.ApiResultPluginSourceKind` | `_kind` |
| `axis.link.v1.ApiResultPluginSourceInfo` | `managed_path` | 3 | optional | `string` | `_managed_path` |
| `axis.link.v1.ApiResultPluginSourceInfo` | `owner` | 4 | optional | `string` | `_owner` |
| `axis.link.v1.ApiResultPluginSourceInfo` | `repo` | 5 | optional | `string` | `_repo` |
| `axis.link.v1.ApiResultPluginSourceInfo` | `requested_ref` | 6 | optional | `string` | `_requested_ref` |
| `axis.link.v1.ApiResultPluginSourceInfo` | `resolved_commit` | 7 | optional | `string` | `_resolved_commit` |
| `axis.link.v1.ApiResultPluginSourceInfo` | `subdir` | 8 | optional | `string` | `_subdir` |
| `axis.link.v1.ApiResultPluginSourceInfo` | **reserved** | 9..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultServerCapabilities` | `detached_server_daemon` | 1 | optional | `bool` | `_detached_server_daemon` |
| `axis.link.v1.ApiResultServerCapabilities` | `live_handoff` | 2 | optional | `bool` | `_live_handoff` |
| `axis.link.v1.ApiResultServerCapabilities` | `methods` | 3 | repeated | `string` | `-` |
| `axis.link.v1.ApiResultServerCapabilities` | **reserved** | 4..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultSessionSnapshot` | `agents` | 1 | repeated | `.axis.link.v1.ApiResultAgentInfo` | `-` |
| `axis.link.v1.ApiResultSessionSnapshot` | `focused_pane_id` | 2 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.ApiResultSessionSnapshot` | `focused_tab_id` | 3 | optional | `string` | `_focused_tab_id` |
| `axis.link.v1.ApiResultSessionSnapshot` | `focused_workspace_id` | 4 | optional | `string` | `_focused_workspace_id` |
| `axis.link.v1.ApiResultSessionSnapshot` | `layouts` | 5 | repeated | `.axis.link.v1.ApiResultPaneLayoutSnapshot` | `-` |
| `axis.link.v1.ApiResultSessionSnapshot` | `panes` | 6 | repeated | `.axis.link.v1.ApiResultPaneInfo` | `-` |
| `axis.link.v1.ApiResultSessionSnapshot` | `protocol` | 7 | optional | `uint32` | `_protocol` |
| `axis.link.v1.ApiResultSessionSnapshot` | `tabs` | 8 | repeated | `.axis.link.v1.ApiResultTabInfo` | `-` |
| `axis.link.v1.ApiResultSessionSnapshot` | `version` | 9 | optional | `string` | `_version` |
| `axis.link.v1.ApiResultSessionSnapshot` | `workspaces` | 10 | repeated | `.axis.link.v1.ApiResultWorkspaceInfo` | `-` |
| `axis.link.v1.ApiResultSessionSnapshot` | **reserved** | 11..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultTabInfo` | `agent_status` | 1 | optional | `.axis.link.v1.ApiResultAgentStatus` | `_agent_status` |
| `axis.link.v1.ApiResultTabInfo` | `focused` | 2 | optional | `bool` | `_focused` |
| `axis.link.v1.ApiResultTabInfo` | `label` | 3 | optional | `string` | `_label` |
| `axis.link.v1.ApiResultTabInfo` | `number` | 4 | optional | `uint32` | `_number` |
| `axis.link.v1.ApiResultTabInfo` | `pane_count` | 5 | optional | `uint32` | `_pane_count` |
| `axis.link.v1.ApiResultTabInfo` | `tab_id` | 6 | optional | `string` | `_tab_id` |
| `axis.link.v1.ApiResultTabInfo` | `workspace_id` | 7 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultTabInfo` | **reserved** | 8..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultWorkspaceCandidate` | `path` | 1 | optional | `string` | `_path` |
| `axis.link.v1.ApiResultWorkspaceCandidate` | `suggested_name` | 2 | optional | `string` | `_suggested_name` |
| `axis.link.v1.ApiResultWorkspaceCandidate` | **reserved** | 3..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultWorkspaceInfo` | `active_tab_id` | 1 | optional | `string` | `_active_tab_id` |
| `axis.link.v1.ApiResultWorkspaceInfo` | `agent_status` | 2 | optional | `.axis.link.v1.ApiResultAgentStatus` | `_agent_status` |
| `axis.link.v1.ApiResultWorkspaceInfo` | `focused` | 3 | optional | `bool` | `_focused` |
| `axis.link.v1.ApiResultWorkspaceInfo` | `label` | 4 | optional | `string` | `_label` |
| `axis.link.v1.ApiResultWorkspaceInfo` | `number` | 5 | optional | `uint32` | `_number` |
| `axis.link.v1.ApiResultWorkspaceInfo` | `pane_count` | 6 | optional | `uint32` | `_pane_count` |
| `axis.link.v1.ApiResultWorkspaceInfo` | `tab_count` | 7 | optional | `uint32` | `_tab_count` |
| `axis.link.v1.ApiResultWorkspaceInfo` | `workspace_id` | 8 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultWorkspaceInfo` | `worktree` | 9 | optional | `.axis.link.v1.ApiResultWorkspaceWorktreeInfo` | `_worktree` |
| `axis.link.v1.ApiResultWorkspaceInfo` | **reserved** | 10..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultWorkspaceLifecycle` | `deadline_unix` | 1 | optional | `uint64` | `_deadline_unix` |
| `axis.link.v1.ApiResultWorkspaceLifecycle` | `explicit_pin` | 2 | optional | `bool` | `_explicit_pin` |
| `axis.link.v1.ApiResultWorkspaceLifecycle` | `last_activity_unix` | 3 | optional | `uint64` | `_last_activity_unix` |
| `axis.link.v1.ApiResultWorkspaceLifecycle` | `phase` | 4 | optional | `.axis.link.v1.ApiResultLifecyclePhase` | `_phase` |
| `axis.link.v1.ApiResultWorkspaceLifecycle` | `pinned` | 5 | optional | `bool` | `_pinned` |
| `axis.link.v1.ApiResultWorkspaceLifecycle` | `preservation_reason` | 6 | optional | `string` | `_preservation_reason` |
| `axis.link.v1.ApiResultWorkspaceLifecycle` | `retry_count` | 7 | optional | `uint32` | `_retry_count` |
| `axis.link.v1.ApiResultWorkspaceLifecycle` | **reserved** | 8..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultWorkspaceResources` | `cgroup` | 1 | optional | `string` | `_cgroup` |
| `axis.link.v1.ApiResultWorkspaceResources` | `cpu_usec` | 2 | optional | `uint64` | `_cpu_usec` |
| `axis.link.v1.ApiResultWorkspaceResources` | `enforcement` | 3 | optional | `bool` | `_enforcement` |
| `axis.link.v1.ApiResultWorkspaceResources` | `lifecycle` | 4 | optional | `.axis.link.v1.ApiResultWorkspaceLifecycle` | `_lifecycle` |
| `axis.link.v1.ApiResultWorkspaceResources` | `measurement` | 5 | optional | `bool` | `_measurement` |
| `axis.link.v1.ApiResultWorkspaceResources` | `memory_bytes` | 6 | optional | `uint64` | `_memory_bytes` |
| `axis.link.v1.ApiResultWorkspaceResources` | `pane_count` | 7 | optional | `uint32` | `_pane_count` |
| `axis.link.v1.ApiResultWorkspaceResources` | `pinned` | 8 | optional | `bool` | `_pinned` |
| `axis.link.v1.ApiResultWorkspaceResources` | `placement_error` | 9 | optional | `string` | `_placement_error` |
| `axis.link.v1.ApiResultWorkspaceResources` | `process_count` | 10 | optional | `uint64` | `_process_count` |
| `axis.link.v1.ApiResultWorkspaceResources` | `reason` | 11 | optional | `string` | `_reason` |
| `axis.link.v1.ApiResultWorkspaceResources` | `sample_truncated` | 12 | optional | `bool` | `_sample_truncated` |
| `axis.link.v1.ApiResultWorkspaceResources` | `stop` | 13 | optional | `bool` | `_stop` |
| `axis.link.v1.ApiResultWorkspaceResources` | `supported` | 14 | optional | `bool` | `_supported` |
| `axis.link.v1.ApiResultWorkspaceResources` | `workspace_id` | 15 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ApiResultWorkspaceResources` | **reserved** | 16..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultWorkspaceWorktreeInfo` | `checkout_path` | 1 | optional | `string` | `_checkout_path` |
| `axis.link.v1.ApiResultWorkspaceWorktreeInfo` | `is_linked_worktree` | 2 | optional | `bool` | `_is_linked_worktree` |
| `axis.link.v1.ApiResultWorkspaceWorktreeInfo` | `repo_key` | 3 | optional | `string` | `_repo_key` |
| `axis.link.v1.ApiResultWorkspaceWorktreeInfo` | `repo_name` | 4 | optional | `string` | `_repo_name` |
| `axis.link.v1.ApiResultWorkspaceWorktreeInfo` | `repo_root` | 5 | optional | `string` | `_repo_root` |
| `axis.link.v1.ApiResultWorkspaceWorktreeInfo` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultWorktreeInfo` | `branch` | 1 | optional | `string` | `_branch` |
| `axis.link.v1.ApiResultWorktreeInfo` | `is_bare` | 2 | optional | `bool` | `_is_bare` |
| `axis.link.v1.ApiResultWorktreeInfo` | `is_detached` | 3 | optional | `bool` | `_is_detached` |
| `axis.link.v1.ApiResultWorktreeInfo` | `is_linked_worktree` | 4 | optional | `bool` | `_is_linked_worktree` |
| `axis.link.v1.ApiResultWorktreeInfo` | `is_prunable` | 5 | optional | `bool` | `_is_prunable` |
| `axis.link.v1.ApiResultWorktreeInfo` | `label` | 6 | optional | `string` | `_label` |
| `axis.link.v1.ApiResultWorktreeInfo` | `open_workspace_id` | 7 | optional | `string` | `_open_workspace_id` |
| `axis.link.v1.ApiResultWorktreeInfo` | `path` | 8 | optional | `string` | `_path` |
| `axis.link.v1.ApiResultWorktreeInfo` | **reserved** | 9..256 (end exclusive) | - | - | - |
| `axis.link.v1.ApiResultWorktreeSourceInfo` | `repo_key` | 1 | optional | `string` | `_repo_key` |
| `axis.link.v1.ApiResultWorktreeSourceInfo` | `repo_name` | 2 | optional | `string` | `_repo_name` |
| `axis.link.v1.ApiResultWorktreeSourceInfo` | `repo_root` | 3 | optional | `string` | `_repo_root` |
| `axis.link.v1.ApiResultWorktreeSourceInfo` | `source_checkout_path` | 4 | optional | `string` | `_source_checkout_path` |
| `axis.link.v1.ApiResultWorktreeSourceInfo` | `source_workspace_id` | 5 | optional | `string` | `_source_workspace_id` |
| `axis.link.v1.ApiResultWorktreeSourceInfo` | **reserved** | 6..256 (end exclusive) | - | - | - |
| `axis.link.v1.Envelope` | `protocol_major` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.Envelope` | `protocol_minor` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.Envelope` | `server_instance_id` | 3 | singular | `bytes` | `-` |
| `axis.link.v1.Envelope` | `attachment_id` | 4 | singular | `bytes` | `-` |
| `axis.link.v1.Envelope` | `message_id` | 5 | singular | `uint64` | `-` |
| `axis.link.v1.Envelope` | `priority` | 6 | singular | `.axis.link.v1.Priority` | `-` |
| `axis.link.v1.Envelope` | `client_hello` | 20 | singular | `.axis.link.v1.ClientHello` | `body` |
| `axis.link.v1.Envelope` | `server_hello` | 21 | singular | `.axis.link.v1.ServerHello` | `body` |
| `axis.link.v1.Envelope` | `ping` | 22 | singular | `.axis.link.v1.Ping` | `body` |
| `axis.link.v1.Envelope` | `pong` | 23 | singular | `.axis.link.v1.Pong` | `body` |
| `axis.link.v1.Envelope` | `capability_grant` | 24 | singular | `.axis.link.v1.CapabilityGrant` | `body` |
| `axis.link.v1.Envelope` | `capability_revoke` | 25 | singular | `.axis.link.v1.CapabilityRevoke` | `body` |
| `axis.link.v1.Envelope` | `reconnect_nonce_issue` | 26 | singular | `.axis.link.v1.ReconnectNonceIssue` | `body` |
| `axis.link.v1.Envelope` | `reconnect_accept` | 27 | singular | `.axis.link.v1.ReconnectAccept` | `body` |
| `axis.link.v1.Envelope` | `reconnect_result` | 28 | singular | `.axis.link.v1.ReconnectResult` | `body` |
| `axis.link.v1.Envelope` | `drain` | 29 | singular | `.axis.link.v1.Drain` | `body` |
| `axis.link.v1.Envelope` | `drain_ready` | 30 | singular | `.axis.link.v1.DrainReady` | `body` |
| `axis.link.v1.Envelope` | `detach` | 31 | singular | `.axis.link.v1.Detach` | `body` |
| `axis.link.v1.Envelope` | `close` | 32 | singular | `.axis.link.v1.Close` | `body` |
| `axis.link.v1.Envelope` | `protocol_error` | 33 | singular | `.axis.link.v1.ProtocolError` | `body` |
| `axis.link.v1.Envelope` | `request` | 40 | singular | `.axis.link.v1.Request` | `body` |
| `axis.link.v1.Envelope` | `response` | 41 | singular | `.axis.link.v1.Response` | `body` |
| `axis.link.v1.Envelope` | `cancel` | 42 | singular | `.axis.link.v1.Cancel` | `body` |
| `axis.link.v1.Envelope` | `subscribe` | 45 | singular | `.axis.link.v1.Subscribe` | `body` |
| `axis.link.v1.Envelope` | `snapshot` | 46 | singular | `.axis.link.v1.Snapshot` | `body` |
| `axis.link.v1.Envelope` | `delta` | 47 | singular | `.axis.link.v1.Delta` | `body` |
| `axis.link.v1.Envelope` | `resync_required` | 48 | singular | `.axis.link.v1.ResyncRequired` | `body` |
| `axis.link.v1.Envelope` | `stream_open` | 50 | singular | `.axis.link.v1.StreamOpen` | `body` |
| `axis.link.v1.Envelope` | `stream_accept` | 51 | singular | `.axis.link.v1.StreamAccept` | `body` |
| `axis.link.v1.Envelope` | `stream_data` | 52 | singular | `.axis.link.v1.StreamData` | `body` |
| `axis.link.v1.Envelope` | `stream_credit` | 53 | singular | `.axis.link.v1.StreamCredit` | `body` |
| `axis.link.v1.Envelope` | `stream_half_close` | 54 | singular | `.axis.link.v1.StreamHalfClose` | `body` |
| `axis.link.v1.Envelope` | `stream_finish` | 55 | singular | `.axis.link.v1.StreamFinish` | `body` |
| `axis.link.v1.Envelope` | `stream_complete` | 56 | singular | `.axis.link.v1.StreamComplete` | `body` |
| `axis.link.v1.Envelope` | `stream_abort` | 57 | singular | `.axis.link.v1.StreamAbort` | `body` |
| `axis.link.v1.Envelope` | `presentation_baseline` | 60 | singular | `.axis.link.v1.PresentationBaseline` | `body` |
| `axis.link.v1.Envelope` | `presentation_frame` | 61 | singular | `.axis.link.v1.PresentationFrame` | `body` |
| `axis.link.v1.Envelope` | `input_batch` | 62 | singular | `.axis.link.v1.InputBatch` | `body` |
| `axis.link.v1.Envelope` | `presentation_control` | 63 | singular | `.axis.link.v1.PresentationControl` | `body` |
| `axis.link.v1.Envelope` | `client_effect` | 64 | singular | `.axis.link.v1.ClientEffect` | `body` |
| `axis.link.v1.Envelope` | `client_effect_result` | 65 | singular | `.axis.link.v1.ClientEffectResult` | `body` |
| `axis.link.v1.Envelope` | `handoff_prepare` | 70 | singular | `.axis.link.v1.HandoffPrepare` | `body` |
| `axis.link.v1.Envelope` | `handoff_restored` | 71 | singular | `.axis.link.v1.HandoffRestored` | `body` |
| `axis.link.v1.Envelope` | `handoff_ready` | 72 | singular | `.axis.link.v1.HandoffReady` | `body` |
| `axis.link.v1.Envelope` | `handoff_commit` | 73 | singular | `.axis.link.v1.HandoffCommit` | `body` |
| `axis.link.v1.Envelope` | `handoff_owned` | 74 | singular | `.axis.link.v1.HandoffOwned` | `body` |
| `axis.link.v1.Envelope` | `handoff_abort` | 75 | singular | `.axis.link.v1.HandoffAbort` | `body` |
| `axis.link.v1.Envelope` | `observability_event` | 80 | singular | `.axis.link.v1.ObservabilityEvent` | `body` |
| `axis.link.v1.Envelope` | `client_control_plane_request` | 202 | singular | `.axis.link.v1.ClientControlPlaneRequest` | `body` |
| `axis.link.v1.Envelope` | `client_control_plane_result` | 203 | singular | `.axis.link.v1.ClientControlPlaneResult` | `body` |
| `axis.link.v1.Envelope` | **reserved** | 7..20 (end exclusive) | - | - | - |
| `axis.link.v1.Envelope` | **reserved** | 81..200 (end exclusive) | - | - | - |
| `axis.link.v1.Envelope` | **reserved** | 1000..536870912 (end exclusive) | - | - | - |
| `axis.link.v1.ProductIdentity` | `version` | 1 | singular | `string` | `-` |
| `axis.link.v1.ProductIdentity` | `build_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.ProductIdentity` | `target_triple` | 3 | singular | `string` | `-` |
| `axis.link.v1.ProductIdentity` | `channel` | 4 | singular | `string` | `-` |
| `axis.link.v1.ProductIdentity` | `protocol_major_min` | 5 | singular | `uint32` | `-` |
| `axis.link.v1.ProductIdentity` | `protocol_major_max` | 6 | singular | `uint32` | `-` |
| `axis.link.v1.ProductIdentity` | `protocol_minor_max` | 7 | singular | `uint32` | `-` |
| `axis.link.v1.ProductIdentity` | **reserved** | 8..32 (end exclusive) | - | - | - |
| `axis.link.v1.TransportPrincipal` | `kind` | 1 | singular | `.axis.link.v1.PrincipalKind` | `-` |
| `axis.link.v1.TransportPrincipal` | `unix_uid` | 2 | singular | `uint64` | `server_evidence` |
| `axis.link.v1.TransportPrincipal` | `windows_sid` | 3 | singular | `string` | `server_evidence` |
| `axis.link.v1.TransportPrincipal` | **reserved** | 4..32 (end exclusive) | - | - | - |
| `axis.link.v1.LinkLimits` | `max_frame_bytes` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `max_stream_chunk_bytes` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `max_in_flight_requests` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `max_streams` | 4 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `max_mapped_ports` | 5 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `max_subscriptions` | 6 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `max_reliable_messages` | 7 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `max_reliable_bytes` | 8 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `max_inbound_bytes` | 9 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `default_receive_credit_bytes` | 10 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `state_delta_retention` | 11 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `idle_ping_ms` | 12 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `pong_timeout_ms` | 13 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `slow_consumer_ms` | 14 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `stream_idle_timeout_ms` | 15 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | `artifact_absolute_timeout_ms` | 16 | singular | `uint32` | `-` |
| `axis.link.v1.LinkLimits` | **reserved** | 17..32 (end exclusive) | - | - | - |
| `axis.link.v1.ClientHello` | `product` | 1 | singular | `.axis.link.v1.ProductIdentity` | `-` |
| `axis.link.v1.ClientHello` | `client_instance_id` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.ClientHello` | `requested_role` | 3 | singular | `.axis.link.v1.Role` | `-` |
| `axis.link.v1.ClientHello` | `supported_capabilities` | 4 | repeated | `.axis.link.v1.Capability` | `-` |
| `axis.link.v1.ClientHello` | `presentation_encodings` | 5 | repeated | `.axis.link.v1.PresentationEncoding` | `-` |
| `axis.link.v1.ClientHello` | `connection_name` | 6 | singular | `string` | `-` |
| `axis.link.v1.ClientHello` | `hostname` | 7 | singular | `string` | `-` |
| `axis.link.v1.ClientHello` | `reconnect` | 8 | optional | `.axis.link.v1.ReconnectProof` | `_reconnect` |
| `axis.link.v1.ClientHello` | **reserved** | 9..32 (end exclusive) | - | - | - |
| `axis.link.v1.ServerHello` | `product` | 1 | singular | `.axis.link.v1.ProductIdentity` | `-` |
| `axis.link.v1.ServerHello` | `process_epoch` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.ServerHello` | `session_id` | 3 | singular | `string` | `-` |
| `axis.link.v1.ServerHello` | `principal` | 4 | singular | `.axis.link.v1.TransportPrincipal` | `-` |
| `axis.link.v1.ServerHello` | `role` | 5 | singular | `.axis.link.v1.Role` | `-` |
| `axis.link.v1.ServerHello` | `granted_capabilities` | 6 | repeated | `.axis.link.v1.Capability` | `-` |
| `axis.link.v1.ServerHello` | `presentation_encoding` | 7 | singular | `.axis.link.v1.PresentationEncoding` | `-` |
| `axis.link.v1.ServerHello` | `limits` | 8 | singular | `.axis.link.v1.LinkLimits` | `-` |
| `axis.link.v1.ServerHello` | `state` | 9 | singular | `.axis.link.v1.AttachmentState` | `-` |
| `axis.link.v1.ServerHello` | **reserved** | 10..32 (end exclusive) | - | - | - |
| `axis.link.v1.ReconnectProof` | `nonce` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.ReconnectProof` | `session_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.ReconnectProof` | `destination_server_lineage` | 3 | singular | `bytes` | `-` |
| `axis.link.v1.ReconnectProof` | `target_context_id` | 4 | singular | `string` | `-` |
| `axis.link.v1.ReconnectProof` | **reserved** | 5..32 (end exclusive) | - | - | - |
| `axis.link.v1.ReconnectNonceIssue` | `nonce` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.ReconnectNonceIssue` | `ttl_ms` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.ReconnectNonceIssue` | `client_instance_id` | 3 | singular | `bytes` | `-` |
| `axis.link.v1.ReconnectNonceIssue` | `role` | 4 | singular | `.axis.link.v1.Role` | `-` |
| `axis.link.v1.ReconnectNonceIssue` | `session_id` | 5 | singular | `string` | `-` |
| `axis.link.v1.ReconnectNonceIssue` | `destination_server_lineage` | 6 | singular | `bytes` | `-` |
| `axis.link.v1.ReconnectNonceIssue` | `target_context_id` | 7 | singular | `string` | `-` |
| `axis.link.v1.ReconnectNonceIssue` | **reserved** | 8..32 (end exclusive) | - | - | - |
| `axis.link.v1.ReconnectAccept` | `proof` | 1 | singular | `.axis.link.v1.ReconnectProof` | `-` |
| `axis.link.v1.ReconnectAccept` | **reserved** | 2..32 (end exclusive) | - | - | - |
| `axis.link.v1.ReconnectResult` | `accepted` | 1 | singular | `bool` | `-` |
| `axis.link.v1.ReconnectResult` | `error` | 2 | singular | `.axis.link.v1.Error` | `-` |
| `axis.link.v1.ReconnectResult` | **reserved** | 3..32 (end exclusive) | - | - | - |
| `axis.link.v1.TransferableReconnectNonce` | `issue` | 1 | singular | `.axis.link.v1.ReconnectNonceIssue` | `-` |
| `axis.link.v1.TransferableReconnectNonce` | `issuer_attachment_id` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.TransferableReconnectNonce` | `principal` | 3 | singular | `.axis.link.v1.TransportPrincipal` | `-` |
| `axis.link.v1.TransferableReconnectNonce` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.Ping` | `token` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.Ping` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.Pong` | `token` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.Pong` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.CapabilityGrant` | `capabilities` | 1 | repeated | `.axis.link.v1.Capability` | `-` |
| `axis.link.v1.CapabilityGrant` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.CapabilityRevoke` | `capabilities` | 1 | repeated | `.axis.link.v1.Capability` | `-` |
| `axis.link.v1.CapabilityRevoke` | `reason` | 2 | singular | `string` | `-` |
| `axis.link.v1.CapabilityRevoke` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.Drain` | `reason` | 1 | singular | `string` | `-` |
| `axis.link.v1.Drain` | `deadline_ms` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.Drain` | `reconnect_required` | 3 | singular | `bool` | `-` |
| `axis.link.v1.Drain` | `destination_server_lineage` | 4 | singular | `bytes` | `-` |
| `axis.link.v1.Drain` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.DrainReady` | `ready` | 1 | singular | `bool` | `-` |
| `axis.link.v1.DrainReady` | `active_request_ids` | 2 | repeated | `uint64` | `-` |
| `axis.link.v1.DrainReady` | `active_stream_ids` | 3 | repeated | `uint64` | `-` |
| `axis.link.v1.DrainReady` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.Detach` | `reason` | 1 | singular | `string` | `-` |
| `axis.link.v1.Detach` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.Close` | `reason` | 1 | singular | `.axis.link.v1.CloseReason` | `-` |
| `axis.link.v1.Close` | `detail` | 2 | singular | `string` | `-` |
| `axis.link.v1.Close` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.ProtocolError` | `error` | 1 | singular | `.axis.link.v1.Error` | `-` |
| `axis.link.v1.ProtocolError` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.Error` | `code` | 1 | singular | `.axis.link.v1.ErrorCode` | `-` |
| `axis.link.v1.Error` | `detail` | 2 | singular | `string` | `-` |
| `axis.link.v1.Error` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.Request` | `request_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.Request` | `operation` | 2 | singular | `.axis.link.v1.OperationCode` | `-` |
| `axis.link.v1.Request` | `deadline_ms` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.Request` | `idempotency_key` | 4 | optional | `bytes` | `_idempotency_key` |
| `axis.link.v1.Request` | `arguments` | 5 | singular | `.axis.link.v1.OperationArguments` | `-` |
| `axis.link.v1.Request` | **reserved** | 6..32 (end exclusive) | - | - | - |
| `axis.link.v1.OperationArguments` | `empty` | 1 | singular | `.axis.link.v1.EmptyArguments` | `value` |
| `axis.link.v1.OperationArguments` | `selector` | 2 | singular | `.axis.link.v1.ResourceSelector` | `value` |
| `axis.link.v1.OperationArguments` | `mutation` | 3 | singular | `.axis.link.v1.ResourceMutation` | `value` |
| `axis.link.v1.OperationArguments` | `text` | 4 | singular | `.axis.link.v1.TextInput` | `value` |
| `axis.link.v1.OperationArguments` | `binary` | 5 | singular | `.axis.link.v1.BinaryInput` | `value` |
| `axis.link.v1.OperationArguments` | `pane_input` | 6 | singular | `.axis.link.v1.PaneInput` | `value` |
| `axis.link.v1.OperationArguments` | `pane_resize` | 7 | singular | `.axis.link.v1.PaneResize` | `value` |
| `axis.link.v1.OperationArguments` | `pane_move` | 8 | singular | `.axis.link.v1.PaneMove` | `value` |
| `axis.link.v1.OperationArguments` | `pane_split` | 9 | singular | `.axis.link.v1.PaneSplit` | `value` |
| `axis.link.v1.OperationArguments` | `wait` | 10 | singular | `.axis.link.v1.WaitPredicate` | `value` |
| `axis.link.v1.OperationArguments` | `layout` | 11 | singular | `.axis.link.v1.LayoutSpec` | `value` |
| `axis.link.v1.OperationArguments` | `ratio` | 12 | singular | `.axis.link.v1.RatioInput` | `value` |
| `axis.link.v1.OperationArguments` | `browser` | 13 | singular | `.axis.link.v1.BrowserTarget` | `value` |
| `axis.link.v1.OperationArguments` | `clipboard` | 14 | singular | `.axis.link.v1.ClipboardRequest` | `value` |
| `axis.link.v1.OperationArguments` | `port` | 15 | singular | `.axis.link.v1.PortOperation` | `value` |
| `axis.link.v1.OperationArguments` | `integration` | 16 | singular | `.axis.link.v1.IntegrationSpec` | `value` |
| `axis.link.v1.OperationArguments` | `plugin` | 17 | singular | `.axis.link.v1.PluginSpec` | `value` |
| `axis.link.v1.OperationArguments` | `agent` | 18 | singular | `.axis.link.v1.AgentSpec` | `value` |
| `axis.link.v1.OperationArguments` | `worktree` | 19 | singular | `.axis.link.v1.WorktreeSpec` | `value` |
| `axis.link.v1.OperationArguments` | `resource_policy` | 20 | singular | `.axis.link.v1.ResourcePolicy` | `value` |
| `axis.link.v1.OperationArguments` | `update` | 21 | singular | `.axis.link.v1.UpdateRequest` | `value` |
| `axis.link.v1.OperationArguments` | `event_subscription` | 22 | singular | `.axis.link.v1.EventSubscription` | `value` |
| `axis.link.v1.OperationArguments` | `connection` | 23 | singular | `.axis.link.v1.ConnectionSpec` | `value` |
| `axis.link.v1.OperationArguments` | `pane_neighbor` | 24 | singular | `.axis.link.v1.PaneNeighborArguments` | `value` |
| `axis.link.v1.OperationArguments` | `pane_focus_direction` | 25 | singular | `.axis.link.v1.PaneFocusDirectionArguments` | `value` |
| `axis.link.v1.OperationArguments` | `pane_directional_resize` | 26 | singular | `.axis.link.v1.PaneDirectionalResizeArguments` | `value` |
| `axis.link.v1.OperationArguments` | `workspace_candidates` | 27 | singular | `.axis.link.v1.WorkspaceCandidatesArguments` | `value` |
| `axis.link.v1.OperationArguments` | `worktree_list` | 28 | singular | `.axis.link.v1.WorktreeListArguments` | `value` |
| `axis.link.v1.OperationArguments` | `api` | 29 | singular | `.axis.link.v1.ApiOperationArguments` | `value` |
| `axis.link.v1.OperationArguments` | `agent_explain` | 64 | singular | `.axis.link.v1.AgentExplainArguments` | `value` |
| `axis.link.v1.OperationArguments` | **reserved** | 30..64 (end exclusive) | - | - | - |
| `axis.link.v1.ResourceSelector` | `session_id` | 1 | optional | `string` | `_session_id` |
| `axis.link.v1.ResourceSelector` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.ResourceSelector` | `tab_id` | 3 | optional | `string` | `_tab_id` |
| `axis.link.v1.ResourceSelector` | `pane_id` | 4 | optional | `string` | `_pane_id` |
| `axis.link.v1.ResourceSelector` | `agent_id` | 5 | optional | `string` | `_agent_id` |
| `axis.link.v1.ResourceSelector` | `plugin_id` | 6 | optional | `string` | `_plugin_id` |
| `axis.link.v1.ResourceSelector` | `integration_id` | 7 | optional | `string` | `_integration_id` |
| `axis.link.v1.ResourceSelector` | `worktree_id` | 8 | optional | `string` | `_worktree_id` |
| `axis.link.v1.ResourceSelector` | `limit` | 9 | optional | `uint32` | `_limit` |
| `axis.link.v1.ResourceSelector` | `cursor` | 10 | optional | `string` | `_cursor` |
| `axis.link.v1.ResourceSelector` | **reserved** | 11..32 (end exclusive) | - | - | - |
| `axis.link.v1.ResourceMutation` | `target` | 1 | singular | `.axis.link.v1.ResourceSelector` | `-` |
| `axis.link.v1.ResourceMutation` | `name` | 2 | optional | `string` | `_name` |
| `axis.link.v1.ResourceMutation` | `destination_id` | 3 | optional | `string` | `_destination_id` |
| `axis.link.v1.ResourceMutation` | `position` | 4 | optional | `int32` | `_position` |
| `axis.link.v1.ResourceMutation` | `enabled` | 5 | optional | `bool` | `_enabled` |
| `axis.link.v1.ResourceMutation` | `ownership_generation` | 6 | optional | `uint64` | `_ownership_generation` |
| `axis.link.v1.ResourceMutation` | `root` | 32 | optional | `string` | `_root` |
| `axis.link.v1.ResourceMutation` | **reserved** | 7..32 (end exclusive) | - | - | - |
| `axis.link.v1.TextInput` | `target` | 1 | singular | `.axis.link.v1.ResourceSelector` | `-` |
| `axis.link.v1.TextInput` | `text` | 2 | singular | `string` | `-` |
| `axis.link.v1.TextInput` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.BinaryInput` | `target` | 1 | singular | `.axis.link.v1.ResourceSelector` | `-` |
| `axis.link.v1.BinaryInput` | `data` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.BinaryInput` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneInput` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PaneInput` | `raw_bytes` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.PaneInput` | `events` | 3 | repeated | `.axis.link.v1.InputEvent` | `-` |
| `axis.link.v1.PaneInput` | `ownership_generation` | 4 | singular | `uint64` | `-` |
| `axis.link.v1.PaneInput` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.Dimensions` | `columns` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.Dimensions` | `rows` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.Dimensions` | `pixel_width` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.Dimensions` | `pixel_height` | 4 | singular | `uint32` | `-` |
| `axis.link.v1.Dimensions` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneResize` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PaneResize` | `dimensions` | 2 | singular | `.axis.link.v1.Dimensions` | `-` |
| `axis.link.v1.PaneResize` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.AgentExplainArguments` | `target` | 1 | singular | `string` | `-` |
| `axis.link.v1.AgentExplainArguments` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneNeighborArguments` | `target` | 1 | singular | `.axis.link.v1.ResourceSelector` | `-` |
| `axis.link.v1.PaneNeighborArguments` | `direction` | 2 | singular | `.axis.link.v1.Direction` | `-` |
| `axis.link.v1.PaneNeighborArguments` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneFocusDirectionArguments` | `target` | 1 | singular | `.axis.link.v1.ResourceSelector` | `-` |
| `axis.link.v1.PaneFocusDirectionArguments` | `direction` | 2 | singular | `.axis.link.v1.Direction` | `-` |
| `axis.link.v1.PaneFocusDirectionArguments` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneDirectionalResizeArguments` | `target` | 1 | singular | `.axis.link.v1.ResourceSelector` | `-` |
| `axis.link.v1.PaneDirectionalResizeArguments` | `direction` | 2 | singular | `.axis.link.v1.Direction` | `-` |
| `axis.link.v1.PaneDirectionalResizeArguments` | `amount` | 3 | optional | `float` | `_amount` |
| `axis.link.v1.PaneDirectionalResizeArguments` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorkspaceCandidatesArguments` | `roots` | 1 | repeated | `string` | `-` |
| `axis.link.v1.WorkspaceCandidatesArguments` | `max_depth` | 2 | optional | `uint32` | `_max_depth` |
| `axis.link.v1.WorkspaceCandidatesArguments` | `limit` | 3 | optional | `uint32` | `_limit` |
| `axis.link.v1.WorkspaceCandidatesArguments` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorktreeListArguments` | `workspace_id` | 1 | optional | `string` | `_workspace_id` |
| `axis.link.v1.WorktreeListArguments` | `cwd` | 2 | optional | `string` | `_cwd` |
| `axis.link.v1.WorktreeListArguments` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneMove` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PaneMove` | `destination_tab_id` | 2 | optional | `string` | `_destination_tab_id` |
| `axis.link.v1.PaneMove` | `position` | 3 | optional | `int32` | `_position` |
| `axis.link.v1.PaneMove` | `direction` | 4 | optional | `.axis.link.v1.Direction` | `_direction` |
| `axis.link.v1.PaneMove` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneSplit` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PaneSplit` | `direction` | 2 | singular | `.axis.link.v1.Direction` | `-` |
| `axis.link.v1.PaneSplit` | `working_directory_id` | 4 | optional | `string` | `_working_directory_id` |
| `axis.link.v1.PaneSplit` | **reserved** | 3..4 (end exclusive) | - | - | - |
| `axis.link.v1.PaneSplit` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.WaitPredicate` | `target` | 1 | singular | `.axis.link.v1.ResourceSelector` | `-` |
| `axis.link.v1.WaitPredicate` | `pattern` | 2 | singular | `string` | `-` |
| `axis.link.v1.WaitPredicate` | `timeout_ms` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.WaitPredicate` | `literal` | 4 | singular | `bool` | `-` |
| `axis.link.v1.WaitPredicate` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.LayoutSpec` | `workspace_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.LayoutSpec` | `nodes` | 2 | repeated | `.axis.link.v1.LayoutNode` | `-` |
| `axis.link.v1.LayoutSpec` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.LayoutNode` | `node_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.LayoutNode` | `parent_id` | 2 | optional | `string` | `_parent_id` |
| `axis.link.v1.LayoutNode` | `pane_id` | 3 | optional | `string` | `_pane_id` |
| `axis.link.v1.LayoutNode` | `split_direction` | 4 | singular | `.axis.link.v1.Direction` | `-` |
| `axis.link.v1.LayoutNode` | `ratio_basis_points` | 5 | singular | `uint32` | `-` |
| `axis.link.v1.LayoutNode` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.RatioInput` | `node_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.RatioInput` | `ratio_basis_points` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.RatioInput` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.BrowserTarget` | `url` | 1 | singular | `string` | `-` |
| `axis.link.v1.BrowserTarget` | `workspace_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.BrowserTarget` | `pane_id` | 3 | singular | `string` | `-` |
| `axis.link.v1.BrowserTarget` | `ownership_generation` | 4 | singular | `uint64` | `-` |
| `axis.link.v1.BrowserTarget` | `target_attachment_id` | 5 | singular | `bytes` | `-` |
| `axis.link.v1.BrowserTarget` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClipboardRequest` | `media_class` | 1 | singular | `.axis.link.v1.ClipboardMediaClass` | `-` |
| `axis.link.v1.ClipboardRequest` | `object_id` | 2 | optional | `string` | `_object_id` |
| `axis.link.v1.ClipboardRequest` | `offer` | 3 | optional | `.axis.link.v1.ClipboardOffer` | `_offer` |
| `axis.link.v1.ClipboardRequest` | `workspace_id` | 4 | singular | `string` | `-` |
| `axis.link.v1.ClipboardRequest` | `pane_id` | 5 | singular | `string` | `-` |
| `axis.link.v1.ClipboardRequest` | `ownership_generation` | 6 | singular | `uint64` | `-` |
| `axis.link.v1.ClipboardRequest` | `target_attachment_id` | 7 | singular | `bytes` | `-` |
| `axis.link.v1.ClipboardRequest` | **reserved** | 8..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClipboardOffer` | `object_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.ClipboardOffer` | `media_type` | 2 | singular | `string` | `-` |
| `axis.link.v1.ClipboardOffer` | `declared_size` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.ClipboardOffer` | `sha256` | 4 | singular | `bytes` | `-` |
| `axis.link.v1.ClipboardOffer` | `text` | 16 | optional | `string` | `_text` |
| `axis.link.v1.ClipboardOffer` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.PortOperation` | `publish` | 1 | singular | `.axis.link.v1.PortPublish` | `action` |
| `axis.link.v1.PortOperation` | `listener_id` | 2 | singular | `bytes` | `action` |
| `axis.link.v1.PortOperation` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PortPublish` | `port` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.PortPublish` | `family` | 2 | singular | `.axis.link.v1.IpFamily` | `-` |
| `axis.link.v1.PortPublish` | `bind_scope` | 3 | singular | `.axis.link.v1.BindScope` | `-` |
| `axis.link.v1.PortPublish` | `local_address` | 4 | singular | `string` | `-` |
| `axis.link.v1.PortPublish` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.IntegrationSpec` | `integration_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.IntegrationSpec` | `version` | 2 | optional | `string` | `_version` |
| `axis.link.v1.IntegrationSpec` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PluginSpec` | `plugin_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PluginSpec` | `action_id` | 2 | optional | `string` | `_action_id` |
| `axis.link.v1.PluginSpec` | `pane_id` | 3 | optional | `string` | `_pane_id` |
| `axis.link.v1.PluginSpec` | `enabled` | 4 | optional | `bool` | `_enabled` |
| `axis.link.v1.PluginSpec` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.AgentSpec` | `agent_id` | 1 | optional | `string` | `_agent_id` |
| `axis.link.v1.AgentSpec` | `pane_id` | 2 | optional | `string` | `_pane_id` |
| `axis.link.v1.AgentSpec` | `name` | 3 | optional | `string` | `_name` |
| `axis.link.v1.AgentSpec` | `text` | 4 | optional | `string` | `_text` |
| `axis.link.v1.AgentSpec` | `session_id` | 5 | optional | `string` | `_session_id` |
| `axis.link.v1.AgentSpec` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorktreeSpec` | `worktree_id` | 1 | optional | `string` | `_worktree_id` |
| `axis.link.v1.WorktreeSpec` | `workspace_id` | 2 | optional | `string` | `_workspace_id` |
| `axis.link.v1.WorktreeSpec` | `repository_id` | 3 | optional | `string` | `_repository_id` |
| `axis.link.v1.WorktreeSpec` | `name` | 4 | optional | `string` | `_name` |
| `axis.link.v1.WorktreeSpec` | `branch` | 5 | optional | `string` | `_branch` |
| `axis.link.v1.WorktreeSpec` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.ResourcePolicy` | `workspace_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.ResourcePolicy` | `memory_high_bytes` | 2 | optional | `uint64` | `_memory_high_bytes` |
| `axis.link.v1.ResourcePolicy` | `memory_max_bytes` | 3 | optional | `uint64` | `_memory_max_bytes` |
| `axis.link.v1.ResourcePolicy` | `process_max` | 4 | optional | `uint32` | `_process_max` |
| `axis.link.v1.ResourcePolicy` | `cpu_weight` | 5 | optional | `uint32` | `_cpu_weight` |
| `axis.link.v1.ResourcePolicy` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.UpdateRequest` | `staged_object_id` | 1 | optional | `string` | `_staged_object_id` |
| `axis.link.v1.UpdateRequest` | `anti_rollback_sequence` | 2 | optional | `uint64` | `_anti_rollback_sequence` |
| `axis.link.v1.UpdateRequest` | `channel` | 3 | optional | `.axis.link.v1.UpdateChannel` | `_channel` |
| `axis.link.v1.UpdateRequest` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.EventSubscription` | `domains` | 1 | repeated | `.axis.link.v1.Domain` | `-` |
| `axis.link.v1.EventSubscription` | `after_revision` | 2 | optional | `uint64` | `_after_revision` |
| `axis.link.v1.EventSubscription` | `wait` | 3 | optional | `.axis.link.v1.WaitPredicate` | `_wait` |
| `axis.link.v1.EventSubscription` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.ConnectionSpec` | `name` | 1 | singular | `string` | `-` |
| `axis.link.v1.ConnectionSpec` | `target` | 2 | singular | `string` | `-` |
| `axis.link.v1.ConnectionSpec` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.Cancel` | `request_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.Cancel` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.Response` | `request_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.Response` | `committed` | 2 | singular | `bool` | `-` |
| `axis.link.v1.Response` | `result` | 3 | singular | `.axis.link.v1.OperationResult` | `outcome` |
| `axis.link.v1.Response` | `error` | 4 | singular | `.axis.link.v1.Error` | `outcome` |
| `axis.link.v1.Response` | **reserved** | 5..32 (end exclusive) | - | - | - |
| `axis.link.v1.OperationResult` | `code` | 1 | singular | `.axis.link.v1.ResultCode` | `-` |
| `axis.link.v1.OperationResult` | `empty` | 2 | singular | `.axis.link.v1.EmptyResult` | `value` |
| `axis.link.v1.OperationResult` | `resource` | 3 | singular | `.axis.link.v1.ResourceRecord` | `value` |
| `axis.link.v1.OperationResult` | `resources` | 4 | singular | `.axis.link.v1.ResourceList` | `value` |
| `axis.link.v1.OperationResult` | `text` | 5 | singular | `.axis.link.v1.TextResult` | `value` |
| `axis.link.v1.OperationResult` | `binary` | 6 | singular | `.axis.link.v1.BinaryResult` | `value` |
| `axis.link.v1.OperationResult` | `session` | 7 | singular | `.axis.link.v1.SessionState` | `value` |
| `axis.link.v1.OperationResult` | `workspace` | 8 | singular | `.axis.link.v1.WorkspaceState` | `value` |
| `axis.link.v1.OperationResult` | `tab` | 9 | singular | `.axis.link.v1.TabState` | `value` |
| `axis.link.v1.OperationResult` | `pane` | 10 | singular | `.axis.link.v1.PaneState` | `value` |
| `axis.link.v1.OperationResult` | `agent` | 11 | singular | `.axis.link.v1.AgentState` | `value` |
| `axis.link.v1.OperationResult` | `plugin` | 12 | singular | `.axis.link.v1.PluginState` | `value` |
| `axis.link.v1.OperationResult` | `worktree` | 13 | singular | `.axis.link.v1.WorktreeState` | `value` |
| `axis.link.v1.OperationResult` | `port_catalog` | 14 | singular | `.axis.link.v1.PortCatalogState` | `value` |
| `axis.link.v1.OperationResult` | `port_mappings` | 15 | singular | `.axis.link.v1.PortMappingState` | `value` |
| `axis.link.v1.OperationResult` | `clipboard_offer` | 16 | singular | `.axis.link.v1.ClipboardOffer` | `value` |
| `axis.link.v1.OperationResult` | `staged_object` | 17 | singular | `.axis.link.v1.StagedObject` | `value` |
| `axis.link.v1.OperationResult` | `update_transaction` | 18 | singular | `.axis.link.v1.UpdateTransaction` | `value` |
| `axis.link.v1.OperationResult` | `link_peers` | 20 | singular | `.axis.link.v1.PeerCatalogState` | `value` |
| `axis.link.v1.OperationResult` | `link_inspection` | 21 | singular | `.axis.link.v1.LinkInspection` | `value` |
| `axis.link.v1.OperationResult` | `link_capabilities` | 22 | singular | `.axis.link.v1.CapabilityCatalog` | `value` |
| `axis.link.v1.OperationResult` | `link_domains` | 23 | singular | `.axis.link.v1.LinkDomainCatalog` | `value` |
| `axis.link.v1.OperationResult` | `link_streams` | 24 | singular | `.axis.link.v1.LinkStreamCatalog` | `value` |
| `axis.link.v1.OperationResult` | `link_events` | 25 | singular | `.axis.link.v1.ObservabilityCatalog` | `value` |
| `axis.link.v1.OperationResult` | `link_doctor` | 26 | singular | `.axis.link.v1.LinkDoctorReport` | `value` |
| `axis.link.v1.OperationResult` | `agent_manifest_reload` | 27 | singular | `.axis.link.v1.AgentManifestReloadResult` | `value` |
| `axis.link.v1.OperationResult` | `agent_manifest_status` | 28 | singular | `.axis.link.v1.AgentManifestStatusResult` | `value` |
| `axis.link.v1.OperationResult` | `config_reload` | 29 | singular | `.axis.link.v1.ConfigReloadResult` | `value` |
| `axis.link.v1.OperationResult` | `agent_explain` | 30 | singular | `.axis.link.v1.AgentExplainResult` | `value` |
| `axis.link.v1.OperationResult` | `pane_layout` | 31 | singular | `.axis.link.v1.PaneLayoutResult` | `value` |
| `axis.link.v1.OperationResult` | `pane_neighbor` | 32 | singular | `.axis.link.v1.PaneNeighborResult` | `value` |
| `axis.link.v1.OperationResult` | `pane_edges` | 33 | singular | `.axis.link.v1.PaneEdgesResult` | `value` |
| `axis.link.v1.OperationResult` | `pane_focus_direction` | 34 | singular | `.axis.link.v1.PaneFocusDirectionResult` | `value` |
| `axis.link.v1.OperationResult` | `pane_resize` | 35 | singular | `.axis.link.v1.PaneResizeResult` | `value` |
| `axis.link.v1.OperationResult` | `workspace_candidates` | 36 | singular | `.axis.link.v1.WorkspaceCandidatesResult` | `value` |
| `axis.link.v1.OperationResult` | `workspace_resources` | 37 | singular | `.axis.link.v1.WorkspaceResourcesResult` | `value` |
| `axis.link.v1.OperationResult` | `worktree_list` | 38 | singular | `.axis.link.v1.WorktreeListResult` | `value` |
| `axis.link.v1.OperationResult` | `api` | 39 | singular | `.axis.link.v1.ApiOperationResult` | `value` |
| `axis.link.v1.OperationResult` | `session_list` | 64 | singular | `.axis.link.v1.HostSessionListResult` | `value` |
| `axis.link.v1.OperationResult` | `session_catalog` | 65 | singular | `.axis.link.v1.HostSessionCatalogResult` | `value` |
| `axis.link.v1.OperationResult` | `session_inspect` | 66 | singular | `.axis.link.v1.HostSessionInspectResult` | `value` |
| `axis.link.v1.OperationResult` | **reserved** | 19..20 (end exclusive) | - | - | - |
| `axis.link.v1.OperationResult` | **reserved** | 40..64 (end exclusive) | - | - | - |
| `axis.link.v1.AgentRuleEvidence` | `contains` | 1 | repeated | `string` | `-` |
| `axis.link.v1.AgentRuleEvidence` | `regex` | 2 | repeated | `string` | `-` |
| `axis.link.v1.AgentRuleEvidence` | `line_regex` | 3 | repeated | `string` | `-` |
| `axis.link.v1.AgentRuleEvidence` | `all_count` | 4 | singular | `uint32` | `-` |
| `axis.link.v1.AgentRuleEvidence` | `any_count` | 5 | singular | `uint32` | `-` |
| `axis.link.v1.AgentRuleEvidence` | `not_count` | 6 | singular | `uint32` | `-` |
| `axis.link.v1.AgentRuleEvidence` | `region_bytes` | 7 | singular | `uint32` | `-` |
| `axis.link.v1.AgentRuleEvidence` | `region_preview` | 8 | singular | `string` | `-` |
| `axis.link.v1.AgentRuleEvidence` | **reserved** | 9..16 (end exclusive) | - | - | - |
| `axis.link.v1.AgentMatchedRule` | `id` | 1 | singular | `string` | `-` |
| `axis.link.v1.AgentMatchedRule` | `priority` | 2 | singular | `int32` | `-` |
| `axis.link.v1.AgentMatchedRule` | `region` | 3 | singular | `string` | `-` |
| `axis.link.v1.AgentMatchedRule` | `state` | 4 | singular | `.axis.link.v1.AgentDetectionState` | `-` |
| `axis.link.v1.AgentMatchedRule` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.AgentEvaluatedRule` | `id` | 1 | singular | `string` | `-` |
| `axis.link.v1.AgentEvaluatedRule` | `priority` | 2 | singular | `int32` | `-` |
| `axis.link.v1.AgentEvaluatedRule` | `region` | 3 | singular | `string` | `-` |
| `axis.link.v1.AgentEvaluatedRule` | `state` | 4 | singular | `.axis.link.v1.AgentDetectionState` | `-` |
| `axis.link.v1.AgentEvaluatedRule` | `matched` | 5 | singular | `bool` | `-` |
| `axis.link.v1.AgentEvaluatedRule` | `evidence` | 6 | singular | `.axis.link.v1.AgentRuleEvidence` | `-` |
| `axis.link.v1.AgentEvaluatedRule` | **reserved** | 7..16 (end exclusive) | - | - | - |
| `axis.link.v1.AgentExplainResult` | `agent` | 1 | optional | `string` | `_agent` |
| `axis.link.v1.AgentExplainResult` | `state` | 2 | singular | `.axis.link.v1.AgentDetectionState` | `-` |
| `axis.link.v1.AgentExplainResult` | `manifest_source` | 3 | optional | `string` | `_manifest_source` |
| `axis.link.v1.AgentExplainResult` | `manifest_version` | 4 | optional | `string` | `_manifest_version` |
| `axis.link.v1.AgentExplainResult` | `cached_remote_version` | 5 | optional | `string` | `_cached_remote_version` |
| `axis.link.v1.AgentExplainResult` | `local_override_shadowing_remote` | 6 | singular | `bool` | `-` |
| `axis.link.v1.AgentExplainResult` | `remote_update_status` | 7 | optional | `string` | `_remote_update_status` |
| `axis.link.v1.AgentExplainResult` | `remote_update_error` | 8 | optional | `string` | `_remote_update_error` |
| `axis.link.v1.AgentExplainResult` | `matched_rule` | 9 | optional | `.axis.link.v1.AgentMatchedRule` | `_matched_rule` |
| `axis.link.v1.AgentExplainResult` | `visible_idle` | 10 | singular | `bool` | `-` |
| `axis.link.v1.AgentExplainResult` | `visible_blocker` | 11 | singular | `bool` | `-` |
| `axis.link.v1.AgentExplainResult` | `visible_working` | 12 | singular | `bool` | `-` |
| `axis.link.v1.AgentExplainResult` | `screen_detection_skipped` | 13 | singular | `bool` | `-` |
| `axis.link.v1.AgentExplainResult` | `skip_state_update` | 14 | singular | `bool` | `-` |
| `axis.link.v1.AgentExplainResult` | `skipped_update_reason` | 15 | optional | `string` | `_skipped_update_reason` |
| `axis.link.v1.AgentExplainResult` | `fallback_reason` | 16 | optional | `string` | `_fallback_reason` |
| `axis.link.v1.AgentExplainResult` | `warning` | 17 | optional | `string` | `_warning` |
| `axis.link.v1.AgentExplainResult` | `evaluated_rules` | 18 | repeated | `.axis.link.v1.AgentEvaluatedRule` | `-` |
| `axis.link.v1.AgentExplainResult` | `screen_detection_skip_reason` | 32 | optional | `string` | `_screen_detection_skip_reason` |
| `axis.link.v1.AgentExplainResult` | **reserved** | 19..32 (end exclusive) | - | - | - |
| `axis.link.v1.AgentManifestInfo` | `agent` | 1 | singular | `string` | `-` |
| `axis.link.v1.AgentManifestInfo` | `source` | 2 | singular | `string` | `-` |
| `axis.link.v1.AgentManifestInfo` | `source_kind` | 3 | singular | `string` | `-` |
| `axis.link.v1.AgentManifestInfo` | `active_version` | 4 | optional | `string` | `_active_version` |
| `axis.link.v1.AgentManifestInfo` | `cached_remote_version` | 5 | optional | `string` | `_cached_remote_version` |
| `axis.link.v1.AgentManifestInfo` | `local_override_shadowing_remote` | 6 | singular | `bool` | `-` |
| `axis.link.v1.AgentManifestInfo` | `remote_update_result` | 7 | optional | `string` | `_remote_update_result` |
| `axis.link.v1.AgentManifestInfo` | `remote_update_error` | 8 | optional | `string` | `_remote_update_error` |
| `axis.link.v1.AgentManifestInfo` | `remote_last_checked_unix` | 9 | optional | `uint64` | `_remote_last_checked_unix` |
| `axis.link.v1.AgentManifestInfo` | `warning` | 10 | optional | `string` | `_warning` |
| `axis.link.v1.AgentManifestInfo` | **reserved** | 11..32 (end exclusive) | - | - | - |
| `axis.link.v1.AgentManifestReloadResult` | `manifests` | 1 | repeated | `.axis.link.v1.AgentManifestInfo` | `-` |
| `axis.link.v1.AgentManifestReloadResult` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.AgentManifestStatusResult` | `last_check_unix` | 1 | optional | `uint64` | `_last_check_unix` |
| `axis.link.v1.AgentManifestStatusResult` | `last_result` | 2 | optional | `string` | `_last_result` |
| `axis.link.v1.AgentManifestStatusResult` | `manifests` | 3 | repeated | `.axis.link.v1.AgentManifestInfo` | `-` |
| `axis.link.v1.AgentManifestStatusResult` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.ConfigReloadResult` | `status` | 1 | singular | `.axis.link.v1.ConfigReloadStatus` | `-` |
| `axis.link.v1.ConfigReloadResult` | `diagnostics` | 2 | repeated | `string` | `-` |
| `axis.link.v1.ConfigReloadResult` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.LinkInspection` | `server_instance_id` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.LinkInspection` | `process_epoch` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.LinkInspection` | `session_id` | 3 | singular | `string` | `-` |
| `axis.link.v1.LinkInspection` | `limits` | 4 | singular | `.axis.link.v1.LinkLimits` | `-` |
| `axis.link.v1.LinkInspection` | `attachment_count` | 5 | singular | `uint32` | `-` |
| `axis.link.v1.LinkInspection` | `aggregate_inbound_bytes` | 6 | singular | `uint64` | `-` |
| `axis.link.v1.LinkInspection` | `aggregate_staged_bytes` | 7 | singular | `uint64` | `-` |
| `axis.link.v1.LinkInspection` | **reserved** | 8..16 (end exclusive) | - | - | - |
| `axis.link.v1.CapabilityCatalog` | `supported` | 1 | repeated | `.axis.link.v1.Capability` | `-` |
| `axis.link.v1.CapabilityCatalog` | `granted` | 2 | repeated | `.axis.link.v1.Capability` | `-` |
| `axis.link.v1.CapabilityCatalog` | `role` | 3 | singular | `.axis.link.v1.Role` | `-` |
| `axis.link.v1.CapabilityCatalog` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.LinkDomainStatus` | `domain` | 1 | singular | `.axis.link.v1.Domain` | `-` |
| `axis.link.v1.LinkDomainStatus` | `revision` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.LinkDomainStatus` | `subscriber_count` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.LinkDomainStatus` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.LinkDomainCatalog` | `domains` | 1 | repeated | `.axis.link.v1.LinkDomainStatus` | `-` |
| `axis.link.v1.LinkDomainCatalog` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.LinkStreamStatus` | `stream_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.LinkStreamStatus` | `state` | 2 | singular | `.axis.link.v1.StreamState` | `-` |
| `axis.link.v1.LinkStreamStatus` | `bytes_sent` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.LinkStreamStatus` | `bytes_received` | 4 | singular | `uint64` | `-` |
| `axis.link.v1.LinkStreamStatus` | `credit_available` | 5 | singular | `uint64` | `-` |
| `axis.link.v1.LinkStreamStatus` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.LinkStreamCatalog` | `streams` | 1 | repeated | `.axis.link.v1.LinkStreamStatus` | `-` |
| `axis.link.v1.LinkStreamCatalog` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.ObservabilityCatalog` | `events` | 1 | repeated | `.axis.link.v1.ObservabilityEvent` | `-` |
| `axis.link.v1.ObservabilityCatalog` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.LinkDoctorReport` | `healthy` | 1 | singular | `bool` | `-` |
| `axis.link.v1.LinkDoctorReport` | `checks` | 2 | repeated | `string` | `-` |
| `axis.link.v1.LinkDoctorReport` | `failures` | 3 | repeated | `.axis.link.v1.Error` | `-` |
| `axis.link.v1.LinkDoctorReport` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.HostSessionRecord` | `session_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.HostSessionRecord` | `running` | 2 | singular | `bool` | `-` |
| `axis.link.v1.HostSessionRecord` | `root` | 3 | optional | `string` | `_root` |
| `axis.link.v1.HostSessionRecord` | `configured` | 4 | singular | `bool` | `-` |
| `axis.link.v1.HostSessionRecord` | `root_conflict` | 5 | singular | `bool` | `-` |
| `axis.link.v1.HostSessionRecord` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.HostSessionCandidate` | `suggested_name` | 1 | singular | `string` | `-` |
| `axis.link.v1.HostSessionCandidate` | `root` | 2 | singular | `string` | `-` |
| `axis.link.v1.HostSessionCandidate` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.HostSessionCapabilities` | `host` | 1 | repeated | `string` | `-` |
| `axis.link.v1.HostSessionCapabilities` | `session` | 2 | repeated | `string` | `-` |
| `axis.link.v1.HostSessionCapabilities` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.HostSessionListResult` | `sessions` | 1 | repeated | `.axis.link.v1.HostSessionRecord` | `-` |
| `axis.link.v1.HostSessionListResult` | `candidates` | 2 | repeated | `.axis.link.v1.HostSessionCandidate` | `-` |
| `axis.link.v1.HostSessionListResult` | `capabilities` | 3 | singular | `.axis.link.v1.HostSessionCapabilities` | `-` |
| `axis.link.v1.HostSessionListResult` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.HostWorkspaceProjection` | `workspace_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.HostWorkspaceProjection` | `label` | 2 | singular | `string` | `-` |
| `axis.link.v1.HostWorkspaceProjection` | `focused` | 3 | singular | `bool` | `-` |
| `axis.link.v1.HostWorkspaceProjection` | `agent_status` | 4 | singular | `.axis.link.v1.ApiResultAgentStatus` | `-` |
| `axis.link.v1.HostWorkspaceProjection` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.HostAgentProjection` | `agent_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.HostAgentProjection` | `workspace_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.HostAgentProjection` | `tab_id` | 3 | singular | `string` | `-` |
| `axis.link.v1.HostAgentProjection` | `pane_id` | 4 | singular | `string` | `-` |
| `axis.link.v1.HostAgentProjection` | `label` | 5 | singular | `string` | `-` |
| `axis.link.v1.HostAgentProjection` | `agent_status` | 6 | singular | `.axis.link.v1.ApiResultAgentStatus` | `-` |
| `axis.link.v1.HostAgentProjection` | **reserved** | 7..16 (end exclusive) | - | - | - |
| `axis.link.v1.HostSessionProjection` | `session_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.HostSessionProjection` | `workspaces` | 2 | repeated | `.axis.link.v1.HostWorkspaceProjection` | `-` |
| `axis.link.v1.HostSessionProjection` | `activities` | 3 | repeated | `.axis.link.v1.HostAgentProjection` | `-` |
| `axis.link.v1.HostSessionProjection` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.HostSessionDiagnostic` | `session_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.HostSessionDiagnostic` | `detail` | 2 | singular | `string` | `-` |
| `axis.link.v1.HostSessionDiagnostic` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.HostSessionCatalogResult` | `sessions` | 1 | repeated | `.axis.link.v1.HostSessionProjection` | `-` |
| `axis.link.v1.HostSessionCatalogResult` | `diagnostics` | 2 | repeated | `.axis.link.v1.HostSessionDiagnostic` | `-` |
| `axis.link.v1.HostSessionCatalogResult` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.HostSessionInspectResult` | `session` | 1 | singular | `.axis.link.v1.HostSessionRecord` | `-` |
| `axis.link.v1.HostSessionInspectResult` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.TextResult` | `text` | 1 | singular | `string` | `-` |
| `axis.link.v1.TextResult` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.BinaryResult` | `data` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.BinaryResult` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.ResourceRecord` | `id` | 1 | singular | `string` | `-` |
| `axis.link.v1.ResourceRecord` | `name` | 2 | singular | `string` | `-` |
| `axis.link.v1.ResourceRecord` | `parent_id` | 3 | optional | `string` | `_parent_id` |
| `axis.link.v1.ResourceRecord` | `revision` | 4 | optional | `uint64` | `_revision` |
| `axis.link.v1.ResourceRecord` | `active` | 5 | optional | `bool` | `_active` |
| `axis.link.v1.ResourceRecord` | `status` | 6 | optional | `string` | `_status` |
| `axis.link.v1.ResourceRecord` | **reserved** | 7..32 (end exclusive) | - | - | - |
| `axis.link.v1.ResourceList` | `items` | 1 | repeated | `.axis.link.v1.ResourceRecord` | `-` |
| `axis.link.v1.ResourceList` | `next_cursor` | 2 | optional | `string` | `_next_cursor` |
| `axis.link.v1.ResourceList` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.Subscribe` | `domain` | 1 | singular | `.axis.link.v1.Domain` | `-` |
| `axis.link.v1.Subscribe` | `after_revision` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.Subscribe` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.Snapshot` | `domain` | 1 | singular | `.axis.link.v1.Domain` | `-` |
| `axis.link.v1.Snapshot` | `revision` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.Snapshot` | `complete` | 3 | singular | `bool` | `-` |
| `axis.link.v1.Snapshot` | `session` | 10 | singular | `.axis.link.v1.SessionState` | `value` |
| `axis.link.v1.Snapshot` | `workspaces` | 11 | singular | `.axis.link.v1.WorkspaceCatalogState` | `value` |
| `axis.link.v1.Snapshot` | `tabs` | 12 | singular | `.axis.link.v1.TabCatalogState` | `value` |
| `axis.link.v1.Snapshot` | `panes` | 13 | singular | `.axis.link.v1.PaneCatalogState` | `value` |
| `axis.link.v1.Snapshot` | `terminals` | 14 | singular | `.axis.link.v1.TerminalCatalogState` | `value` |
| `axis.link.v1.Snapshot` | `processes` | 15 | singular | `.axis.link.v1.ProcessCatalogState` | `value` |
| `axis.link.v1.Snapshot` | `resources` | 16 | singular | `.axis.link.v1.ResourceCatalogState` | `value` |
| `axis.link.v1.Snapshot` | `lifecycle` | 17 | singular | `.axis.link.v1.LifecycleState` | `value` |
| `axis.link.v1.Snapshot` | `attention` | 18 | singular | `.axis.link.v1.AttentionState` | `value` |
| `axis.link.v1.Snapshot` | `peer_catalog` | 19 | singular | `.axis.link.v1.PeerCatalogState` | `value` |
| `axis.link.v1.Snapshot` | `update_status` | 20 | singular | `.axis.link.v1.UpdateStatusState` | `value` |
| `axis.link.v1.Snapshot` | `port_catalog` | 21 | singular | `.axis.link.v1.PortCatalogState` | `value` |
| `axis.link.v1.Snapshot` | `integrations` | 22 | singular | `.axis.link.v1.IntegrationCatalogState` | `value` |
| `axis.link.v1.Snapshot` | `plugins` | 23 | singular | `.axis.link.v1.PluginCatalogState` | `value` |
| `axis.link.v1.Snapshot` | `agents` | 24 | singular | `.axis.link.v1.AgentCatalogState` | `value` |
| `axis.link.v1.Snapshot` | `presentation_effects` | 25 | singular | `.axis.link.v1.PresentationEffectsState` | `value` |
| `axis.link.v1.Snapshot` | **reserved** | 4..10 (end exclusive) | - | - | - |
| `axis.link.v1.Snapshot` | **reserved** | 26..64 (end exclusive) | - | - | - |
| `axis.link.v1.Delta` | `domain` | 1 | singular | `.axis.link.v1.Domain` | `-` |
| `axis.link.v1.Delta` | `revision` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.Delta` | `session` | 10 | singular | `.axis.link.v1.SessionDelta` | `change` |
| `axis.link.v1.Delta` | `workspaces` | 11 | singular | `.axis.link.v1.WorkspaceDelta` | `change` |
| `axis.link.v1.Delta` | `tabs` | 12 | singular | `.axis.link.v1.TabDelta` | `change` |
| `axis.link.v1.Delta` | `panes` | 13 | singular | `.axis.link.v1.PaneDelta` | `change` |
| `axis.link.v1.Delta` | `terminals` | 14 | singular | `.axis.link.v1.TerminalDelta` | `change` |
| `axis.link.v1.Delta` | `processes` | 15 | singular | `.axis.link.v1.ProcessDelta` | `change` |
| `axis.link.v1.Delta` | `resources` | 16 | singular | `.axis.link.v1.ResourceDelta` | `change` |
| `axis.link.v1.Delta` | `lifecycle` | 17 | singular | `.axis.link.v1.LifecycleDelta` | `change` |
| `axis.link.v1.Delta` | `attention` | 18 | singular | `.axis.link.v1.AttentionDelta` | `change` |
| `axis.link.v1.Delta` | `peer_catalog` | 19 | singular | `.axis.link.v1.PeerDelta` | `change` |
| `axis.link.v1.Delta` | `update_status` | 20 | singular | `.axis.link.v1.UpdateStatusDelta` | `change` |
| `axis.link.v1.Delta` | `port_catalog` | 21 | singular | `.axis.link.v1.PortCatalogDelta` | `change` |
| `axis.link.v1.Delta` | `integrations` | 22 | singular | `.axis.link.v1.IntegrationDelta` | `change` |
| `axis.link.v1.Delta` | `plugins` | 23 | singular | `.axis.link.v1.PluginDelta` | `change` |
| `axis.link.v1.Delta` | `agents` | 24 | singular | `.axis.link.v1.AgentDelta` | `change` |
| `axis.link.v1.Delta` | `presentation_effects` | 25 | singular | `.axis.link.v1.PresentationEffectDelta` | `change` |
| `axis.link.v1.Delta` | **reserved** | 3..10 (end exclusive) | - | - | - |
| `axis.link.v1.Delta` | **reserved** | 26..64 (end exclusive) | - | - | - |
| `axis.link.v1.ResyncRequired` | `domain` | 1 | singular | `.axis.link.v1.Domain` | `-` |
| `axis.link.v1.ResyncRequired` | `oldest_available_revision` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.ResyncRequired` | `current_revision` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.ResyncRequired` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.SessionState` | `session_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.SessionState` | `name` | 2 | singular | `string` | `-` |
| `axis.link.v1.SessionState` | `focused_workspace_id` | 3 | optional | `string` | `_focused_workspace_id` |
| `axis.link.v1.SessionState` | `ownership_generation` | 4 | singular | `uint64` | `-` |
| `axis.link.v1.SessionState` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorkspaceState` | `workspace_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.WorkspaceState` | `name` | 2 | singular | `string` | `-` |
| `axis.link.v1.WorkspaceState` | `pinned` | 3 | singular | `bool` | `-` |
| `axis.link.v1.WorkspaceState` | `focused_tab_id` | 4 | optional | `string` | `_focused_tab_id` |
| `axis.link.v1.WorkspaceState` | `lifecycle` | 5 | singular | `string` | `-` |
| `axis.link.v1.WorkspaceState` | `ownership_generation` | 6 | singular | `uint64` | `-` |
| `axis.link.v1.WorkspaceState` | **reserved** | 7..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorkspaceCatalogState` | `workspaces` | 1 | repeated | `.axis.link.v1.WorkspaceState` | `-` |
| `axis.link.v1.WorkspaceCatalogState` | `worktrees` | 2 | repeated | `.axis.link.v1.WorktreeState` | `-` |
| `axis.link.v1.WorkspaceCatalogState` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.TabState` | `tab_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.TabState` | `workspace_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.TabState` | `name` | 3 | singular | `string` | `-` |
| `axis.link.v1.TabState` | `focused_pane_id` | 4 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.TabState` | `position` | 5 | singular | `int32` | `-` |
| `axis.link.v1.TabState` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.TabCatalogState` | `tabs` | 1 | repeated | `.axis.link.v1.TabState` | `-` |
| `axis.link.v1.TabCatalogState` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneState` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PaneState` | `tab_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.PaneState` | `name` | 3 | singular | `string` | `-` |
| `axis.link.v1.PaneState` | `dimensions` | 4 | singular | `.axis.link.v1.Dimensions` | `-` |
| `axis.link.v1.PaneState` | `status` | 5 | singular | `string` | `-` |
| `axis.link.v1.PaneState` | `agent_id` | 6 | optional | `string` | `_agent_id` |
| `axis.link.v1.PaneState` | `ownership_generation` | 7 | singular | `uint64` | `-` |
| `axis.link.v1.PaneState` | `outer_rectangle` | 8 | singular | `.axis.link.v1.PaneRectangle` | `-` |
| `axis.link.v1.PaneState` | `layout_order` | 9 | singular | `uint32` | `-` |
| `axis.link.v1.PaneState` | `focused` | 10 | singular | `bool` | `-` |
| `axis.link.v1.PaneState` | `workspace_id` | 11 | singular | `string` | `-` |
| `axis.link.v1.PaneState` | `layout_ownership_generation` | 12 | singular | `uint64` | `-` |
| `axis.link.v1.PaneState` | `content_rectangle` | 32 | singular | `.axis.link.v1.PaneRectangle` | `-` |
| `axis.link.v1.PaneState` | **reserved** | 13..32 (end exclusive) | - | - | - |
| `axis.link.v1.PaneCatalogState` | `panes` | 1 | repeated | `.axis.link.v1.PaneState` | `-` |
| `axis.link.v1.PaneCatalogState` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneRectangle` | `x` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.PaneRectangle` | `y` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.PaneRectangle` | `width` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.PaneRectangle` | `height` | 4 | singular | `uint32` | `-` |
| `axis.link.v1.PaneRectangle` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneLayoutLeaf` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PaneLayoutLeaf` | `outer_rectangle` | 2 | singular | `.axis.link.v1.PaneRectangle` | `-` |
| `axis.link.v1.PaneLayoutLeaf` | `order` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.PaneLayoutLeaf` | `focused` | 4 | singular | `bool` | `-` |
| `axis.link.v1.PaneLayoutLeaf` | `content_rectangle` | 16 | singular | `.axis.link.v1.PaneRectangle` | `-` |
| `axis.link.v1.PaneLayoutLeaf` | `path` | 17 | repeated | `bool` | `-` |
| `axis.link.v1.PaneLayoutLeaf` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneLayoutBranch` | `node_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PaneLayoutBranch` | `axis` | 2 | singular | `.axis.link.v1.SplitAxis` | `-` |
| `axis.link.v1.PaneLayoutBranch` | `ratio_basis_points` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.PaneLayoutBranch` | `outer_rectangle` | 4 | singular | `.axis.link.v1.PaneRectangle` | `-` |
| `axis.link.v1.PaneLayoutBranch` | `path` | 5 | repeated | `bool` | `-` |
| `axis.link.v1.PaneLayoutBranch` | `first` | 6 | singular | `.axis.link.v1.PaneLayoutNode` | `-` |
| `axis.link.v1.PaneLayoutBranch` | `second` | 7 | singular | `.axis.link.v1.PaneLayoutNode` | `-` |
| `axis.link.v1.PaneLayoutBranch` | **reserved** | 8..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneLayoutNode` | `pane` | 1 | singular | `.axis.link.v1.PaneLayoutLeaf` | `value` |
| `axis.link.v1.PaneLayoutNode` | `split` | 2 | singular | `.axis.link.v1.PaneLayoutBranch` | `value` |
| `axis.link.v1.PaneLayoutNode` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneLayoutSplit` | `node_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PaneLayoutSplit` | `axis` | 2 | singular | `.axis.link.v1.SplitAxis` | `-` |
| `axis.link.v1.PaneLayoutSplit` | `ratio_basis_points` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.PaneLayoutSplit` | `outer_rectangle` | 4 | singular | `.axis.link.v1.PaneRectangle` | `-` |
| `axis.link.v1.PaneLayoutSplit` | `path` | 5 | repeated | `bool` | `-` |
| `axis.link.v1.PaneLayoutSplit` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneLayoutState` | `workspace_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PaneLayoutState` | `tab_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.PaneLayoutState` | `ownership_generation` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.PaneLayoutState` | `zoomed` | 4 | singular | `bool` | `-` |
| `axis.link.v1.PaneLayoutState` | `focused_pane_id` | 5 | singular | `string` | `-` |
| `axis.link.v1.PaneLayoutState` | `outer_area` | 6 | singular | `.axis.link.v1.PaneRectangle` | `-` |
| `axis.link.v1.PaneLayoutState` | `root` | 7 | singular | `.axis.link.v1.PaneLayoutNode` | `-` |
| `axis.link.v1.PaneLayoutState` | `panes` | 8 | repeated | `.axis.link.v1.PaneLayoutLeaf` | `-` |
| `axis.link.v1.PaneLayoutState` | `splits` | 9 | repeated | `.axis.link.v1.PaneLayoutSplit` | `-` |
| `axis.link.v1.PaneLayoutState` | `content_area` | 32 | singular | `.axis.link.v1.PaneRectangle` | `-` |
| `axis.link.v1.PaneLayoutState` | `zoomed_pane_id` | 33 | optional | `string` | `_zoomed_pane_id` |
| `axis.link.v1.PaneLayoutState` | **reserved** | 10..32 (end exclusive) | - | - | - |
| `axis.link.v1.PaneLayoutResult` | `layout` | 1 | singular | `.axis.link.v1.PaneLayoutState` | `-` |
| `axis.link.v1.PaneLayoutResult` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneNeighborResult` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PaneNeighborResult` | `direction` | 2 | singular | `.axis.link.v1.Direction` | `-` |
| `axis.link.v1.PaneNeighborResult` | `neighbor_pane_id` | 3 | optional | `string` | `_neighbor_pane_id` |
| `axis.link.v1.PaneNeighborResult` | `layout` | 4 | singular | `.axis.link.v1.PaneLayoutState` | `-` |
| `axis.link.v1.PaneNeighborResult` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneEdgesResult` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PaneEdgesResult` | `left` | 2 | singular | `bool` | `-` |
| `axis.link.v1.PaneEdgesResult` | `right` | 3 | singular | `bool` | `-` |
| `axis.link.v1.PaneEdgesResult` | `up` | 4 | singular | `bool` | `-` |
| `axis.link.v1.PaneEdgesResult` | `down` | 5 | singular | `bool` | `-` |
| `axis.link.v1.PaneEdgesResult` | `layout` | 6 | singular | `.axis.link.v1.PaneLayoutState` | `-` |
| `axis.link.v1.PaneEdgesResult` | **reserved** | 7..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneFocusDirectionResult` | `changed` | 1 | singular | `bool` | `-` |
| `axis.link.v1.PaneFocusDirectionResult` | `reason` | 2 | optional | `string` | `_reason` |
| `axis.link.v1.PaneFocusDirectionResult` | `source_pane_id` | 3 | singular | `string` | `-` |
| `axis.link.v1.PaneFocusDirectionResult` | `focused_pane_id` | 4 | optional | `string` | `_focused_pane_id` |
| `axis.link.v1.PaneFocusDirectionResult` | `layout` | 5 | singular | `.axis.link.v1.PaneLayoutState` | `-` |
| `axis.link.v1.PaneFocusDirectionResult` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneResizeResult` | `changed` | 1 | singular | `bool` | `-` |
| `axis.link.v1.PaneResizeResult` | `reason` | 2 | optional | `string` | `_reason` |
| `axis.link.v1.PaneResizeResult` | `pane_id` | 3 | singular | `string` | `-` |
| `axis.link.v1.PaneResizeResult` | `focused_pane_id` | 4 | singular | `string` | `-` |
| `axis.link.v1.PaneResizeResult` | `layout` | 5 | singular | `.axis.link.v1.PaneLayoutState` | `-` |
| `axis.link.v1.PaneResizeResult` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.TerminalState` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.TerminalState` | `dimensions` | 2 | singular | `.axis.link.v1.Dimensions` | `-` |
| `axis.link.v1.TerminalState` | `model_revision` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.TerminalState` | `alternate_screen` | 4 | singular | `bool` | `-` |
| `axis.link.v1.TerminalState` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.TerminalCatalogState` | `terminals` | 1 | repeated | `.axis.link.v1.TerminalState` | `-` |
| `axis.link.v1.TerminalCatalogState` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.ProcessState` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.ProcessState` | `pid` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.ProcessState` | `start_time` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.ProcessState` | `executable` | 4 | singular | `string` | `-` |
| `axis.link.v1.ProcessState` | `status` | 5 | singular | `string` | `-` |
| `axis.link.v1.ProcessState` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.ProcessCatalogState` | `processes` | 1 | repeated | `.axis.link.v1.ProcessState` | `-` |
| `axis.link.v1.ProcessCatalogState` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.ResourceState` | `workspace_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.ResourceState` | `memory_bytes` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.ResourceState` | `cpu_millis` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.ResourceState` | `process_count` | 4 | singular | `uint32` | `-` |
| `axis.link.v1.ResourceState` | `measurement_supported` | 5 | singular | `bool` | `-` |
| `axis.link.v1.ResourceState` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.ResourceCatalogState` | `workspaces` | 1 | repeated | `.axis.link.v1.ResourceState` | `-` |
| `axis.link.v1.ResourceCatalogState` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.LifecycleState` | `draining` | 1 | singular | `bool` | `-` |
| `axis.link.v1.LifecycleState` | `owner_process_epoch` | 2 | singular | `string` | `-` |
| `axis.link.v1.LifecycleState` | `update_phase` | 3 | optional | `.axis.link.v1.UpdatePhase` | `_update_phase` |
| `axis.link.v1.LifecycleState` | `handoff_phase` | 4 | optional | `.axis.link.v1.HandoffPhase` | `_handoff_phase` |
| `axis.link.v1.LifecycleState` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.AttentionItem` | `attention_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.AttentionItem` | `workspace_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.AttentionItem` | `pane_id` | 3 | optional | `string` | `_pane_id` |
| `axis.link.v1.AttentionItem` | `level` | 4 | singular | `string` | `-` |
| `axis.link.v1.AttentionItem` | `summary` | 5 | singular | `string` | `-` |
| `axis.link.v1.AttentionItem` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.AttentionState` | `items` | 1 | repeated | `.axis.link.v1.AttentionItem` | `-` |
| `axis.link.v1.AttentionState` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.PeerState` | `attachment_id` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.PeerState` | `client_instance_id` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.PeerState` | `role` | 3 | singular | `.axis.link.v1.Role` | `-` |
| `axis.link.v1.PeerState` | `state` | 4 | singular | `.axis.link.v1.AttachmentState` | `-` |
| `axis.link.v1.PeerState` | `capabilities` | 5 | repeated | `.axis.link.v1.Capability` | `-` |
| `axis.link.v1.PeerState` | `product` | 6 | singular | `.axis.link.v1.ProductIdentity` | `-` |
| `axis.link.v1.PeerState` | `stream_count` | 7 | singular | `uint32` | `-` |
| `axis.link.v1.PeerState` | `stream_bytes` | 8 | singular | `uint64` | `-` |
| `axis.link.v1.PeerState` | `reliable_queue_messages` | 9 | singular | `uint32` | `-` |
| `axis.link.v1.PeerState` | `reliable_queue_bytes` | 10 | singular | `uint32` | `-` |
| `axis.link.v1.PeerState` | `last_error` | 11 | optional | `.axis.link.v1.Error` | `_last_error` |
| `axis.link.v1.PeerState` | **reserved** | 12..32 (end exclusive) | - | - | - |
| `axis.link.v1.PeerCatalogState` | `peers` | 1 | repeated | `.axis.link.v1.PeerState` | `-` |
| `axis.link.v1.PeerCatalogState` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.UpdateStatusState` | `active` | 1 | optional | `.axis.link.v1.UpdateTransaction` | `_active` |
| `axis.link.v1.UpdateStatusState` | `activated_sequences` | 2 | repeated | `.axis.link.v1.ActivatedSequence` | `-` |
| `axis.link.v1.UpdateStatusState` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.ActivatedSequence` | `channel` | 1 | singular | `string` | `-` |
| `axis.link.v1.ActivatedSequence` | `highest_sequence` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.ActivatedSequence` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorktreeState` | `worktree_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.WorktreeState` | `workspace_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.WorktreeState` | `repository_id` | 3 | singular | `string` | `-` |
| `axis.link.v1.WorktreeState` | `name` | 4 | singular | `string` | `-` |
| `axis.link.v1.WorktreeState` | `branch` | 5 | singular | `string` | `-` |
| `axis.link.v1.WorktreeState` | `status` | 6 | singular | `string` | `-` |
| `axis.link.v1.WorktreeState` | **reserved** | 7..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorktreeSourceInfo` | `repo_key` | 1 | singular | `string` | `-` |
| `axis.link.v1.WorktreeSourceInfo` | `repo_name` | 2 | singular | `string` | `-` |
| `axis.link.v1.WorktreeSourceInfo` | `repo_root` | 3 | singular | `string` | `-` |
| `axis.link.v1.WorktreeSourceInfo` | `source_checkout_path` | 4 | singular | `string` | `-` |
| `axis.link.v1.WorktreeSourceInfo` | `source_workspace_id` | 5 | optional | `string` | `_source_workspace_id` |
| `axis.link.v1.WorktreeSourceInfo` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorktreeInfo` | `path` | 1 | singular | `string` | `-` |
| `axis.link.v1.WorktreeInfo` | `branch` | 2 | optional | `string` | `_branch` |
| `axis.link.v1.WorktreeInfo` | `is_bare` | 3 | singular | `bool` | `-` |
| `axis.link.v1.WorktreeInfo` | `is_detached` | 4 | singular | `bool` | `-` |
| `axis.link.v1.WorktreeInfo` | `is_prunable` | 5 | singular | `bool` | `-` |
| `axis.link.v1.WorktreeInfo` | `is_linked_worktree` | 6 | singular | `bool` | `-` |
| `axis.link.v1.WorktreeInfo` | `open_workspace_id` | 7 | optional | `string` | `_open_workspace_id` |
| `axis.link.v1.WorktreeInfo` | `label` | 8 | singular | `string` | `-` |
| `axis.link.v1.WorktreeInfo` | **reserved** | 9..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorktreeListResult` | `source` | 1 | singular | `.axis.link.v1.WorktreeSourceInfo` | `-` |
| `axis.link.v1.WorktreeListResult` | `worktrees` | 2 | repeated | `.axis.link.v1.WorktreeInfo` | `-` |
| `axis.link.v1.WorktreeListResult` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorkspaceCandidate` | `path` | 1 | singular | `string` | `-` |
| `axis.link.v1.WorkspaceCandidate` | `suggested_name` | 2 | singular | `string` | `-` |
| `axis.link.v1.WorkspaceCandidate` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorkspaceCandidatesResult` | `candidates` | 1 | repeated | `.axis.link.v1.WorkspaceCandidate` | `-` |
| `axis.link.v1.WorkspaceCandidatesResult` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorkspaceLifecycleRecord` | `phase` | 1 | singular | `.axis.link.v1.WorkspaceLifecyclePhase` | `-` |
| `axis.link.v1.WorkspaceLifecycleRecord` | `last_activity_unix` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.WorkspaceLifecycleRecord` | `deadline_unix` | 3 | optional | `uint64` | `_deadline_unix` |
| `axis.link.v1.WorkspaceLifecycleRecord` | `pinned` | 4 | singular | `bool` | `-` |
| `axis.link.v1.WorkspaceLifecycleRecord` | `explicit_pin` | 5 | optional | `bool` | `_explicit_pin` |
| `axis.link.v1.WorkspaceLifecycleRecord` | `preservation_reason` | 6 | optional | `string` | `_preservation_reason` |
| `axis.link.v1.WorkspaceLifecycleRecord` | `retry_count` | 7 | singular | `uint32` | `-` |
| `axis.link.v1.WorkspaceLifecycleRecord` | **reserved** | 8..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorkspaceResourcesResult` | `workspace_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.WorkspaceResourcesResult` | `supported` | 2 | singular | `bool` | `-` |
| `axis.link.v1.WorkspaceResourcesResult` | `measurement` | 3 | singular | `bool` | `-` |
| `axis.link.v1.WorkspaceResourcesResult` | `enforcement` | 4 | singular | `bool` | `-` |
| `axis.link.v1.WorkspaceResourcesResult` | `stop` | 5 | singular | `bool` | `-` |
| `axis.link.v1.WorkspaceResourcesResult` | `reason` | 6 | optional | `string` | `_reason` |
| `axis.link.v1.WorkspaceResourcesResult` | `placement_error` | 7 | optional | `string` | `_placement_error` |
| `axis.link.v1.WorkspaceResourcesResult` | `cgroup` | 8 | optional | `string` | `_cgroup` |
| `axis.link.v1.WorkspaceResourcesResult` | `cpu_usec` | 9 | optional | `uint64` | `_cpu_usec` |
| `axis.link.v1.WorkspaceResourcesResult` | `memory_bytes` | 10 | optional | `uint64` | `_memory_bytes` |
| `axis.link.v1.WorkspaceResourcesResult` | `process_count` | 11 | optional | `uint64` | `_process_count` |
| `axis.link.v1.WorkspaceResourcesResult` | `pane_count` | 12 | singular | `uint32` | `-` |
| `axis.link.v1.WorkspaceResourcesResult` | `sample_truncated` | 13 | singular | `bool` | `-` |
| `axis.link.v1.WorkspaceResourcesResult` | `pinned` | 14 | singular | `bool` | `-` |
| `axis.link.v1.WorkspaceResourcesResult` | `lifecycle` | 15 | singular | `.axis.link.v1.WorkspaceLifecycleRecord` | `-` |
| `axis.link.v1.WorkspaceResourcesResult` | **reserved** | 16..32 (end exclusive) | - | - | - |
| `axis.link.v1.IntegrationState` | `integration_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.IntegrationState` | `version` | 2 | singular | `string` | `-` |
| `axis.link.v1.IntegrationState` | `installed` | 3 | singular | `bool` | `-` |
| `axis.link.v1.IntegrationState` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.IntegrationCatalogState` | `integrations` | 1 | repeated | `.axis.link.v1.IntegrationState` | `-` |
| `axis.link.v1.IntegrationCatalogState` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.PluginState` | `plugin_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.PluginState` | `version` | 2 | singular | `string` | `-` |
| `axis.link.v1.PluginState` | `enabled` | 3 | singular | `bool` | `-` |
| `axis.link.v1.PluginState` | `status` | 4 | singular | `string` | `-` |
| `axis.link.v1.PluginState` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.PluginCatalogState` | `plugins` | 1 | repeated | `.axis.link.v1.PluginState` | `-` |
| `axis.link.v1.PluginCatalogState` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.AgentState` | `agent_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.AgentState` | `pane_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.AgentState` | `name` | 3 | singular | `string` | `-` |
| `axis.link.v1.AgentState` | `status` | 4 | singular | `string` | `-` |
| `axis.link.v1.AgentState` | `session_id` | 5 | optional | `string` | `_session_id` |
| `axis.link.v1.AgentState` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.AgentCatalogState` | `agents` | 1 | repeated | `.axis.link.v1.AgentState` | `-` |
| `axis.link.v1.AgentCatalogState` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.PresentationEffectsState` | `window_title` | 1 | optional | `string` | `_window_title` |
| `axis.link.v1.PresentationEffectsState` | `mouse_capture` | 2 | singular | `bool` | `-` |
| `axis.link.v1.PresentationEffectsState` | `prefix_input_source` | 3 | singular | `string` | `-` |
| `axis.link.v1.PresentationEffectsState` | `sound_config_revision` | 4 | singular | `string` | `-` |
| `axis.link.v1.PresentationEffectsState` | `notifications` | 5 | repeated | `.axis.link.v1.Notification` | `-` |
| `axis.link.v1.PresentationEffectsState` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.SessionDelta` | `current` | 1 | optional | `.axis.link.v1.SessionState` | `_current` |
| `axis.link.v1.SessionDelta` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.WorkspaceDelta` | `upserted` | 1 | repeated | `.axis.link.v1.WorkspaceState` | `-` |
| `axis.link.v1.WorkspaceDelta` | `removed_ids` | 2 | repeated | `string` | `-` |
| `axis.link.v1.WorkspaceDelta` | `worktrees_upserted` | 3 | repeated | `.axis.link.v1.WorktreeState` | `-` |
| `axis.link.v1.WorkspaceDelta` | `removed_worktree_ids` | 4 | repeated | `string` | `-` |
| `axis.link.v1.WorkspaceDelta` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.TabDelta` | `upserted` | 1 | repeated | `.axis.link.v1.TabState` | `-` |
| `axis.link.v1.TabDelta` | `removed_ids` | 2 | repeated | `string` | `-` |
| `axis.link.v1.TabDelta` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PaneDelta` | `upserted` | 1 | repeated | `.axis.link.v1.PaneState` | `-` |
| `axis.link.v1.PaneDelta` | `removed_ids` | 2 | repeated | `string` | `-` |
| `axis.link.v1.PaneDelta` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.TerminalDelta` | `upserted` | 1 | repeated | `.axis.link.v1.TerminalState` | `-` |
| `axis.link.v1.TerminalDelta` | `removed_pane_ids` | 2 | repeated | `string` | `-` |
| `axis.link.v1.TerminalDelta` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.ProcessDelta` | `upserted` | 1 | repeated | `.axis.link.v1.ProcessState` | `-` |
| `axis.link.v1.ProcessDelta` | `removed_pane_ids` | 2 | repeated | `string` | `-` |
| `axis.link.v1.ProcessDelta` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.ResourceDelta` | `upserted` | 1 | repeated | `.axis.link.v1.ResourceState` | `-` |
| `axis.link.v1.ResourceDelta` | `removed_workspace_ids` | 2 | repeated | `string` | `-` |
| `axis.link.v1.ResourceDelta` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.LifecycleDelta` | `current` | 1 | singular | `.axis.link.v1.LifecycleState` | `-` |
| `axis.link.v1.LifecycleDelta` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.AttentionDelta` | `upserted` | 1 | repeated | `.axis.link.v1.AttentionItem` | `-` |
| `axis.link.v1.AttentionDelta` | `removed_ids` | 2 | repeated | `string` | `-` |
| `axis.link.v1.AttentionDelta` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PeerDelta` | `upserted` | 1 | repeated | `.axis.link.v1.PeerState` | `-` |
| `axis.link.v1.PeerDelta` | `removed_attachment_ids` | 2 | repeated | `bytes` | `-` |
| `axis.link.v1.PeerDelta` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.UpdateStatusDelta` | `current` | 1 | singular | `.axis.link.v1.UpdateStatusState` | `-` |
| `axis.link.v1.UpdateStatusDelta` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.IntegrationDelta` | `upserted` | 1 | repeated | `.axis.link.v1.IntegrationState` | `-` |
| `axis.link.v1.IntegrationDelta` | `removed_ids` | 2 | repeated | `string` | `-` |
| `axis.link.v1.IntegrationDelta` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PluginDelta` | `upserted` | 1 | repeated | `.axis.link.v1.PluginState` | `-` |
| `axis.link.v1.PluginDelta` | `removed_ids` | 2 | repeated | `string` | `-` |
| `axis.link.v1.PluginDelta` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.AgentDelta` | `upserted` | 1 | repeated | `.axis.link.v1.AgentState` | `-` |
| `axis.link.v1.AgentDelta` | `removed_ids` | 2 | repeated | `string` | `-` |
| `axis.link.v1.AgentDelta` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PresentationEffectDelta` | `current` | 1 | singular | `.axis.link.v1.PresentationEffectsState` | `-` |
| `axis.link.v1.PresentationEffectDelta` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.StreamOpen` | `stream_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.StreamOpen` | `direction` | 2 | singular | `.axis.link.v1.StreamDirection` | `-` |
| `axis.link.v1.StreamOpen` | `initial_credit_bytes` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.StreamOpen` | `port_connect` | 10 | singular | `.axis.link.v1.PortConnectPurpose` | `purpose` |
| `axis.link.v1.StreamOpen` | `clipboard_blob` | 11 | singular | `.axis.link.v1.ClipboardBlobPurpose` | `purpose` |
| `axis.link.v1.StreamOpen` | `file_object` | 12 | singular | `.axis.link.v1.FileObjectPurpose` | `purpose` |
| `axis.link.v1.StreamOpen` | `artifact` | 13 | singular | `.axis.link.v1.ArtifactPurpose` | `purpose` |
| `axis.link.v1.StreamOpen` | `graphics_blob` | 14 | singular | `.axis.link.v1.GraphicsBlobPurpose` | `purpose` |
| `axis.link.v1.StreamOpen` | `terminal_input` | 15 | singular | `.axis.link.v1.TerminalInputPurpose` | `purpose` |
| `axis.link.v1.StreamOpen` | `terminal_output` | 16 | singular | `.axis.link.v1.TerminalOutputPurpose` | `purpose` |
| `axis.link.v1.StreamOpen` | `event_feed` | 17 | singular | `.axis.link.v1.EventFeedPurpose` | `purpose` |
| `axis.link.v1.StreamOpen` | **reserved** | 4..10 (end exclusive) | - | - | - |
| `axis.link.v1.StreamOpen` | **reserved** | 18..32 (end exclusive) | - | - | - |
| `axis.link.v1.PortConnectPurpose` | `listener_id` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.PortConnectPurpose` | `catalog_revision` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.PortConnectPurpose` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClipboardBlobPurpose` | `object_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.ClipboardBlobPurpose` | `media_type` | 2 | singular | `string` | `-` |
| `axis.link.v1.ClipboardBlobPurpose` | `declared_size` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.ClipboardBlobPurpose` | `sha256` | 4 | singular | `bytes` | `-` |
| `axis.link.v1.ClipboardBlobPurpose` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.FileObjectPurpose` | `object_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.FileObjectPurpose` | `media_type` | 2 | singular | `string` | `-` |
| `axis.link.v1.FileObjectPurpose` | `declared_size` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.FileObjectPurpose` | `sha256` | 4 | singular | `bytes` | `-` |
| `axis.link.v1.FileObjectPurpose` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.ArtifactPurpose` | `object_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.ArtifactPurpose` | `signed_manifest` | 2 | singular | `.axis.link.v1.SignedUpdateManifest` | `-` |
| `axis.link.v1.ArtifactPurpose` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.GraphicsBlobPurpose` | `object_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.GraphicsBlobPurpose` | `declared_size` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.GraphicsBlobPurpose` | `sha256` | 3 | singular | `bytes` | `-` |
| `axis.link.v1.GraphicsBlobPurpose` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.TerminalInputPurpose` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.TerminalInputPurpose` | `ownership_generation` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.TerminalInputPurpose` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.TerminalOutputPurpose` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.TerminalOutputPurpose` | `model_revision` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.TerminalOutputPurpose` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.EventFeedPurpose` | `domains` | 1 | repeated | `.axis.link.v1.Domain` | `-` |
| `axis.link.v1.EventFeedPurpose` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.StreamAccept` | `stream_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.StreamAccept` | `initial_credit_bytes` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.StreamAccept` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.StreamData` | `stream_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.StreamData` | `offset` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.StreamData` | `data` | 3 | singular | `bytes` | `-` |
| `axis.link.v1.StreamData` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.StreamCredit` | `stream_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.StreamCredit` | `additional_bytes` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.StreamCredit` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.StreamHalfClose` | `stream_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.StreamHalfClose` | `direction` | 2 | singular | `.axis.link.v1.HalfCloseDirection` | `-` |
| `axis.link.v1.StreamHalfClose` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.StreamFinish` | `stream_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.StreamFinish` | `final_length` | 2 | optional | `uint64` | `_final_length` |
| `axis.link.v1.StreamFinish` | `sha256` | 3 | optional | `bytes` | `_sha256` |
| `axis.link.v1.StreamFinish` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.StreamComplete` | `stream_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.StreamComplete` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.StreamAbort` | `stream_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.StreamAbort` | `error` | 2 | singular | `.axis.link.v1.Error` | `-` |
| `axis.link.v1.StreamAbort` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PresentationBaseline` | `sequence` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.PresentationBaseline` | `dimensions` | 2 | singular | `.axis.link.v1.Dimensions` | `-` |
| `axis.link.v1.PresentationBaseline` | `encoding` | 3 | singular | `.axis.link.v1.PresentationEncoding` | `-` |
| `axis.link.v1.PresentationBaseline` | `semantic` | 10 | singular | `.axis.link.v1.SemanticGrid` | `content` |
| `axis.link.v1.PresentationBaseline` | `ansi` | 11 | singular | `bytes` | `content` |
| `axis.link.v1.PresentationBaseline` | `graphics` | 12 | repeated | `.axis.link.v1.GraphicPlacement` | `-` |
| `axis.link.v1.PresentationBaseline` | **reserved** | 4..10 (end exclusive) | - | - | - |
| `axis.link.v1.PresentationBaseline` | **reserved** | 13..32 (end exclusive) | - | - | - |
| `axis.link.v1.PresentationFrame` | `sequence` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.PresentationFrame` | `baseline_sequence` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.PresentationFrame` | `dimensions` | 3 | singular | `.axis.link.v1.Dimensions` | `-` |
| `axis.link.v1.PresentationFrame` | `encoding` | 4 | singular | `.axis.link.v1.PresentationEncoding` | `-` |
| `axis.link.v1.PresentationFrame` | `semantic` | 10 | singular | `.axis.link.v1.SemanticPatch` | `content` |
| `axis.link.v1.PresentationFrame` | `ansi` | 11 | singular | `bytes` | `content` |
| `axis.link.v1.PresentationFrame` | `graphics` | 12 | repeated | `.axis.link.v1.GraphicPlacement` | `-` |
| `axis.link.v1.PresentationFrame` | **reserved** | 5..10 (end exclusive) | - | - | - |
| `axis.link.v1.PresentationFrame` | **reserved** | 13..32 (end exclusive) | - | - | - |
| `axis.link.v1.SemanticGrid` | `cells` | 1 | repeated | `.axis.link.v1.Cell` | `-` |
| `axis.link.v1.SemanticGrid` | `cursor` | 2 | singular | `.axis.link.v1.Cursor` | `-` |
| `axis.link.v1.SemanticGrid` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.SemanticPatch` | `runs` | 1 | repeated | `.axis.link.v1.CellRun` | `-` |
| `axis.link.v1.SemanticPatch` | `cursor` | 2 | singular | `.axis.link.v1.Cursor` | `-` |
| `axis.link.v1.SemanticPatch` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.CellRun` | `start_index` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.CellRun` | `cells` | 2 | repeated | `.axis.link.v1.Cell` | `-` |
| `axis.link.v1.CellRun` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.Cell` | `text` | 1 | singular | `string` | `-` |
| `axis.link.v1.Cell` | `foreground_rgb` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.Cell` | `background_rgb` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.Cell` | `attributes` | 4 | singular | `uint32` | `-` |
| `axis.link.v1.Cell` | `width` | 5 | singular | `uint32` | `-` |
| `axis.link.v1.Cell` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.Cursor` | `column` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.Cursor` | `row` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.Cursor` | `visible` | 3 | singular | `bool` | `-` |
| `axis.link.v1.Cursor` | `shape` | 4 | singular | `string` | `-` |
| `axis.link.v1.Cursor` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.GraphicPlacement` | `object_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.GraphicPlacement` | `column` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.GraphicPlacement` | `row` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.GraphicPlacement` | `width_cells` | 4 | singular | `uint32` | `-` |
| `axis.link.v1.GraphicPlacement` | `height_cells` | 5 | singular | `uint32` | `-` |
| `axis.link.v1.GraphicPlacement` | `z_index` | 6 | singular | `int32` | `-` |
| `axis.link.v1.GraphicPlacement` | **reserved** | 7..16 (end exclusive) | - | - | - |
| `axis.link.v1.InputBatch` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.InputBatch` | `ownership_generation` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.InputBatch` | `events` | 3 | repeated | `.axis.link.v1.InputEvent` | `-` |
| `axis.link.v1.InputBatch` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.InputEvent` | `key` | 1 | singular | `.axis.link.v1.KeyEvent` | `event` |
| `axis.link.v1.InputEvent` | `mouse` | 2 | singular | `.axis.link.v1.MouseEvent` | `event` |
| `axis.link.v1.InputEvent` | `paste` | 3 | singular | `.axis.link.v1.PasteEvent` | `event` |
| `axis.link.v1.InputEvent` | `focus` | 4 | singular | `.axis.link.v1.FocusEvent` | `event` |
| `axis.link.v1.InputEvent` | `raw` | 5 | singular | `.axis.link.v1.RawInput` | `event` |
| `axis.link.v1.InputEvent` | `scroll` | 6 | singular | `.axis.link.v1.ScrollEvent` | `event` |
| `axis.link.v1.InputEvent` | `resize` | 7 | singular | `.axis.link.v1.ResizeEvent` | `event` |
| `axis.link.v1.InputEvent` | **reserved** | 8..16 (end exclusive) | - | - | - |
| `axis.link.v1.KeyEvent` | `key` | 1 | singular | `string` | `-` |
| `axis.link.v1.KeyEvent` | `modifiers` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.KeyEvent` | `repeat` | 3 | singular | `bool` | `-` |
| `axis.link.v1.KeyEvent` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.MouseEvent` | `column` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.MouseEvent` | `row` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.MouseEvent` | `button` | 3 | singular | `uint32` | `-` |
| `axis.link.v1.MouseEvent` | `modifiers` | 4 | singular | `uint32` | `-` |
| `axis.link.v1.MouseEvent` | `action` | 5 | singular | `string` | `-` |
| `axis.link.v1.MouseEvent` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.PasteEvent` | `text` | 1 | singular | `string` | `-` |
| `axis.link.v1.PasteEvent` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.FocusEvent` | `focused` | 1 | singular | `bool` | `-` |
| `axis.link.v1.FocusEvent` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.RawInput` | `data` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.RawInput` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.ScrollEvent` | `lines` | 1 | singular | `int64` | `-` |
| `axis.link.v1.ScrollEvent` | `attach_to_bottom` | 2 | singular | `bool` | `-` |
| `axis.link.v1.ScrollEvent` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.ResizeEvent` | `dimensions` | 1 | singular | `.axis.link.v1.Dimensions` | `-` |
| `axis.link.v1.ResizeEvent` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.PresentationControl` | `terminal_attach` | 1 | singular | `.axis.link.v1.TerminalAttach` | `control` |
| `axis.link.v1.PresentationControl` | `terminal_observe` | 2 | singular | `.axis.link.v1.TerminalObserve` | `control` |
| `axis.link.v1.PresentationControl` | `terminal_takeover` | 3 | singular | `.axis.link.v1.TerminalTakeover` | `control` |
| `axis.link.v1.PresentationControl` | `scroll_attach` | 4 | singular | `.axis.link.v1.ScrollAttach` | `control` |
| `axis.link.v1.PresentationControl` | `mouse_capture` | 5 | singular | `.axis.link.v1.MouseCapture` | `control` |
| `axis.link.v1.PresentationControl` | `keybinding_config` | 6 | singular | `.axis.link.v1.KeybindingConfig` | `control` |
| `axis.link.v1.PresentationControl` | `input_source` | 7 | singular | `.axis.link.v1.InputSource` | `control` |
| `axis.link.v1.PresentationControl` | `sound_config` | 8 | singular | `.axis.link.v1.SoundConfig` | `control` |
| `axis.link.v1.PresentationControl` | **reserved** | 9..32 (end exclusive) | - | - | - |
| `axis.link.v1.TerminalAttach` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.TerminalAttach` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.TerminalObserve` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.TerminalObserve` | `dimensions` | 16 | singular | `.axis.link.v1.Dimensions` | `-` |
| `axis.link.v1.TerminalObserve` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.TerminalObserve` | **reserved** | 17..32 (end exclusive) | - | - | - |
| `axis.link.v1.TerminalTakeover` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.TerminalTakeover` | `expected_ownership_generation` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.TerminalTakeover` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.ScrollAttach` | `pane_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.ScrollAttach` | `attached` | 2 | singular | `bool` | `-` |
| `axis.link.v1.ScrollAttach` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.MouseCapture` | `enabled` | 1 | singular | `bool` | `-` |
| `axis.link.v1.MouseCapture` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.KeybindingConfig` | `revision` | 1 | singular | `string` | `-` |
| `axis.link.v1.KeybindingConfig` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.InputSource` | `name` | 1 | singular | `string` | `-` |
| `axis.link.v1.InputSource` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.SoundConfig` | `revision` | 1 | singular | `string` | `-` |
| `axis.link.v1.SoundConfig` | `enabled` | 2 | singular | `bool` | `-` |
| `axis.link.v1.SoundConfig` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientEffect` | `request_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.ClientEffect` | `initiating_principal` | 2 | singular | `.axis.link.v1.TransportPrincipal` | `-` |
| `axis.link.v1.ClientEffect` | `workspace_id` | 3 | singular | `string` | `-` |
| `axis.link.v1.ClientEffect` | `pane_id` | 4 | singular | `string` | `-` |
| `axis.link.v1.ClientEffect` | `ownership_generation` | 5 | singular | `uint64` | `-` |
| `axis.link.v1.ClientEffect` | `target_attachment_id` | 6 | singular | `bytes` | `-` |
| `axis.link.v1.ClientEffect` | `required_capability` | 7 | singular | `.axis.link.v1.Capability` | `-` |
| `axis.link.v1.ClientEffect` | `browser_open` | 10 | singular | `.axis.link.v1.BrowserTarget` | `effect` |
| `axis.link.v1.ClientEffect` | `clipboard` | 11 | singular | `.axis.link.v1.ClipboardRequest` | `effect` |
| `axis.link.v1.ClientEffect` | `window_title` | 12 | singular | `.axis.link.v1.WindowTitle` | `effect` |
| `axis.link.v1.ClientEffect` | `notification` | 13 | singular | `.axis.link.v1.Notification` | `effect` |
| `axis.link.v1.ClientEffect` | **reserved** | 8..10 (end exclusive) | - | - | - |
| `axis.link.v1.ClientEffect` | **reserved** | 14..18 (end exclusive) | - | - | - |
| `axis.link.v1.ClientEffect` | **reserved** | 18..32 (end exclusive) | - | - | - |
| `axis.link.v1.ClientEffectResult` | `request_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.ClientEffectResult` | `success` | 2 | singular | `.axis.link.v1.EmptyResult` | `outcome` |
| `axis.link.v1.ClientEffectResult` | `error` | 3 | singular | `.axis.link.v1.Error` | `outcome` |
| `axis.link.v1.ClientEffectResult` | `clipboard_offer` | 16 | singular | `.axis.link.v1.ClipboardOffer` | `outcome` |
| `axis.link.v1.ClientEffectResult` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientControlPlaneRequest` | `client_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.ClientControlPlaneRequest` | `epoch` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.ClientControlPlaneRequest` | `request_id` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.ClientControlPlaneRequest` | `operation` | 4 | singular | `.axis.link.v1.ClientControlPlaneOperation` | `-` |
| `axis.link.v1.ClientControlPlaneRequest` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientControlPlaneResult` | `client_id` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.ClientControlPlaneResult` | `epoch` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.ClientControlPlaneResult` | `request_id` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.ClientControlPlaneResult` | `catalog` | 4 | singular | `.axis.link.v1.ClientSessionCatalog` | `-` |
| `axis.link.v1.ClientControlPlaneResult` | `reconnect_session` | 5 | singular | `.axis.link.v1.ControlPlaneSessionRef` | `-` |
| `axis.link.v1.ClientControlPlaneResult` | `error` | 6 | optional | `string` | `_error` |
| `axis.link.v1.ClientControlPlaneResult` | **reserved** | 7..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientControlPlaneOperation` | `refresh` | 1 | singular | `.axis.link.v1.EmptyResult` | `operation` |
| `axis.link.v1.ClientControlPlaneOperation` | `default_session` | 2 | singular | `.axis.link.v1.ClientControlPlaneConnection` | `operation` |
| `axis.link.v1.ClientControlPlaneOperation` | `create_session` | 3 | singular | `.axis.link.v1.ClientControlPlaneCreateSession` | `operation` |
| `axis.link.v1.ClientControlPlaneOperation` | `stop_session` | 4 | singular | `.axis.link.v1.ControlPlaneSessionRef` | `operation` |
| `axis.link.v1.ClientControlPlaneOperation` | `reset_session` | 5 | singular | `.axis.link.v1.ClientControlPlaneResetSession` | `operation` |
| `axis.link.v1.ClientControlPlaneOperation` | `delete_session` | 6 | singular | `.axis.link.v1.ControlPlaneSessionRef` | `operation` |
| `axis.link.v1.ClientControlPlaneOperation` | `add_connection` | 7 | singular | `.axis.link.v1.ClientControlPlaneAddConnection` | `operation` |
| `axis.link.v1.ClientControlPlaneOperation` | `start_session` | 8 | singular | `.axis.link.v1.ControlPlaneSessionRef` | `operation` |
| `axis.link.v1.ClientControlPlaneOperation` | **reserved** | 9..32 (end exclusive) | - | - | - |
| `axis.link.v1.ClientControlPlaneConnection` | `connection` | 1 | singular | `string` | `-` |
| `axis.link.v1.ClientControlPlaneConnection` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientControlPlaneCreateSession` | `connection` | 1 | singular | `string` | `-` |
| `axis.link.v1.ClientControlPlaneCreateSession` | `session` | 2 | singular | `string` | `-` |
| `axis.link.v1.ClientControlPlaneCreateSession` | `root` | 3 | optional | `string` | `_root` |
| `axis.link.v1.ClientControlPlaneCreateSession` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientControlPlaneResetSession` | `session` | 1 | singular | `.axis.link.v1.ControlPlaneSessionRef` | `-` |
| `axis.link.v1.ClientControlPlaneResetSession` | `reconnect` | 2 | singular | `bool` | `-` |
| `axis.link.v1.ClientControlPlaneResetSession` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientControlPlaneAddConnection` | `name` | 1 | singular | `string` | `-` |
| `axis.link.v1.ClientControlPlaneAddConnection` | `transport` | 2 | singular | `.axis.link.v1.ClientRemoteTransport` | `-` |
| `axis.link.v1.ClientControlPlaneAddConnection` | `target` | 3 | singular | `string` | `-` |
| `axis.link.v1.ClientControlPlaneAddConnection` | `propagate_keybindings` | 4 | singular | `bool` | `-` |
| `axis.link.v1.ClientControlPlaneAddConnection` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.ControlPlaneSessionRef` | `connection` | 1 | singular | `string` | `-` |
| `axis.link.v1.ControlPlaneSessionRef` | `session` | 2 | singular | `string` | `-` |
| `axis.link.v1.ControlPlaneSessionRef` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.ControlPlaneWorkspaceRef` | `connection` | 1 | singular | `string` | `-` |
| `axis.link.v1.ControlPlaneWorkspaceRef` | `session` | 2 | singular | `string` | `-` |
| `axis.link.v1.ControlPlaneWorkspaceRef` | `workspace_id` | 3 | singular | `string` | `-` |
| `axis.link.v1.ControlPlaneWorkspaceRef` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.ControlPlaneAgentRef` | `connection` | 1 | singular | `string` | `-` |
| `axis.link.v1.ControlPlaneAgentRef` | `session` | 2 | singular | `string` | `-` |
| `axis.link.v1.ControlPlaneAgentRef` | `workspace_id` | 3 | singular | `string` | `-` |
| `axis.link.v1.ControlPlaneAgentRef` | `tab_id` | 4 | singular | `string` | `-` |
| `axis.link.v1.ControlPlaneAgentRef` | `pane_id` | 5 | singular | `string` | `-` |
| `axis.link.v1.ControlPlaneAgentRef` | `agent_id` | 6 | singular | `string` | `-` |
| `axis.link.v1.ControlPlaneAgentRef` | **reserved** | 7..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientControlActions` | `inspect` | 1 | singular | `bool` | `-` |
| `axis.link.v1.ClientControlActions` | `focus` | 2 | singular | `bool` | `-` |
| `axis.link.v1.ClientControlActions` | `stop` | 3 | singular | `bool` | `-` |
| `axis.link.v1.ClientControlActions` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientConnectionView` | `id` | 1 | singular | `string` | `-` |
| `axis.link.v1.ClientConnectionView` | `freshness` | 2 | singular | `.axis.link.v1.ClientCatalogFreshness` | `-` |
| `axis.link.v1.ClientConnectionView` | `actions` | 3 | singular | `.axis.link.v1.ClientControlActions` | `-` |
| `axis.link.v1.ClientConnectionView` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientSessionView` | `id` | 1 | singular | `.axis.link.v1.ControlPlaneSessionRef` | `-` |
| `axis.link.v1.ClientSessionView` | `running` | 2 | singular | `bool` | `-` |
| `axis.link.v1.ClientSessionView` | `configured` | 3 | singular | `bool` | `-` |
| `axis.link.v1.ClientSessionView` | `root` | 4 | optional | `string` | `_root` |
| `axis.link.v1.ClientSessionView` | `root_conflict` | 5 | singular | `bool` | `-` |
| `axis.link.v1.ClientSessionView` | `freshness` | 6 | singular | `.axis.link.v1.ClientCatalogFreshness` | `-` |
| `axis.link.v1.ClientSessionView` | `actions` | 7 | singular | `.axis.link.v1.ClientControlActions` | `-` |
| `axis.link.v1.ClientSessionView` | **reserved** | 8..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientSessionCandidateView` | `connection` | 1 | singular | `string` | `-` |
| `axis.link.v1.ClientSessionCandidateView` | `suggested_name` | 2 | singular | `string` | `-` |
| `axis.link.v1.ClientSessionCandidateView` | `root` | 3 | singular | `string` | `-` |
| `axis.link.v1.ClientSessionCandidateView` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientWorkspaceView` | `id` | 1 | singular | `.axis.link.v1.ControlPlaneWorkspaceRef` | `-` |
| `axis.link.v1.ClientWorkspaceView` | `label` | 2 | singular | `string` | `-` |
| `axis.link.v1.ClientWorkspaceView` | `agent_status` | 3 | singular | `.axis.link.v1.ApiResultAgentStatus` | `-` |
| `axis.link.v1.ClientWorkspaceView` | `freshness` | 4 | singular | `.axis.link.v1.ClientCatalogFreshness` | `-` |
| `axis.link.v1.ClientWorkspaceView` | `actions` | 5 | singular | `.axis.link.v1.ClientControlActions` | `-` |
| `axis.link.v1.ClientWorkspaceView` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientAgentView` | `id` | 1 | singular | `.axis.link.v1.ControlPlaneAgentRef` | `-` |
| `axis.link.v1.ClientAgentView` | `label` | 2 | singular | `string` | `-` |
| `axis.link.v1.ClientAgentView` | `context` | 3 | singular | `string` | `-` |
| `axis.link.v1.ClientAgentView` | `state` | 4 | singular | `.axis.link.v1.ApiResultAgentStatus` | `-` |
| `axis.link.v1.ClientAgentView` | `freshness` | 5 | singular | `.axis.link.v1.ClientCatalogFreshness` | `-` |
| `axis.link.v1.ClientAgentView` | `actions` | 6 | singular | `.axis.link.v1.ClientControlActions` | `-` |
| `axis.link.v1.ClientAgentView` | **reserved** | 7..16 (end exclusive) | - | - | - |
| `axis.link.v1.ClientSessionCatalog` | `connections` | 1 | repeated | `.axis.link.v1.ClientConnectionView` | `-` |
| `axis.link.v1.ClientSessionCatalog` | `sessions` | 2 | repeated | `.axis.link.v1.ClientSessionView` | `-` |
| `axis.link.v1.ClientSessionCatalog` | `session_candidates` | 3 | repeated | `.axis.link.v1.ClientSessionCandidateView` | `-` |
| `axis.link.v1.ClientSessionCatalog` | `workspaces` | 4 | repeated | `.axis.link.v1.ClientWorkspaceView` | `-` |
| `axis.link.v1.ClientSessionCatalog` | `agents` | 5 | repeated | `.axis.link.v1.ClientAgentView` | `-` |
| `axis.link.v1.ClientSessionCatalog` | `runtime_snapshots` | 6 | repeated | `.axis.link.v1.ControlPlaneSessionRef` | `-` |
| `axis.link.v1.ClientSessionCatalog` | **reserved** | 7..16 (end exclusive) | - | - | - |
| `axis.link.v1.WindowTitle` | `title` | 1 | optional | `string` | `_title` |
| `axis.link.v1.WindowTitle` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.Notification` | `title` | 1 | singular | `string` | `-` |
| `axis.link.v1.Notification` | `body` | 2 | singular | `string` | `-` |
| `axis.link.v1.Notification` | `level` | 3 | singular | `string` | `-` |
| `axis.link.v1.Notification` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.PortRecord` | `listener_id` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.PortRecord` | `port` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.PortRecord` | `family` | 3 | singular | `.axis.link.v1.IpFamily` | `-` |
| `axis.link.v1.PortRecord` | `bind_scope` | 4 | singular | `.axis.link.v1.BindScope` | `-` |
| `axis.link.v1.PortRecord` | `protocol` | 5 | singular | `.axis.link.v1.TransportProtocol` | `-` |
| `axis.link.v1.PortRecord` | `generation` | 6 | singular | `uint64` | `-` |
| `axis.link.v1.PortRecord` | `available` | 7 | singular | `bool` | `-` |
| `axis.link.v1.PortRecord` | `local_address` | 8 | singular | `string` | `-` |
| `axis.link.v1.PortRecord` | `pane_id` | 9 | optional | `string` | `_pane_id` |
| `axis.link.v1.PortRecord` | `workspace_id` | 10 | optional | `string` | `_workspace_id` |
| `axis.link.v1.PortRecord` | `process_id` | 11 | optional | `uint64` | `_process_id` |
| `axis.link.v1.PortRecord` | `process_start_time` | 12 | optional | `uint64` | `_process_start_time` |
| `axis.link.v1.PortRecord` | `socket_inode` | 13 | optional | `uint64` | `_socket_inode` |
| `axis.link.v1.PortRecord` | `network_namespace_id` | 14 | optional | `string` | `_network_namespace_id` |
| `axis.link.v1.PortRecord` | **reserved** | 15..32 (end exclusive) | - | - | - |
| `axis.link.v1.PortCatalogState` | `catalog_revision` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.PortCatalogState` | `authoritative` | 2 | singular | `bool` | `-` |
| `axis.link.v1.PortCatalogState` | `complete` | 3 | singular | `bool` | `-` |
| `axis.link.v1.PortCatalogState` | `listeners` | 4 | repeated | `.axis.link.v1.PortRecord` | `-` |
| `axis.link.v1.PortCatalogState` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.PortCatalogDelta` | `upserted` | 1 | repeated | `.axis.link.v1.PortRecord` | `-` |
| `axis.link.v1.PortCatalogDelta` | `removed_listener_ids` | 2 | repeated | `bytes` | `-` |
| `axis.link.v1.PortCatalogDelta` | `authoritative` | 3 | singular | `bool` | `-` |
| `axis.link.v1.PortCatalogDelta` | `complete` | 4 | singular | `bool` | `-` |
| `axis.link.v1.PortCatalogDelta` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.PortMapping` | `listener_id` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.PortMapping` | `requested_port` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.PortMapping` | `family` | 3 | singular | `.axis.link.v1.IpFamily` | `-` |
| `axis.link.v1.PortMapping` | `status` | 4 | singular | `string` | `-` |
| `axis.link.v1.PortMapping` | `detail` | 5 | optional | `string` | `_detail` |
| `axis.link.v1.PortMapping` | **reserved** | 6..16 (end exclusive) | - | - | - |
| `axis.link.v1.PortMappingState` | `mappings` | 1 | repeated | `.axis.link.v1.PortMapping` | `-` |
| `axis.link.v1.PortMappingState` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.StagedObject` | `object_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.StagedObject` | `declared_size` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.StagedObject` | `received_size` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.StagedObject` | `sha256` | 4 | singular | `bytes` | `-` |
| `axis.link.v1.StagedObject` | `media_type` | 5 | singular | `string` | `-` |
| `axis.link.v1.StagedObject` | `finalized` | 6 | singular | `bool` | `-` |
| `axis.link.v1.StagedObject` | **reserved** | 7..16 (end exclusive) | - | - | - |
| `axis.link.v1.UpdateManifest` | `format_version` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.UpdateManifest` | `key_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.UpdateManifest` | `channel` | 3 | singular | `.axis.link.v1.UpdateChannel` | `-` |
| `axis.link.v1.UpdateManifest` | `version` | 4 | singular | `string` | `-` |
| `axis.link.v1.UpdateManifest` | `build_id` | 5 | singular | `string` | `-` |
| `axis.link.v1.UpdateManifest` | `protocol_major_min` | 6 | singular | `uint32` | `-` |
| `axis.link.v1.UpdateManifest` | `protocol_major_max` | 7 | singular | `uint32` | `-` |
| `axis.link.v1.UpdateManifest` | `protocol_minor_max` | 8 | singular | `uint32` | `-` |
| `axis.link.v1.UpdateManifest` | `target_triple` | 9 | singular | `string` | `-` |
| `axis.link.v1.UpdateManifest` | `size` | 10 | singular | `uint64` | `-` |
| `axis.link.v1.UpdateManifest` | `sha256` | 11 | singular | `bytes` | `-` |
| `axis.link.v1.UpdateManifest` | `created_unix_seconds` | 12 | singular | `uint64` | `-` |
| `axis.link.v1.UpdateManifest` | `expires_unix_seconds` | 13 | singular | `uint64` | `-` |
| `axis.link.v1.UpdateManifest` | `anti_rollback_sequence` | 14 | singular | `uint64` | `-` |
| `axis.link.v1.UpdateManifest` | `target_os` | 15 | singular | `.axis.link.v1.TargetOs` | `-` |
| `axis.link.v1.UpdateManifest` | `target_arch` | 16 | singular | `.axis.link.v1.TargetArch` | `-` |
| `axis.link.v1.UpdateManifest` | **reserved** | 17..32 (end exclusive) | - | - | - |
| `axis.link.v1.SignedUpdateManifest` | `manifest_protobuf` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.SignedUpdateManifest` | `signatures` | 2 | repeated | `.axis.link.v1.UpdateSignature` | `-` |
| `axis.link.v1.SignedUpdateManifest` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.UpdateSignature` | `key_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.UpdateSignature` | `signature` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.UpdateSignature` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.UpdateArtifactIdentity` | `object_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.UpdateArtifactIdentity` | `manifest_sha256` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.UpdateArtifactIdentity` | `artifact_sha256` | 3 | singular | `bytes` | `-` |
| `axis.link.v1.UpdateArtifactIdentity` | `anti_rollback_sequence` | 4 | singular | `uint64` | `-` |
| `axis.link.v1.UpdateArtifactIdentity` | `channel` | 5 | singular | `.axis.link.v1.UpdateChannel` | `-` |
| `axis.link.v1.UpdateArtifactIdentity` | `version` | 6 | singular | `string` | `-` |
| `axis.link.v1.UpdateArtifactIdentity` | `verified_key_ids` | 7 | repeated | `string` | `-` |
| `axis.link.v1.UpdateArtifactIdentity` | **reserved** | 8..16 (end exclusive) | - | - | - |
| `axis.link.v1.UpdateJournalRecord` | `format_version` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.UpdateJournalRecord` | `transaction_id` | 2 | singular | `string` | `-` |
| `axis.link.v1.UpdateJournalRecord` | `journal_sequence` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.UpdateJournalRecord` | `event` | 4 | singular | `.axis.link.v1.UpdateJournalEvent` | `-` |
| `axis.link.v1.UpdateJournalRecord` | `resulting_phase` | 5 | singular | `.axis.link.v1.UpdatePhase` | `-` |
| `axis.link.v1.UpdateJournalRecord` | `previous_record_sha256` | 6 | singular | `bytes` | `-` |
| `axis.link.v1.UpdateJournalRecord` | `signed_manifest_sha256` | 7 | singular | `bytes` | `-` |
| `axis.link.v1.UpdateJournalRecord` | `artifact` | 8 | singular | `.axis.link.v1.UpdateArtifactIdentity` | `-` |
| `axis.link.v1.UpdateJournalRecord` | `prior_signed_artifact` | 9 | optional | `.axis.link.v1.UpdateArtifactIdentity` | `_prior_signed_artifact` |
| `axis.link.v1.UpdateJournalRecord` | `ownership_epoch` | 10 | singular | `uint64` | `-` |
| `axis.link.v1.UpdateJournalRecord` | **reserved** | 11..32 (end exclusive) | - | - | - |
| `axis.link.v1.UpdateTransaction` | `transaction_id` | 1 | singular | `string` | `-` |
| `axis.link.v1.UpdateTransaction` | `phase` | 2 | singular | `.axis.link.v1.UpdatePhase` | `-` |
| `axis.link.v1.UpdateTransaction` | `signed_manifest` | 3 | singular | `.axis.link.v1.SignedUpdateManifest` | `-` |
| `axis.link.v1.UpdateTransaction` | `staged_object_id` | 4 | singular | `string` | `-` |
| `axis.link.v1.UpdateTransaction` | `participant_attachment_ids` | 5 | repeated | `bytes` | `-` |
| `axis.link.v1.UpdateTransaction` | `error` | 6 | optional | `.axis.link.v1.Error` | `_error` |
| `axis.link.v1.UpdateTransaction` | `verified_runnable_binary` | 7 | singular | `bool` | `-` |
| `axis.link.v1.UpdateTransaction` | `live_runtime_owner` | 8 | singular | `bool` | `-` |
| `axis.link.v1.UpdateTransaction` | `pane_pty_owner` | 9 | singular | `bool` | `-` |
| `axis.link.v1.UpdateTransaction` | `prior_signed_artifact` | 10 | optional | `.axis.link.v1.UpdateArtifactIdentity` | `_prior_signed_artifact` |
| `axis.link.v1.UpdateTransaction` | `journal_sequence` | 11 | singular | `uint64` | `-` |
| `axis.link.v1.UpdateTransaction` | `ownership_epoch` | 12 | singular | `uint64` | `-` |
| `axis.link.v1.UpdateTransaction` | **reserved** | 13..32 (end exclusive) | - | - | - |
| `axis.link.v1.HandoffAttachmentState` | `attachment_id` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `client_instance_id` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `principal` | 3 | singular | `.axis.link.v1.TransportPrincipal` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `role` | 4 | singular | `.axis.link.v1.Role` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `capabilities` | 5 | repeated | `.axis.link.v1.Capability` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `protocol_major` | 6 | singular | `uint32` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `protocol_minor` | 7 | singular | `uint32` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `next_inbound_message_id` | 8 | singular | `uint64` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `next_outbound_message_id` | 9 | singular | `uint64` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `subscriptions` | 10 | repeated | `.axis.link.v1.SubscriptionCursor` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `presentation` | 11 | optional | `.axis.link.v1.PresentationCursor` | `_presentation` |
| `axis.link.v1.HandoffAttachmentState` | `decoder_partial_buffer` | 12 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `queued_envelopes` | 13 | repeated | `.axis.link.v1.QueuedEnvelope` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `transferable_requests` | 14 | repeated | `.axis.link.v1.HandoffRequestState` | `-` |
| `axis.link.v1.HandoffAttachmentState` | `link_fd_index` | 15 | singular | `uint32` | `-` |
| `axis.link.v1.HandoffAttachmentState` | **reserved** | 16..32 (end exclusive) | - | - | - |
| `axis.link.v1.HandoffRequestState` | `request` | 1 | singular | `.axis.link.v1.Request` | `-` |
| `axis.link.v1.HandoffRequestState` | `deadline_remaining_ms` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.HandoffRequestState` | `committed` | 3 | singular | `bool` | `-` |
| `axis.link.v1.HandoffRequestState` | `request_payload_sha256` | 4 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffRequestState` | **reserved** | 5..16 (end exclusive) | - | - | - |
| `axis.link.v1.SubscriptionCursor` | `domain` | 1 | singular | `.axis.link.v1.Domain` | `-` |
| `axis.link.v1.SubscriptionCursor` | `revision` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.SubscriptionCursor` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.PresentationCursor` | `baseline_sequence` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.PresentationCursor` | `frame_sequence` | 2 | singular | `uint64` | `-` |
| `axis.link.v1.PresentationCursor` | `dimensions` | 3 | singular | `.axis.link.v1.Dimensions` | `-` |
| `axis.link.v1.PresentationCursor` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.QueuedEnvelope` | `priority` | 1 | singular | `.axis.link.v1.Priority` | `-` |
| `axis.link.v1.QueuedEnvelope` | `encoded_envelope` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.QueuedEnvelope` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.HandoffFd` | `fd_index` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.HandoffFd` | `kind` | 2 | singular | `.axis.link.v1.HandoffFdKind` | `-` |
| `axis.link.v1.HandoffFd` | `owner_id` | 3 | singular | `string` | `-` |
| `axis.link.v1.HandoffFd` | **reserved** | 4..16 (end exclusive) | - | - | - |
| `axis.link.v1.HandoffOwnershipRecord` | `format_version` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.HandoffOwnershipRecord` | `server_instance_id` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffOwnershipRecord` | `ownership_epoch` | 3 | singular | `uint64` | `-` |
| `axis.link.v1.HandoffOwnershipRecord` | `old_process_epoch` | 4 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffOwnershipRecord` | `new_process_epoch` | 5 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffOwnershipRecord` | `phase` | 6 | singular | `.axis.link.v1.HandoffPhase` | `-` |
| `axis.link.v1.HandoffOwnershipRecord` | `state_digest` | 7 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffOwnershipRecord` | `journal_sequence` | 8 | singular | `uint64` | `-` |
| `axis.link.v1.HandoffOwnershipRecord` | **reserved** | 9..32 (end exclusive) | - | - | - |
| `axis.link.v1.HandoffManifest` | `format_version` | 1 | singular | `uint32` | `-` |
| `axis.link.v1.HandoffManifest` | `server_instance_id` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffManifest` | `old_process_epoch` | 3 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffManifest` | `new_process_epoch` | 4 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffManifest` | `ownership_epoch` | 5 | singular | `uint64` | `-` |
| `axis.link.v1.HandoffManifest` | `attachments` | 6 | repeated | `.axis.link.v1.HandoffAttachmentState` | `-` |
| `axis.link.v1.HandoffManifest` | `transferable_nonces` | 7 | repeated | `.axis.link.v1.TransferableReconnectNonce` | `-` |
| `axis.link.v1.HandoffManifest` | `state_digest` | 8 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffManifest` | `fds` | 9 | repeated | `.axis.link.v1.HandoffFd` | `-` |
| `axis.link.v1.HandoffManifest` | `ownership_record` | 10 | singular | `.axis.link.v1.HandoffOwnershipRecord` | `-` |
| `axis.link.v1.HandoffManifest` | **reserved** | 11..32 (end exclusive) | - | - | - |
| `axis.link.v1.HandoffPrepare` | `manifest` | 1 | singular | `.axis.link.v1.HandoffManifest` | `-` |
| `axis.link.v1.HandoffPrepare` | `deadline_ms` | 2 | singular | `uint32` | `-` |
| `axis.link.v1.HandoffPrepare` | **reserved** | 3..16 (end exclusive) | - | - | - |
| `axis.link.v1.HandoffRestored` | `state_digest` | 1 | singular | `bytes` | `-` |
| `axis.link.v1.HandoffRestored` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.HandoffReady` | `ownership` | 1 | singular | `.axis.link.v1.HandoffOwnershipRecord` | `-` |
| `axis.link.v1.HandoffReady` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.HandoffCommit` | `ownership` | 1 | singular | `.axis.link.v1.HandoffOwnershipRecord` | `-` |
| `axis.link.v1.HandoffCommit` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.HandoffOwned` | `ownership` | 1 | singular | `.axis.link.v1.HandoffOwnershipRecord` | `-` |
| `axis.link.v1.HandoffOwned` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.HandoffAbort` | `error` | 1 | singular | `.axis.link.v1.Error` | `-` |
| `axis.link.v1.HandoffAbort` | **reserved** | 2..16 (end exclusive) | - | - | - |
| `axis.link.v1.ObservabilityEvent` | `timestamp_unix_millis` | 1 | singular | `uint64` | `-` |
| `axis.link.v1.ObservabilityEvent` | `attachment_id` | 2 | singular | `bytes` | `-` |
| `axis.link.v1.ObservabilityEvent` | `request_id` | 3 | optional | `uint64` | `_request_id` |
| `axis.link.v1.ObservabilityEvent` | `stream_id` | 4 | optional | `uint64` | `_stream_id` |
| `axis.link.v1.ObservabilityEvent` | `operation` | 5 | optional | `.axis.link.v1.OperationCode` | `_operation` |
| `axis.link.v1.ObservabilityEvent` | `outcome` | 6 | singular | `string` | `-` |
| `axis.link.v1.ObservabilityEvent` | `size_bytes` | 7 | singular | `uint64` | `-` |
| `axis.link.v1.ObservabilityEvent` | `duration_millis` | 8 | singular | `uint64` | `-` |
| `axis.link.v1.ObservabilityEvent` | `error_code` | 9 | optional | `.axis.link.v1.ErrorCode` | `_error_code` |
| `axis.link.v1.ObservabilityEvent` | **reserved** | 10..32 (end exclusive) | - | - | - |

## Closed enum table

| Enum | Symbol | Value |
|---|---|---:|
| `axis.link.v1.ApiRequestAgentStatus` | `API_REQUEST_AGENT_STATUS_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestAgentStatus` | `API_REQUEST_AGENT_STATUS_IDLE` | 1 |
| `axis.link.v1.ApiRequestAgentStatus` | `API_REQUEST_AGENT_STATUS_WORKING` | 2 |
| `axis.link.v1.ApiRequestAgentStatus` | `API_REQUEST_AGENT_STATUS_BLOCKED` | 3 |
| `axis.link.v1.ApiRequestAgentStatus` | `API_REQUEST_AGENT_STATUS_DONE` | 4 |
| `axis.link.v1.ApiRequestAgentStatus` | `API_REQUEST_AGENT_STATUS_UNKNOWN` | 5 |
| `axis.link.v1.ApiRequestAgentStatus` | **reserved** | 6..=255 |
| `axis.link.v1.ApiRequestAttentionSeverity` | `API_REQUEST_ATTENTION_SEVERITY_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestAttentionSeverity` | `API_REQUEST_ATTENTION_SEVERITY_INFO` | 1 |
| `axis.link.v1.ApiRequestAttentionSeverity` | `API_REQUEST_ATTENTION_SEVERITY_WARNING` | 2 |
| `axis.link.v1.ApiRequestAttentionSeverity` | `API_REQUEST_ATTENTION_SEVERITY_CRITICAL` | 3 |
| `axis.link.v1.ApiRequestAttentionSeverity` | **reserved** | 4..=255 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_PI` | 1 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_OMP` | 2 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_CLAUDE` | 3 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_CODEX` | 4 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_COPILOT` | 5 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_DEVIN` | 6 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_DROID` | 7 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_KIMI` | 8 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_OPENCODE` | 9 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_KILO` | 10 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_HERMES` | 11 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_QODERCLI` | 12 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_CURSOR` | 13 |
| `axis.link.v1.ApiRequestIntegrationTarget` | `API_REQUEST_INTEGRATION_TARGET_MASTRACODE` | 14 |
| `axis.link.v1.ApiRequestIntegrationTarget` | **reserved** | 15..=255 |
| `axis.link.v1.ApiRequestNotificationShowSound` | `API_REQUEST_NOTIFICATION_SHOW_SOUND_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestNotificationShowSound` | `API_REQUEST_NOTIFICATION_SHOW_SOUND_NONE` | 1 |
| `axis.link.v1.ApiRequestNotificationShowSound` | `API_REQUEST_NOTIFICATION_SHOW_SOUND_DONE` | 2 |
| `axis.link.v1.ApiRequestNotificationShowSound` | `API_REQUEST_NOTIFICATION_SHOW_SOUND_REQUEST` | 3 |
| `axis.link.v1.ApiRequestNotificationShowSound` | **reserved** | 4..=255 |
| `axis.link.v1.ApiRequestPaneAgentState` | `API_REQUEST_PANE_AGENT_STATE_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestPaneAgentState` | `API_REQUEST_PANE_AGENT_STATE_IDLE` | 1 |
| `axis.link.v1.ApiRequestPaneAgentState` | `API_REQUEST_PANE_AGENT_STATE_WORKING` | 2 |
| `axis.link.v1.ApiRequestPaneAgentState` | `API_REQUEST_PANE_AGENT_STATE_BLOCKED` | 3 |
| `axis.link.v1.ApiRequestPaneAgentState` | `API_REQUEST_PANE_AGENT_STATE_UNKNOWN` | 4 |
| `axis.link.v1.ApiRequestPaneAgentState` | **reserved** | 5..=255 |
| `axis.link.v1.ApiRequestPaneDirection` | `API_REQUEST_PANE_DIRECTION_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestPaneDirection` | `API_REQUEST_PANE_DIRECTION_LEFT` | 1 |
| `axis.link.v1.ApiRequestPaneDirection` | `API_REQUEST_PANE_DIRECTION_RIGHT` | 2 |
| `axis.link.v1.ApiRequestPaneDirection` | `API_REQUEST_PANE_DIRECTION_UP` | 3 |
| `axis.link.v1.ApiRequestPaneDirection` | `API_REQUEST_PANE_DIRECTION_DOWN` | 4 |
| `axis.link.v1.ApiRequestPaneDirection` | **reserved** | 5..=255 |
| `axis.link.v1.ApiRequestPaneZoomMode` | `API_REQUEST_PANE_ZOOM_MODE_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestPaneZoomMode` | `API_REQUEST_PANE_ZOOM_MODE_TOGGLE` | 1 |
| `axis.link.v1.ApiRequestPaneZoomMode` | `API_REQUEST_PANE_ZOOM_MODE_ON` | 2 |
| `axis.link.v1.ApiRequestPaneZoomMode` | `API_REQUEST_PANE_ZOOM_MODE_OFF` | 3 |
| `axis.link.v1.ApiRequestPaneZoomMode` | **reserved** | 4..=255 |
| `axis.link.v1.ApiRequestPluginPanePlacement` | `API_REQUEST_PLUGIN_PANE_PLACEMENT_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestPluginPanePlacement` | `API_REQUEST_PLUGIN_PANE_PLACEMENT_OVERLAY` | 1 |
| `axis.link.v1.ApiRequestPluginPanePlacement` | `API_REQUEST_PLUGIN_PANE_PLACEMENT_SPLIT` | 2 |
| `axis.link.v1.ApiRequestPluginPanePlacement` | `API_REQUEST_PLUGIN_PANE_PLACEMENT_TAB` | 3 |
| `axis.link.v1.ApiRequestPluginPanePlacement` | `API_REQUEST_PLUGIN_PANE_PLACEMENT_ZOOMED` | 4 |
| `axis.link.v1.ApiRequestPluginPanePlacement` | **reserved** | 5..=255 |
| `axis.link.v1.ApiRequestPluginSourceKind` | `API_REQUEST_PLUGIN_SOURCE_KIND_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestPluginSourceKind` | `API_REQUEST_PLUGIN_SOURCE_KIND_LOCAL` | 1 |
| `axis.link.v1.ApiRequestPluginSourceKind` | `API_REQUEST_PLUGIN_SOURCE_KIND_GITHUB` | 2 |
| `axis.link.v1.ApiRequestPluginSourceKind` | **reserved** | 3..=255 |
| `axis.link.v1.ApiRequestReadFormat` | `API_REQUEST_READ_FORMAT_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestReadFormat` | `API_REQUEST_READ_FORMAT_TEXT` | 1 |
| `axis.link.v1.ApiRequestReadFormat` | `API_REQUEST_READ_FORMAT_ANSI` | 2 |
| `axis.link.v1.ApiRequestReadFormat` | **reserved** | 3..=255 |
| `axis.link.v1.ApiRequestReadSource` | `API_REQUEST_READ_SOURCE_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestReadSource` | `API_REQUEST_READ_SOURCE_VISIBLE` | 1 |
| `axis.link.v1.ApiRequestReadSource` | `API_REQUEST_READ_SOURCE_RECENT` | 2 |
| `axis.link.v1.ApiRequestReadSource` | `API_REQUEST_READ_SOURCE_RECENT_UNWRAPPED` | 3 |
| `axis.link.v1.ApiRequestReadSource` | `API_REQUEST_READ_SOURCE_DETECTION` | 4 |
| `axis.link.v1.ApiRequestReadSource` | **reserved** | 5..=255 |
| `axis.link.v1.ApiRequestSplitDirection` | `API_REQUEST_SPLIT_DIRECTION_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestSplitDirection` | `API_REQUEST_SPLIT_DIRECTION_RIGHT` | 1 |
| `axis.link.v1.ApiRequestSplitDirection` | `API_REQUEST_SPLIT_DIRECTION_DOWN` | 2 |
| `axis.link.v1.ApiRequestSplitDirection` | **reserved** | 3..=255 |
| `axis.link.v1.ApiRequestToastAxisPosition` | `API_REQUEST_TOAST_AXIS_POSITION_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiRequestToastAxisPosition` | `API_REQUEST_TOAST_AXIS_POSITION_TOP_LEFT` | 1 |
| `axis.link.v1.ApiRequestToastAxisPosition` | `API_REQUEST_TOAST_AXIS_POSITION_TOP_RIGHT` | 2 |
| `axis.link.v1.ApiRequestToastAxisPosition` | `API_REQUEST_TOAST_AXIS_POSITION_BOTTOM_LEFT` | 3 |
| `axis.link.v1.ApiRequestToastAxisPosition` | `API_REQUEST_TOAST_AXIS_POSITION_BOTTOM_RIGHT` | 4 |
| `axis.link.v1.ApiRequestToastAxisPosition` | **reserved** | 5..=255 |
| `axis.link.v1.ApiResultAgentSessionRefKind` | `API_RESULT_AGENT_SESSION_REF_KIND_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultAgentSessionRefKind` | `API_RESULT_AGENT_SESSION_REF_KIND_ID` | 1 |
| `axis.link.v1.ApiResultAgentSessionRefKind` | `API_RESULT_AGENT_SESSION_REF_KIND_PATH` | 2 |
| `axis.link.v1.ApiResultAgentSessionRefKind` | **reserved** | 3..=255 |
| `axis.link.v1.ApiResultAgentStatus` | `API_RESULT_AGENT_STATUS_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultAgentStatus` | `API_RESULT_AGENT_STATUS_IDLE` | 1 |
| `axis.link.v1.ApiResultAgentStatus` | `API_RESULT_AGENT_STATUS_WORKING` | 2 |
| `axis.link.v1.ApiResultAgentStatus` | `API_RESULT_AGENT_STATUS_BLOCKED` | 3 |
| `axis.link.v1.ApiResultAgentStatus` | `API_RESULT_AGENT_STATUS_DONE` | 4 |
| `axis.link.v1.ApiResultAgentStatus` | `API_RESULT_AGENT_STATUS_UNKNOWN` | 5 |
| `axis.link.v1.ApiResultAgentStatus` | **reserved** | 6..=255 |
| `axis.link.v1.ApiResultAttentionSeverity` | `API_RESULT_ATTENTION_SEVERITY_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultAttentionSeverity` | `API_RESULT_ATTENTION_SEVERITY_INFO` | 1 |
| `axis.link.v1.ApiResultAttentionSeverity` | `API_RESULT_ATTENTION_SEVERITY_WARNING` | 2 |
| `axis.link.v1.ApiResultAttentionSeverity` | `API_RESULT_ATTENTION_SEVERITY_CRITICAL` | 3 |
| `axis.link.v1.ApiResultAttentionSeverity` | **reserved** | 4..=255 |
| `axis.link.v1.ApiResultClientWindowTitleReason` | `API_RESULT_CLIENT_WINDOW_TITLE_REASON_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultClientWindowTitleReason` | `API_RESULT_CLIENT_WINDOW_TITLE_REASON_SET` | 1 |
| `axis.link.v1.ApiResultClientWindowTitleReason` | `API_RESULT_CLIENT_WINDOW_TITLE_REASON_CLEARED` | 2 |
| `axis.link.v1.ApiResultClientWindowTitleReason` | `API_RESULT_CLIENT_WINDOW_TITLE_REASON_NO_FOREGROUND_CLIENT` | 3 |
| `axis.link.v1.ApiResultClientWindowTitleReason` | **reserved** | 4..=255 |
| `axis.link.v1.ApiResultConfigReloadStatus` | `API_RESULT_CONFIG_RELOAD_STATUS_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultConfigReloadStatus` | `API_RESULT_CONFIG_RELOAD_STATUS_APPLIED` | 1 |
| `axis.link.v1.ApiResultConfigReloadStatus` | `API_RESULT_CONFIG_RELOAD_STATUS_PARTIAL` | 2 |
| `axis.link.v1.ApiResultConfigReloadStatus` | `API_RESULT_CONFIG_RELOAD_STATUS_FAILED` | 3 |
| `axis.link.v1.ApiResultConfigReloadStatus` | **reserved** | 4..=255 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKSPACE_CREATED` | 1 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKSPACE_UPDATED` | 2 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKSPACE_CLOSED` | 3 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKSPACE_RENAMED` | 4 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKSPACE_MOVED` | 5 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKSPACE_FOCUSED` | 6 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKSPACE_RESOURCES_CHANGED` | 7 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKSPACE_PIN_CHANGED` | 8 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKSPACE_LIFECYCLE_CHANGED` | 9 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKTREE_CREATED` | 10 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKTREE_OPENED` | 11 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_WORKTREE_REMOVED` | 12 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_TAB_CREATED` | 13 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_TAB_CLOSED` | 14 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_TAB_RENAMED` | 15 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_TAB_MOVED` | 16 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_TAB_FOCUSED` | 17 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_PANE_CREATED` | 18 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_PANE_CLOSED` | 19 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_PANE_FOCUSED` | 20 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_PANE_MOVED` | 21 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_PANE_OUTPUT_CHANGED` | 22 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_PANE_EXITED` | 23 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_PANE_AGENT_DETECTED` | 24 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_PANE_AGENT_STATUS_CHANGED` | 25 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_PANE_TCP_LISTENERS_CHANGED` | 26 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_LAYOUT_UPDATED` | 27 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_ATTENTION_RAISED` | 28 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_ATTENTION_UPDATED` | 29 |
| `axis.link.v1.ApiResultEventKind` | `API_RESULT_EVENT_KIND_ATTENTION_CLEARED` | 30 |
| `axis.link.v1.ApiResultEventKind` | **reserved** | 31..=255 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_PI` | 1 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_OMP` | 2 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_CLAUDE` | 3 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_CODEX` | 4 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_COPILOT` | 5 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_DEVIN` | 6 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_DROID` | 7 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_KIMI` | 8 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_OPENCODE` | 9 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_KILO` | 10 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_HERMES` | 11 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_QODERCLI` | 12 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_CURSOR` | 13 |
| `axis.link.v1.ApiResultIntegrationTarget` | `API_RESULT_INTEGRATION_TARGET_MASTRACODE` | 14 |
| `axis.link.v1.ApiResultIntegrationTarget` | **reserved** | 15..=255 |
| `axis.link.v1.ApiResultLifecyclePhase` | `API_RESULT_LIFECYCLE_PHASE_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultLifecyclePhase` | `API_RESULT_LIFECYCLE_PHASE_ACTIVE` | 1 |
| `axis.link.v1.ApiResultLifecyclePhase` | `API_RESULT_LIFECYCLE_PHASE_IDLE` | 2 |
| `axis.link.v1.ApiResultLifecyclePhase` | `API_RESULT_LIFECYCLE_PHASE_WARNING` | 3 |
| `axis.link.v1.ApiResultLifecyclePhase` | `API_RESULT_LIFECYCLE_PHASE_ELIGIBLE` | 4 |
| `axis.link.v1.ApiResultLifecyclePhase` | `API_RESULT_LIFECYCLE_PHASE_COLLECTING` | 5 |
| `axis.link.v1.ApiResultLifecyclePhase` | `API_RESULT_LIFECYCLE_PHASE_STOPPED` | 6 |
| `axis.link.v1.ApiResultLifecyclePhase` | `API_RESULT_LIFECYCLE_PHASE_PRESERVED_ORPHAN` | 7 |
| `axis.link.v1.ApiResultLifecyclePhase` | **reserved** | 8..=255 |
| `axis.link.v1.ApiResultNotificationShowReason` | `API_RESULT_NOTIFICATION_SHOW_REASON_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultNotificationShowReason` | `API_RESULT_NOTIFICATION_SHOW_REASON_SHOWN` | 1 |
| `axis.link.v1.ApiResultNotificationShowReason` | `API_RESULT_NOTIFICATION_SHOW_REASON_DISABLED` | 2 |
| `axis.link.v1.ApiResultNotificationShowReason` | `API_RESULT_NOTIFICATION_SHOW_REASON_RATE_LIMITED` | 3 |
| `axis.link.v1.ApiResultNotificationShowReason` | `API_RESULT_NOTIFICATION_SHOW_REASON_NO_FOREGROUND_CLIENT` | 4 |
| `axis.link.v1.ApiResultNotificationShowReason` | `API_RESULT_NOTIFICATION_SHOW_REASON_BUSY` | 5 |
| `axis.link.v1.ApiResultNotificationShowReason` | **reserved** | 6..=255 |
| `axis.link.v1.ApiResultPaneDirection` | `API_RESULT_PANE_DIRECTION_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultPaneDirection` | `API_RESULT_PANE_DIRECTION_LEFT` | 1 |
| `axis.link.v1.ApiResultPaneDirection` | `API_RESULT_PANE_DIRECTION_RIGHT` | 2 |
| `axis.link.v1.ApiResultPaneDirection` | `API_RESULT_PANE_DIRECTION_UP` | 3 |
| `axis.link.v1.ApiResultPaneDirection` | `API_RESULT_PANE_DIRECTION_DOWN` | 4 |
| `axis.link.v1.ApiResultPaneDirection` | **reserved** | 5..=255 |
| `axis.link.v1.ApiResultPaneFocusDirectionReason` | `API_RESULT_PANE_FOCUS_DIRECTION_REASON_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultPaneFocusDirectionReason` | `API_RESULT_PANE_FOCUS_DIRECTION_REASON_NO_NEIGHBOR` | 1 |
| `axis.link.v1.ApiResultPaneFocusDirectionReason` | **reserved** | 2..=255 |
| `axis.link.v1.ApiResultPaneMoveReason` | `API_RESULT_PANE_MOVE_REASON_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultPaneMoveReason` | `API_RESULT_PANE_MOVE_REASON_SAME_TAB` | 1 |
| `axis.link.v1.ApiResultPaneMoveReason` | `API_RESULT_PANE_MOVE_REASON_ZOOMED_TAB` | 2 |
| `axis.link.v1.ApiResultPaneMoveReason` | **reserved** | 3..=255 |
| `axis.link.v1.ApiResultPaneResizeReason` | `API_RESULT_PANE_RESIZE_REASON_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultPaneResizeReason` | `API_RESULT_PANE_RESIZE_REASON_UNCHANGED` | 1 |
| `axis.link.v1.ApiResultPaneResizeReason` | **reserved** | 2..=255 |
| `axis.link.v1.ApiResultPaneSwapReason` | `API_RESULT_PANE_SWAP_REASON_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultPaneSwapReason` | `API_RESULT_PANE_SWAP_REASON_NO_NEIGHBOR` | 1 |
| `axis.link.v1.ApiResultPaneSwapReason` | `API_RESULT_PANE_SWAP_REASON_SAME_PANE` | 2 |
| `axis.link.v1.ApiResultPaneSwapReason` | `API_RESULT_PANE_SWAP_REASON_NOT_FOUND` | 3 |
| `axis.link.v1.ApiResultPaneSwapReason` | `API_RESULT_PANE_SWAP_REASON_CROSS_TAB` | 4 |
| `axis.link.v1.ApiResultPaneSwapReason` | **reserved** | 5..=255 |
| `axis.link.v1.ApiResultPaneZoomReason` | `API_RESULT_PANE_ZOOM_REASON_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultPaneZoomReason` | `API_RESULT_PANE_ZOOM_REASON_SINGLE_PANE` | 1 |
| `axis.link.v1.ApiResultPaneZoomReason` | `API_RESULT_PANE_ZOOM_REASON_ALREADY_ZOOMED` | 2 |
| `axis.link.v1.ApiResultPaneZoomReason` | `API_RESULT_PANE_ZOOM_REASON_ALREADY_UNZOOMED` | 3 |
| `axis.link.v1.ApiResultPaneZoomReason` | **reserved** | 4..=255 |
| `axis.link.v1.ApiResultPluginActionContext` | `API_RESULT_PLUGIN_ACTION_CONTEXT_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultPluginActionContext` | `API_RESULT_PLUGIN_ACTION_CONTEXT_GLOBAL` | 1 |
| `axis.link.v1.ApiResultPluginActionContext` | `API_RESULT_PLUGIN_ACTION_CONTEXT_WORKSPACE` | 2 |
| `axis.link.v1.ApiResultPluginActionContext` | `API_RESULT_PLUGIN_ACTION_CONTEXT_TAB` | 3 |
| `axis.link.v1.ApiResultPluginActionContext` | `API_RESULT_PLUGIN_ACTION_CONTEXT_PANE` | 4 |
| `axis.link.v1.ApiResultPluginActionContext` | `API_RESULT_PLUGIN_ACTION_CONTEXT_SELECTION` | 5 |
| `axis.link.v1.ApiResultPluginActionContext` | **reserved** | 6..=255 |
| `axis.link.v1.ApiResultPluginCommandStatus` | `API_RESULT_PLUGIN_COMMAND_STATUS_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultPluginCommandStatus` | `API_RESULT_PLUGIN_COMMAND_STATUS_RUNNING` | 1 |
| `axis.link.v1.ApiResultPluginCommandStatus` | `API_RESULT_PLUGIN_COMMAND_STATUS_SUCCEEDED` | 2 |
| `axis.link.v1.ApiResultPluginCommandStatus` | `API_RESULT_PLUGIN_COMMAND_STATUS_FAILED` | 3 |
| `axis.link.v1.ApiResultPluginCommandStatus` | **reserved** | 4..=255 |
| `axis.link.v1.ApiResultPluginPanePlacement` | `API_RESULT_PLUGIN_PANE_PLACEMENT_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultPluginPanePlacement` | `API_RESULT_PLUGIN_PANE_PLACEMENT_OVERLAY` | 1 |
| `axis.link.v1.ApiResultPluginPanePlacement` | `API_RESULT_PLUGIN_PANE_PLACEMENT_SPLIT` | 2 |
| `axis.link.v1.ApiResultPluginPanePlacement` | `API_RESULT_PLUGIN_PANE_PLACEMENT_TAB` | 3 |
| `axis.link.v1.ApiResultPluginPanePlacement` | `API_RESULT_PLUGIN_PANE_PLACEMENT_ZOOMED` | 4 |
| `axis.link.v1.ApiResultPluginPanePlacement` | **reserved** | 5..=255 |
| `axis.link.v1.ApiResultPluginPlatform` | `API_RESULT_PLUGIN_PLATFORM_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultPluginPlatform` | `API_RESULT_PLUGIN_PLATFORM_LINUX` | 1 |
| `axis.link.v1.ApiResultPluginPlatform` | `API_RESULT_PLUGIN_PLATFORM_MACOS` | 2 |
| `axis.link.v1.ApiResultPluginPlatform` | `API_RESULT_PLUGIN_PLATFORM_WINDOWS` | 3 |
| `axis.link.v1.ApiResultPluginPlatform` | **reserved** | 4..=255 |
| `axis.link.v1.ApiResultPluginSourceKind` | `API_RESULT_PLUGIN_SOURCE_KIND_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultPluginSourceKind` | `API_RESULT_PLUGIN_SOURCE_KIND_LOCAL` | 1 |
| `axis.link.v1.ApiResultPluginSourceKind` | `API_RESULT_PLUGIN_SOURCE_KIND_GITHUB` | 2 |
| `axis.link.v1.ApiResultPluginSourceKind` | **reserved** | 3..=255 |
| `axis.link.v1.ApiResultReadFormat` | `API_RESULT_READ_FORMAT_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultReadFormat` | `API_RESULT_READ_FORMAT_TEXT` | 1 |
| `axis.link.v1.ApiResultReadFormat` | `API_RESULT_READ_FORMAT_ANSI` | 2 |
| `axis.link.v1.ApiResultReadFormat` | **reserved** | 3..=255 |
| `axis.link.v1.ApiResultReadSource` | `API_RESULT_READ_SOURCE_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultReadSource` | `API_RESULT_READ_SOURCE_VISIBLE` | 1 |
| `axis.link.v1.ApiResultReadSource` | `API_RESULT_READ_SOURCE_RECENT` | 2 |
| `axis.link.v1.ApiResultReadSource` | `API_RESULT_READ_SOURCE_RECENT_UNWRAPPED` | 3 |
| `axis.link.v1.ApiResultReadSource` | `API_RESULT_READ_SOURCE_DETECTION` | 4 |
| `axis.link.v1.ApiResultReadSource` | **reserved** | 5..=255 |
| `axis.link.v1.ApiResultSplitDirection` | `API_RESULT_SPLIT_DIRECTION_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultSplitDirection` | `API_RESULT_SPLIT_DIRECTION_RIGHT` | 1 |
| `axis.link.v1.ApiResultSplitDirection` | `API_RESULT_SPLIT_DIRECTION_DOWN` | 2 |
| `axis.link.v1.ApiResultSplitDirection` | **reserved** | 3..=255 |
| `axis.link.v1.ApiResultTcpListenerBind` | `API_RESULT_TCP_LISTENER_BIND_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultTcpListenerBind` | `API_RESULT_TCP_LISTENER_BIND_LOOPBACK` | 1 |
| `axis.link.v1.ApiResultTcpListenerBind` | `API_RESULT_TCP_LISTENER_BIND_WILDCARD` | 2 |
| `axis.link.v1.ApiResultTcpListenerBind` | `API_RESULT_TCP_LISTENER_BIND_OTHER` | 3 |
| `axis.link.v1.ApiResultTcpListenerBind` | **reserved** | 4..=255 |
| `axis.link.v1.ApiResultTcpListenerFamily` | `API_RESULT_TCP_LISTENER_FAMILY_UNSPECIFIED` | 0 |
| `axis.link.v1.ApiResultTcpListenerFamily` | `API_RESULT_TCP_LISTENER_FAMILY_IPV4` | 1 |
| `axis.link.v1.ApiResultTcpListenerFamily` | `API_RESULT_TCP_LISTENER_FAMILY_IPV6` | 2 |
| `axis.link.v1.ApiResultTcpListenerFamily` | **reserved** | 3..=255 |
| `axis.link.v1.Priority` | `PRIORITY_UNSPECIFIED` | 0 |
| `axis.link.v1.Priority` | `PRIORITY_CONTROL` | 1 |
| `axis.link.v1.Priority` | `PRIORITY_RESPONSE_STATE` | 2 |
| `axis.link.v1.Priority` | `PRIORITY_STREAM` | 3 |
| `axis.link.v1.Priority` | `PRIORITY_PRESENTATION` | 4 |
| `axis.link.v1.Priority` | **reserved** | 5..=31 |
| `axis.link.v1.Role` | `ROLE_UNSPECIFIED` | 0 |
| `axis.link.v1.Role` | `ROLE_FULL_APP` | 1 |
| `axis.link.v1.Role` | `ROLE_TERMINAL_CONTROL` | 2 |
| `axis.link.v1.Role` | `ROLE_TERMINAL_OBSERVE` | 3 |
| `axis.link.v1.Role` | `ROLE_AUTOMATION` | 4 |
| `axis.link.v1.Role` | **reserved** | 5..=31 |
| `axis.link.v1.Capability` | `CAPABILITY_UNSPECIFIED` | 0 |
| `axis.link.v1.Capability` | `CAPABILITY_TERMINAL_READ` | 1 |
| `axis.link.v1.Capability` | `CAPABILITY_TERMINAL_INPUT` | 2 |
| `axis.link.v1.Capability` | `CAPABILITY_RUNTIME_QUERY` | 3 |
| `axis.link.v1.Capability` | `CAPABILITY_RUNTIME_MUTATE` | 4 |
| `axis.link.v1.Capability` | `CAPABILITY_STATE_SUBSCRIBE` | 5 |
| `axis.link.v1.Capability` | `CAPABILITY_PORT_MAP_LOOPBACK` | 6 |
| `axis.link.v1.Capability` | `CAPABILITY_CLIPBOARD_READ_TEXT` | 7 |
| `axis.link.v1.Capability` | `CAPABILITY_CLIPBOARD_READ_MEDIA` | 8 |
| `axis.link.v1.Capability` | `CAPABILITY_CLIPBOARD_WRITE_TEXT` | 9 |
| `axis.link.v1.Capability` | `CAPABILITY_CLIPBOARD_WRITE_MEDIA` | 10 |
| `axis.link.v1.Capability` | `CAPABILITY_BROWSER_OPEN` | 11 |
| `axis.link.v1.Capability` | `CAPABILITY_ARTIFACT_RECEIVE` | 12 |
| `axis.link.v1.Capability` | `CAPABILITY_UPDATE_STAGE` | 13 |
| `axis.link.v1.Capability` | `CAPABILITY_UPDATE_ACTIVATE_REQUEST` | 14 |
| `axis.link.v1.Capability` | `CAPABILITY_SESSION_MANAGE` | 15 |
| `axis.link.v1.Capability` | `CAPABILITY_CLIENT_CONTROL_PLANE` | 64 |
| `axis.link.v1.Capability` | **reserved** | 16..=63 |
| `axis.link.v1.AttachmentState` | `ATTACHMENT_STATE_UNSPECIFIED` | 0 |
| `axis.link.v1.AttachmentState` | `ATTACHMENT_STATE_NEW` | 1 |
| `axis.link.v1.AttachmentState` | `ATTACHMENT_STATE_NEGOTIATING` | 2 |
| `axis.link.v1.AttachmentState` | `ATTACHMENT_STATE_PROVISIONAL` | 3 |
| `axis.link.v1.AttachmentState` | `ATTACHMENT_STATE_ACTIVE` | 4 |
| `axis.link.v1.AttachmentState` | `ATTACHMENT_STATE_DRAINING` | 5 |
| `axis.link.v1.AttachmentState` | `ATTACHMENT_STATE_CLOSED` | 6 |
| `axis.link.v1.AttachmentState` | **reserved** | 7..=31 |
| `axis.link.v1.PresentationEncoding` | `PRESENTATION_ENCODING_UNSPECIFIED` | 0 |
| `axis.link.v1.PresentationEncoding` | `PRESENTATION_ENCODING_SEMANTIC_CELLS` | 1 |
| `axis.link.v1.PresentationEncoding` | `PRESENTATION_ENCODING_ANSI_BYTES` | 2 |
| `axis.link.v1.PresentationEncoding` | **reserved** | 3..=15 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_UNSPECIFIED` | 0 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_CANCELLED` | 1 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_INVALID_ARGUMENT` | 2 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_DEADLINE_EXCEEDED` | 3 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_NOT_FOUND` | 4 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_ALREADY_EXISTS` | 5 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_PERMISSION_DENIED` | 6 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_RESOURCE_EXHAUSTED` | 7 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_CONFLICT` | 8 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_BUSY` | 9 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_UNSUPPORTED_MESSAGE` | 10 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_UNSUPPORTED_OPERATION` | 11 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_FAILED_PRECONDITION` | 12 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_INTEGRITY_FAILED` | 13 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_WRONG_TARGET` | 14 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_ROLLBACK_REJECTED` | 15 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_SLOW_CONSUMER` | 16 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_INTERNAL` | 17 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_UNAVAILABLE` | 18 |
| `axis.link.v1.ErrorCode` | `ERROR_CODE_PROTOCOL_VIOLATION` | 19 |
| `axis.link.v1.ErrorCode` | **reserved** | 20..=63 |
| `axis.link.v1.CloseReason` | `CLOSE_REASON_UNSPECIFIED` | 0 |
| `axis.link.v1.CloseReason` | `CLOSE_REASON_NORMAL` | 1 |
| `axis.link.v1.CloseReason` | `CLOSE_REASON_PROTOCOL_VIOLATION` | 2 |
| `axis.link.v1.CloseReason` | `CLOSE_REASON_UNSUPPORTED_VERSION` | 3 |
| `axis.link.v1.CloseReason` | `CLOSE_REASON_AUTHENTICATION_FAILED` | 4 |
| `axis.link.v1.CloseReason` | `CLOSE_REASON_RECONNECT_REJECTED` | 5 |
| `axis.link.v1.CloseReason` | `CLOSE_REASON_SLOW_CONSUMER` | 6 |
| `axis.link.v1.CloseReason` | `CLOSE_REASON_IDLE_TIMEOUT` | 7 |
| `axis.link.v1.CloseReason` | `CLOSE_REASON_SERVER_SHUTDOWN` | 8 |
| `axis.link.v1.CloseReason` | `CLOSE_REASON_SERVER_REPLACED` | 9 |
| `axis.link.v1.CloseReason` | `CLOSE_REASON_RESOURCE_EXHAUSTED` | 10 |
| `axis.link.v1.CloseReason` | **reserved** | 11..=31 |
| `axis.link.v1.Domain` | `DOMAIN_UNSPECIFIED` | 0 |
| `axis.link.v1.Domain` | `DOMAIN_SESSION` | 1 |
| `axis.link.v1.Domain` | `DOMAIN_WORKSPACES` | 2 |
| `axis.link.v1.Domain` | `DOMAIN_TABS` | 3 |
| `axis.link.v1.Domain` | `DOMAIN_PANES` | 4 |
| `axis.link.v1.Domain` | `DOMAIN_TERMINALS` | 5 |
| `axis.link.v1.Domain` | `DOMAIN_PROCESSES` | 6 |
| `axis.link.v1.Domain` | `DOMAIN_RESOURCES` | 7 |
| `axis.link.v1.Domain` | `DOMAIN_LIFECYCLE` | 8 |
| `axis.link.v1.Domain` | `DOMAIN_ATTENTION` | 9 |
| `axis.link.v1.Domain` | `DOMAIN_PEER_CATALOG` | 10 |
| `axis.link.v1.Domain` | `DOMAIN_UPDATE_STATUS` | 11 |
| `axis.link.v1.Domain` | `DOMAIN_PORT_CATALOG` | 12 |
| `axis.link.v1.Domain` | `DOMAIN_INTEGRATIONS` | 13 |
| `axis.link.v1.Domain` | `DOMAIN_PLUGINS` | 14 |
| `axis.link.v1.Domain` | `DOMAIN_AGENTS` | 15 |
| `axis.link.v1.Domain` | `DOMAIN_PRESENTATION_EFFECTS` | 16 |
| `axis.link.v1.Domain` | **reserved** | 17..=63 |
| `axis.link.v1.StreamDirection` | `STREAM_DIRECTION_UNSPECIFIED` | 0 |
| `axis.link.v1.StreamDirection` | `STREAM_DIRECTION_BIDIRECTIONAL` | 1 |
| `axis.link.v1.StreamDirection` | `STREAM_DIRECTION_CLIENT_TO_SERVER` | 2 |
| `axis.link.v1.StreamDirection` | `STREAM_DIRECTION_SERVER_TO_CLIENT` | 3 |
| `axis.link.v1.StreamDirection` | **reserved** | 4..=15 |
| `axis.link.v1.StreamState` | `STREAM_STATE_UNSPECIFIED` | 0 |
| `axis.link.v1.StreamState` | `STREAM_STATE_OPENING` | 1 |
| `axis.link.v1.StreamState` | `STREAM_STATE_OPEN` | 2 |
| `axis.link.v1.StreamState` | `STREAM_STATE_LOCAL_HALF_CLOSED` | 3 |
| `axis.link.v1.StreamState` | `STREAM_STATE_REMOTE_HALF_CLOSED` | 4 |
| `axis.link.v1.StreamState` | `STREAM_STATE_FINISHING` | 5 |
| `axis.link.v1.StreamState` | `STREAM_STATE_COMPLETE` | 6 |
| `axis.link.v1.StreamState` | `STREAM_STATE_ABORTED` | 7 |
| `axis.link.v1.StreamState` | **reserved** | 8..=31 |
| `axis.link.v1.HalfCloseDirection` | `HALF_CLOSE_DIRECTION_UNSPECIFIED` | 0 |
| `axis.link.v1.HalfCloseDirection` | `HALF_CLOSE_DIRECTION_SENDER_TO_RECEIVER` | 1 |
| `axis.link.v1.HalfCloseDirection` | `HALF_CLOSE_DIRECTION_RECEIVER_TO_SENDER` | 2 |
| `axis.link.v1.HalfCloseDirection` | **reserved** | 3..=15 |
| `axis.link.v1.BindScope` | `BIND_SCOPE_UNSPECIFIED` | 0 |
| `axis.link.v1.BindScope` | `BIND_SCOPE_LOOPBACK` | 1 |
| `axis.link.v1.BindScope` | `BIND_SCOPE_WILDCARD` | 2 |
| `axis.link.v1.BindScope` | `BIND_SCOPE_INTERFACE` | 3 |
| `axis.link.v1.BindScope` | **reserved** | 4..=15 |
| `axis.link.v1.IpFamily` | `IP_FAMILY_UNSPECIFIED` | 0 |
| `axis.link.v1.IpFamily` | `IP_FAMILY_V4` | 1 |
| `axis.link.v1.IpFamily` | `IP_FAMILY_V6` | 2 |
| `axis.link.v1.IpFamily` | **reserved** | 3..=15 |
| `axis.link.v1.TransportProtocol` | `TRANSPORT_PROTOCOL_UNSPECIFIED` | 0 |
| `axis.link.v1.TransportProtocol` | `TRANSPORT_PROTOCOL_TCP` | 1 |
| `axis.link.v1.TransportProtocol` | **reserved** | 2..=15 |
| `axis.link.v1.UpdatePhase` | `UPDATE_PHASE_UNSPECIFIED` | 0 |
| `axis.link.v1.UpdatePhase` | `UPDATE_PHASE_IDLE` | 1 |
| `axis.link.v1.UpdatePhase` | `UPDATE_PHASE_PREPARE` | 2 |
| `axis.link.v1.UpdatePhase` | `UPDATE_PHASE_VERIFY` | 3 |
| `axis.link.v1.UpdatePhase` | `UPDATE_PHASE_READY` | 4 |
| `axis.link.v1.UpdatePhase` | `UPDATE_PHASE_COMMIT` | 5 |
| `axis.link.v1.UpdatePhase` | `UPDATE_PHASE_OWNED` | 6 |
| `axis.link.v1.UpdatePhase` | `UPDATE_PHASE_ROLLBACK` | 7 |
| `axis.link.v1.UpdatePhase` | `UPDATE_PHASE_FAILED` | 8 |
| `axis.link.v1.UpdatePhase` | **reserved** | 9..=31 |
| `axis.link.v1.HandoffPhase` | `HANDOFF_PHASE_UNSPECIFIED` | 0 |
| `axis.link.v1.HandoffPhase` | `HANDOFF_PHASE_PREPARE` | 1 |
| `axis.link.v1.HandoffPhase` | `HANDOFF_PHASE_RESTORED` | 2 |
| `axis.link.v1.HandoffPhase` | `HANDOFF_PHASE_READY` | 3 |
| `axis.link.v1.HandoffPhase` | `HANDOFF_PHASE_COMMIT` | 4 |
| `axis.link.v1.HandoffPhase` | `HANDOFF_PHASE_OWNED` | 5 |
| `axis.link.v1.HandoffPhase` | `HANDOFF_PHASE_ABORTED` | 6 |
| `axis.link.v1.HandoffPhase` | **reserved** | 7..=31 |
| `axis.link.v1.PrincipalKind` | `PRINCIPAL_KIND_UNSPECIFIED` | 0 |
| `axis.link.v1.PrincipalKind` | `PRINCIPAL_KIND_UNIX_UID` | 1 |
| `axis.link.v1.PrincipalKind` | `PRINCIPAL_KIND_WINDOWS_SID` | 2 |
| `axis.link.v1.PrincipalKind` | **reserved** | 3..=15 |
| `axis.link.v1.TargetOs` | `TARGET_OS_UNSPECIFIED` | 0 |
| `axis.link.v1.TargetOs` | `TARGET_OS_LINUX` | 1 |
| `axis.link.v1.TargetOs` | `TARGET_OS_MACOS` | 2 |
| `axis.link.v1.TargetOs` | `TARGET_OS_WINDOWS` | 3 |
| `axis.link.v1.TargetOs` | **reserved** | 4..=15 |
| `axis.link.v1.TargetArch` | `TARGET_ARCH_UNSPECIFIED` | 0 |
| `axis.link.v1.TargetArch` | `TARGET_ARCH_X86_64` | 1 |
| `axis.link.v1.TargetArch` | `TARGET_ARCH_AARCH64` | 2 |
| `axis.link.v1.TargetArch` | **reserved** | 3..=15 |
| `axis.link.v1.UpdateChannel` | `UPDATE_CHANNEL_UNSPECIFIED` | 0 |
| `axis.link.v1.UpdateChannel` | `UPDATE_CHANNEL_STABLE` | 1 |
| `axis.link.v1.UpdateChannel` | `UPDATE_CHANNEL_PREVIEW` | 2 |
| `axis.link.v1.UpdateChannel` | **reserved** | 3..=15 |
| `axis.link.v1.ConfigReloadStatus` | `CONFIG_RELOAD_STATUS_UNSPECIFIED` | 0 |
| `axis.link.v1.ConfigReloadStatus` | `CONFIG_RELOAD_STATUS_APPLIED` | 1 |
| `axis.link.v1.ConfigReloadStatus` | `CONFIG_RELOAD_STATUS_PARTIAL` | 2 |
| `axis.link.v1.ConfigReloadStatus` | `CONFIG_RELOAD_STATUS_FAILED` | 3 |
| `axis.link.v1.ConfigReloadStatus` | **reserved** | 4..=15 |
| `axis.link.v1.UpdateJournalEvent` | `UPDATE_JOURNAL_EVENT_UNSPECIFIED` | 0 |
| `axis.link.v1.UpdateJournalEvent` | `UPDATE_JOURNAL_EVENT_PREPARE` | 1 |
| `axis.link.v1.UpdateJournalEvent` | `UPDATE_JOURNAL_EVENT_VERIFIED` | 2 |
| `axis.link.v1.UpdateJournalEvent` | `UPDATE_JOURNAL_EVENT_READY` | 3 |
| `axis.link.v1.UpdateJournalEvent` | `UPDATE_JOURNAL_EVENT_COMMIT` | 4 |
| `axis.link.v1.UpdateJournalEvent` | `UPDATE_JOURNAL_EVENT_OWNED` | 5 |
| `axis.link.v1.UpdateJournalEvent` | `UPDATE_JOURNAL_EVENT_ROLLBACK_BEGIN` | 6 |
| `axis.link.v1.UpdateJournalEvent` | `UPDATE_JOURNAL_EVENT_ROLLBACK_OWNED` | 7 |
| `axis.link.v1.UpdateJournalEvent` | `UPDATE_JOURNAL_EVENT_FAILED` | 8 |
| `axis.link.v1.UpdateJournalEvent` | **reserved** | 9..=31 |
| `axis.link.v1.OperationCode` | `OPERATION_UNSPECIFIED` | 0 |
| `axis.link.v1.OperationCode` | `OPERATION_AGENT_EXPLAIN` | 1 |
| `axis.link.v1.OperationCode` | `OPERATION_AGENT_FOCUS` | 2 |
| `axis.link.v1.OperationCode` | `OPERATION_AGENT_GET` | 3 |
| `axis.link.v1.OperationCode` | `OPERATION_AGENT_LIST` | 4 |
| `axis.link.v1.OperationCode` | `OPERATION_AGENT_READ` | 5 |
| `axis.link.v1.OperationCode` | `OPERATION_AGENT_RENAME` | 6 |
| `axis.link.v1.OperationCode` | `OPERATION_AGENT_SEND` | 7 |
| `axis.link.v1.OperationCode` | `OPERATION_AGENT_START` | 8 |
| `axis.link.v1.OperationCode` | `OPERATION_ATTENTION_CLEAR` | 9 |
| `axis.link.v1.OperationCode` | `OPERATION_ATTENTION_LIST` | 10 |
| `axis.link.v1.OperationCode` | `OPERATION_ATTENTION_RAISE` | 11 |
| `axis.link.v1.OperationCode` | `OPERATION_BROWSER_OPEN` | 12 |
| `axis.link.v1.OperationCode` | `OPERATION_CLIENT_WINDOW_TITLE_CLEAR` | 13 |
| `axis.link.v1.OperationCode` | `OPERATION_CLIENT_WINDOW_TITLE_SET` | 14 |
| `axis.link.v1.OperationCode` | `OPERATION_EVENTS_SUBSCRIBE` | 15 |
| `axis.link.v1.OperationCode` | `OPERATION_EVENTS_WAIT` | 16 |
| `axis.link.v1.OperationCode` | `OPERATION_INTEGRATION_INSTALL` | 17 |
| `axis.link.v1.OperationCode` | `OPERATION_INTEGRATION_UNINSTALL` | 18 |
| `axis.link.v1.OperationCode` | `OPERATION_LAYOUT_APPLY` | 19 |
| `axis.link.v1.OperationCode` | `OPERATION_LAYOUT_EXPORT` | 20 |
| `axis.link.v1.OperationCode` | `OPERATION_LAYOUT_SET_SPLIT_RATIO` | 21 |
| `axis.link.v1.OperationCode` | `OPERATION_NOTIFICATION_SHOW` | 22 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_CLEAR_AGENT_AUTHORITY` | 23 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_CLOSE` | 24 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_CURRENT` | 25 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_EDGES` | 26 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_FOCUS` | 27 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_FOCUS_DIRECTION` | 28 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_GET` | 29 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_LAYOUT` | 30 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_LIST` | 31 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_MOVE` | 32 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_NEIGHBOR` | 33 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_PROCESS_INFO` | 34 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_READ` | 35 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_RELEASE_AGENT` | 36 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_RENAME` | 37 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_REPORT_AGENT` | 38 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_REPORT_AGENT_SESSION` | 39 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_REPORT_METADATA` | 40 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_RESIZE` | 41 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_SEND_INPUT` | 42 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_SEND_KEYS` | 43 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_SEND_TEXT` | 44 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_SPLIT` | 45 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_SWAP` | 46 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_TCP_LISTENER_RESOLVE` | 47 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_TCP_LISTENERS` | 48 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_WAIT_FOR_OUTPUT` | 49 |
| `axis.link.v1.OperationCode` | `OPERATION_PANE_ZOOM` | 50 |
| `axis.link.v1.OperationCode` | `OPERATION_PING` | 51 |
| `axis.link.v1.OperationCode` | `OPERATION_PLUGIN_ACTION_INVOKE` | 52 |
| `axis.link.v1.OperationCode` | `OPERATION_PLUGIN_ACTION_LIST` | 53 |
| `axis.link.v1.OperationCode` | `OPERATION_PLUGIN_DISABLE` | 54 |
| `axis.link.v1.OperationCode` | `OPERATION_PLUGIN_ENABLE` | 55 |
| `axis.link.v1.OperationCode` | `OPERATION_PLUGIN_LINK` | 56 |
| `axis.link.v1.OperationCode` | `OPERATION_PLUGIN_LIST` | 57 |
| `axis.link.v1.OperationCode` | `OPERATION_PLUGIN_LOG_LIST` | 58 |
| `axis.link.v1.OperationCode` | `OPERATION_PLUGIN_PANE_CLOSE` | 59 |
| `axis.link.v1.OperationCode` | `OPERATION_PLUGIN_PANE_FOCUS` | 60 |
| `axis.link.v1.OperationCode` | `OPERATION_PLUGIN_PANE_OPEN` | 61 |
| `axis.link.v1.OperationCode` | `OPERATION_PLUGIN_UNLINK` | 62 |
| `axis.link.v1.OperationCode` | `OPERATION_SERVER_AGENT_MANIFESTS` | 63 |
| `axis.link.v1.OperationCode` | `OPERATION_SERVER_LIVE_HANDOFF` | 64 |
| `axis.link.v1.OperationCode` | `OPERATION_SERVER_RELOAD_AGENT_MANIFESTS` | 65 |
| `axis.link.v1.OperationCode` | `OPERATION_SERVER_RELOAD_CONFIG` | 66 |
| `axis.link.v1.OperationCode` | `OPERATION_SERVER_STOP` | 67 |
| `axis.link.v1.OperationCode` | `OPERATION_SESSION_SNAPSHOT` | 68 |
| `axis.link.v1.OperationCode` | `OPERATION_TAB_CLOSE` | 69 |
| `axis.link.v1.OperationCode` | `OPERATION_TAB_CREATE` | 70 |
| `axis.link.v1.OperationCode` | `OPERATION_TAB_FOCUS` | 71 |
| `axis.link.v1.OperationCode` | `OPERATION_TAB_GET` | 72 |
| `axis.link.v1.OperationCode` | `OPERATION_TAB_LIST` | 73 |
| `axis.link.v1.OperationCode` | `OPERATION_TAB_MOVE` | 74 |
| `axis.link.v1.OperationCode` | `OPERATION_TAB_RENAME` | 75 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_CANDIDATES` | 76 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_CLOSE` | 77 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_COLLECT` | 78 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_CREATE` | 79 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_EXTEND` | 80 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_FOCUS` | 81 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_GET` | 82 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_LIST` | 83 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_MOVE` | 84 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_PIN` | 85 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_RENAME` | 86 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_RESOURCES` | 87 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_STOP` | 88 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKSPACE_UNPIN` | 89 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKTREE_CREATE` | 90 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKTREE_LIST` | 91 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKTREE_OPEN` | 92 |
| `axis.link.v1.OperationCode` | `OPERATION_WORKTREE_REMOVE` | 93 |
| `axis.link.v1.OperationCode` | `OPERATION_PORT_PUBLISH` | 100 |
| `axis.link.v1.OperationCode` | `OPERATION_PORT_UNPUBLISH` | 101 |
| `axis.link.v1.OperationCode` | `OPERATION_PORT_LIST` | 102 |
| `axis.link.v1.OperationCode` | `OPERATION_PORT_MAPPINGS` | 103 |
| `axis.link.v1.OperationCode` | `OPERATION_CLIPBOARD_READ_TEXT` | 104 |
| `axis.link.v1.OperationCode` | `OPERATION_CLIPBOARD_READ_MEDIA` | 105 |
| `axis.link.v1.OperationCode` | `OPERATION_CLIPBOARD_WRITE_TEXT` | 106 |
| `axis.link.v1.OperationCode` | `OPERATION_CLIPBOARD_WRITE_MEDIA` | 107 |
| `axis.link.v1.OperationCode` | `OPERATION_CLIPBOARD_CONTENT_REQUEST_TEXT` | 108 |
| `axis.link.v1.OperationCode` | `OPERATION_CLIPBOARD_CONTENT_REQUEST_MEDIA` | 109 |
| `axis.link.v1.OperationCode` | `OPERATION_UPDATE_STAGE` | 110 |
| `axis.link.v1.OperationCode` | `OPERATION_UPDATE_ACTIVATE_REQUEST` | 111 |
| `axis.link.v1.OperationCode` | `OPERATION_SESSION_CREATE` | 120 |
| `axis.link.v1.OperationCode` | `OPERATION_SESSION_DELETE` | 122 |
| `axis.link.v1.OperationCode` | `OPERATION_SESSION_RESET` | 124 |
| `axis.link.v1.OperationCode` | `OPERATION_SESSION_START` | 125 |
| `axis.link.v1.OperationCode` | `OPERATION_SESSION_STOP` | 126 |
| `axis.link.v1.OperationCode` | `OPERATION_LINK_PEERS` | 130 |
| `axis.link.v1.OperationCode` | `OPERATION_LINK_INSPECT` | 131 |
| `axis.link.v1.OperationCode` | `OPERATION_LINK_CAPABILITIES` | 132 |
| `axis.link.v1.OperationCode` | `OPERATION_LINK_DOMAINS` | 133 |
| `axis.link.v1.OperationCode` | `OPERATION_LINK_STREAMS` | 134 |
| `axis.link.v1.OperationCode` | `OPERATION_LINK_EVENTS` | 135 |
| `axis.link.v1.OperationCode` | `OPERATION_LINK_DOCTOR` | 136 |
| `axis.link.v1.OperationCode` | `OPERATION_SESSION_LIST` | 137 |
| `axis.link.v1.OperationCode` | `OPERATION_SESSION_CATALOG` | 138 |
| `axis.link.v1.OperationCode` | `OPERATION_SESSION_INSPECT` | 139 |
| `axis.link.v1.OperationCode` | **reserved** | 94..=99 |
| `axis.link.v1.OperationCode` | **reserved** | 112..=119 |
| `axis.link.v1.OperationCode` | **reserved** | 121..=121 |
| `axis.link.v1.OperationCode` | **reserved** | 123..=123 |
| `axis.link.v1.OperationCode` | **reserved** | 127..=129 |
| `axis.link.v1.OperationCode` | **reserved** | 140..=255 |
| `axis.link.v1.Direction` | `DIRECTION_UNSPECIFIED` | 0 |
| `axis.link.v1.Direction` | `DIRECTION_LEFT` | 1 |
| `axis.link.v1.Direction` | `DIRECTION_RIGHT` | 2 |
| `axis.link.v1.Direction` | `DIRECTION_UP` | 3 |
| `axis.link.v1.Direction` | `DIRECTION_DOWN` | 4 |
| `axis.link.v1.Direction` | **reserved** | 5..=15 |
| `axis.link.v1.ClipboardMediaClass` | `CLIPBOARD_MEDIA_CLASS_UNSPECIFIED` | 0 |
| `axis.link.v1.ClipboardMediaClass` | `CLIPBOARD_MEDIA_CLASS_TEXT` | 1 |
| `axis.link.v1.ClipboardMediaClass` | `CLIPBOARD_MEDIA_CLASS_IMAGE` | 2 |
| `axis.link.v1.ClipboardMediaClass` | **reserved** | 3..=15 |
| `axis.link.v1.ResultCode` | `RESULT_UNSPECIFIED` | 0 |
| `axis.link.v1.ResultCode` | `RESULT_AGENT_EXPLAIN` | 1 |
| `axis.link.v1.ResultCode` | `RESULT_AGENT_INFO` | 2 |
| `axis.link.v1.ResultCode` | `RESULT_AGENT_LIST` | 3 |
| `axis.link.v1.ResultCode` | `RESULT_AGENT_MANIFEST_RELOAD` | 4 |
| `axis.link.v1.ResultCode` | `RESULT_AGENT_MANIFEST_STATUS` | 5 |
| `axis.link.v1.ResultCode` | `RESULT_AGENT_STARTED` | 6 |
| `axis.link.v1.ResultCode` | `RESULT_ATTENTION_CLEARED` | 7 |
| `axis.link.v1.ResultCode` | `RESULT_ATTENTION_LIST` | 8 |
| `axis.link.v1.ResultCode` | `RESULT_ATTENTION_RAISED` | 9 |
| `axis.link.v1.ResultCode` | `RESULT_CLIENT_WINDOW_TITLE` | 10 |
| `axis.link.v1.ResultCode` | `RESULT_CONFIG_RELOAD` | 11 |
| `axis.link.v1.ResultCode` | `RESULT_INTEGRATION_INSTALL` | 12 |
| `axis.link.v1.ResultCode` | `RESULT_INTEGRATION_UNINSTALL` | 13 |
| `axis.link.v1.ResultCode` | `RESULT_LAYOUT_APPLY` | 14 |
| `axis.link.v1.ResultCode` | `RESULT_LAYOUT_EXPORT` | 15 |
| `axis.link.v1.ResultCode` | `RESULT_LAYOUT_SPLIT_RATIO_SET` | 16 |
| `axis.link.v1.ResultCode` | `RESULT_NOTIFICATION_SHOW` | 17 |
| `axis.link.v1.ResultCode` | `RESULT_OK` | 18 |
| `axis.link.v1.ResultCode` | `RESULT_OUTPUT_MATCHED` | 19 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_CURRENT` | 20 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_EDGES` | 21 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_FOCUS_DIRECTION` | 22 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_INFO` | 23 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_LAYOUT` | 24 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_LIST` | 25 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_MOVE` | 26 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_NEIGHBOR` | 27 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_PROCESS_INFO` | 28 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_READ` | 29 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_RESIZE` | 30 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_SWAP` | 31 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_TCP_LISTENER_RESOLVED` | 32 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_TCP_LISTENERS` | 33 |
| `axis.link.v1.ResultCode` | `RESULT_PANE_ZOOM` | 34 |
| `axis.link.v1.ResultCode` | `RESULT_PLUGIN_ACTION_INVOKED` | 35 |
| `axis.link.v1.ResultCode` | `RESULT_PLUGIN_ACTION_LIST` | 36 |
| `axis.link.v1.ResultCode` | `RESULT_PLUGIN_DISABLED` | 37 |
| `axis.link.v1.ResultCode` | `RESULT_PLUGIN_ENABLED` | 38 |
| `axis.link.v1.ResultCode` | `RESULT_PLUGIN_LINKED` | 39 |
| `axis.link.v1.ResultCode` | `RESULT_PLUGIN_LIST` | 40 |
| `axis.link.v1.ResultCode` | `RESULT_PLUGIN_LOG_LIST` | 41 |
| `axis.link.v1.ResultCode` | `RESULT_PLUGIN_PANE_CLOSED` | 42 |
| `axis.link.v1.ResultCode` | `RESULT_PLUGIN_PANE_FOCUSED` | 43 |
| `axis.link.v1.ResultCode` | `RESULT_PLUGIN_PANE_OPENED` | 44 |
| `axis.link.v1.ResultCode` | `RESULT_PLUGIN_UNLINKED` | 45 |
| `axis.link.v1.ResultCode` | `RESULT_PONG` | 46 |
| `axis.link.v1.ResultCode` | `RESULT_SESSION_SNAPSHOT` | 47 |
| `axis.link.v1.ResultCode` | `RESULT_SUBSCRIPTION_STARTED` | 48 |
| `axis.link.v1.ResultCode` | `RESULT_TAB_CREATED` | 49 |
| `axis.link.v1.ResultCode` | `RESULT_TAB_INFO` | 50 |
| `axis.link.v1.ResultCode` | `RESULT_TAB_LIST` | 51 |
| `axis.link.v1.ResultCode` | `RESULT_WAIT_MATCHED` | 52 |
| `axis.link.v1.ResultCode` | `RESULT_WORKSPACE_CANDIDATES` | 53 |
| `axis.link.v1.ResultCode` | `RESULT_WORKSPACE_CREATED` | 54 |
| `axis.link.v1.ResultCode` | `RESULT_WORKSPACE_INFO` | 55 |
| `axis.link.v1.ResultCode` | `RESULT_WORKSPACE_LIST` | 56 |
| `axis.link.v1.ResultCode` | `RESULT_WORKSPACE_RESOURCES` | 57 |
| `axis.link.v1.ResultCode` | `RESULT_WORKTREE_CREATED` | 58 |
| `axis.link.v1.ResultCode` | `RESULT_WORKTREE_LIST` | 59 |
| `axis.link.v1.ResultCode` | `RESULT_WORKTREE_OPENED` | 60 |
| `axis.link.v1.ResultCode` | `RESULT_WORKTREE_REMOVED` | 61 |
| `axis.link.v1.ResultCode` | `RESULT_PORT_CATALOG` | 100 |
| `axis.link.v1.ResultCode` | `RESULT_PORT_MAPPINGS` | 101 |
| `axis.link.v1.ResultCode` | `RESULT_CLIPBOARD_OFFER` | 102 |
| `axis.link.v1.ResultCode` | `RESULT_STAGED_OBJECT` | 103 |
| `axis.link.v1.ResultCode` | `RESULT_UPDATE_TRANSACTION` | 104 |
| `axis.link.v1.ResultCode` | `RESULT_LINK_PEERS` | 110 |
| `axis.link.v1.ResultCode` | `RESULT_LINK_INSPECT` | 111 |
| `axis.link.v1.ResultCode` | `RESULT_LINK_CAPABILITIES` | 112 |
| `axis.link.v1.ResultCode` | `RESULT_LINK_DOMAINS` | 113 |
| `axis.link.v1.ResultCode` | `RESULT_LINK_STREAMS` | 114 |
| `axis.link.v1.ResultCode` | `RESULT_LINK_EVENTS` | 115 |
| `axis.link.v1.ResultCode` | `RESULT_LINK_DOCTOR` | 116 |
| `axis.link.v1.ResultCode` | `RESULT_SESSION_LIST` | 117 |
| `axis.link.v1.ResultCode` | `RESULT_SESSION_CATALOG` | 118 |
| `axis.link.v1.ResultCode` | `RESULT_SESSION_INSPECT` | 119 |
| `axis.link.v1.ResultCode` | **reserved** | 62..=99 |
| `axis.link.v1.ResultCode` | **reserved** | 105..=109 |
| `axis.link.v1.ResultCode` | **reserved** | 120..=255 |
| `axis.link.v1.AgentDetectionState` | `AGENT_DETECTION_STATE_UNSPECIFIED` | 0 |
| `axis.link.v1.AgentDetectionState` | `AGENT_DETECTION_STATE_IDLE` | 1 |
| `axis.link.v1.AgentDetectionState` | `AGENT_DETECTION_STATE_WORKING` | 2 |
| `axis.link.v1.AgentDetectionState` | `AGENT_DETECTION_STATE_BLOCKED` | 3 |
| `axis.link.v1.AgentDetectionState` | `AGENT_DETECTION_STATE_UNKNOWN` | 4 |
| `axis.link.v1.AgentDetectionState` | **reserved** | 5..=15 |
| `axis.link.v1.SplitAxis` | `SPLIT_AXIS_UNSPECIFIED` | 0 |
| `axis.link.v1.SplitAxis` | `SPLIT_AXIS_HORIZONTAL` | 1 |
| `axis.link.v1.SplitAxis` | `SPLIT_AXIS_VERTICAL` | 2 |
| `axis.link.v1.SplitAxis` | **reserved** | 3..=15 |
| `axis.link.v1.WorkspaceLifecyclePhase` | `WORKSPACE_LIFECYCLE_PHASE_UNSPECIFIED` | 0 |
| `axis.link.v1.WorkspaceLifecyclePhase` | `WORKSPACE_LIFECYCLE_PHASE_ACTIVE` | 1 |
| `axis.link.v1.WorkspaceLifecyclePhase` | `WORKSPACE_LIFECYCLE_PHASE_IDLE` | 2 |
| `axis.link.v1.WorkspaceLifecyclePhase` | `WORKSPACE_LIFECYCLE_PHASE_WARNING` | 3 |
| `axis.link.v1.WorkspaceLifecyclePhase` | `WORKSPACE_LIFECYCLE_PHASE_ELIGIBLE` | 4 |
| `axis.link.v1.WorkspaceLifecyclePhase` | `WORKSPACE_LIFECYCLE_PHASE_COLLECTING` | 5 |
| `axis.link.v1.WorkspaceLifecyclePhase` | `WORKSPACE_LIFECYCLE_PHASE_STOPPED` | 6 |
| `axis.link.v1.WorkspaceLifecyclePhase` | `WORKSPACE_LIFECYCLE_PHASE_PRESERVED_ORPHAN` | 7 |
| `axis.link.v1.WorkspaceLifecyclePhase` | **reserved** | 8..=15 |
| `axis.link.v1.ClientRemoteTransport` | `CLIENT_REMOTE_TRANSPORT_UNSPECIFIED` | 0 |
| `axis.link.v1.ClientRemoteTransport` | `CLIENT_REMOTE_TRANSPORT_OPENSSH` | 1 |
| `axis.link.v1.ClientRemoteTransport` | `CLIENT_REMOTE_TRANSPORT_NETBIRD` | 2 |
| `axis.link.v1.ClientRemoteTransport` | **reserved** | 3..=15 |
| `axis.link.v1.ClientCatalogFreshness` | `CLIENT_CATALOG_FRESHNESS_UNSPECIFIED` | 0 |
| `axis.link.v1.ClientCatalogFreshness` | `CLIENT_CATALOG_FRESHNESS_FRESH` | 1 |
| `axis.link.v1.ClientCatalogFreshness` | `CLIENT_CATALOG_FRESHNESS_STALE` | 2 |
| `axis.link.v1.ClientCatalogFreshness` | `CLIENT_CATALOG_FRESHNESS_DISCONNECTED` | 3 |
| `axis.link.v1.ClientCatalogFreshness` | **reserved** | 4..=15 |
| `axis.link.v1.HandoffFdKind` | `HANDOFF_FD_KIND_UNSPECIFIED` | 0 |
| `axis.link.v1.HandoffFdKind` | `HANDOFF_FD_KIND_LINK_SOCKET` | 1 |
| `axis.link.v1.HandoffFdKind` | `HANDOFF_FD_KIND_PTY_MASTER` | 2 |
| `axis.link.v1.HandoffFdKind` | `HANDOFF_FD_KIND_SESSION_LISTENER` | 3 |
| `axis.link.v1.HandoffFdKind` | **reserved** | 4..=15 |

## Complete operation, capability, argument, result, status, and domain table

Argument variants are closed `OperationArguments` oneof arms and the listed field paths are the only legal fields for that operation. Any operation/argument mismatch or extra field is `INVALID_ARGUMENT`; an unknown operation is `UNSUPPORTED_OPERATION`.

| Operation | Inventory item | Capability | Exact roles | Argument and exact fields | Result/value | Allowed terminal errors | Domain | Idempotent | Deadline ms | Handoff | Commit point |
|---|---|---|---|---|---|---|---|---:|---:|---|---|
| `OPERATION_AGENT_EXPLAIN` | `AgentExplain` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `agent_explain`: `agent_explain.target` | `RESULT_AGENT_EXPLAIN` / `agent_explain` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_AGENTS` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_AGENT_FOCUS` | `AgentFocus` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.agent_focus` | `RESULT_AGENT_INFO` / `api.agent_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_AGENTS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_AGENT_GET` | `AgentGet` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.agent_get` | `RESULT_AGENT_INFO` / `api.agent_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_AGENTS` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_AGENT_LIST` | `AgentList` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.agent_list` | `RESULT_AGENT_LIST` / `api.agent_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_AGENTS` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_AGENT_READ` | `AgentRead` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.agent_read` | `RESULT_PANE_READ` / `api.pane_read` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_AGENTS` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_AGENT_RENAME` | `AgentRename` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.agent_rename` | `RESULT_AGENT_INFO` / `api.agent_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_AGENTS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_AGENT_SEND` | `AgentSend` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.agent_send` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_AGENTS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_AGENT_START` | `AgentStart` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.agent_start` | `RESULT_AGENT_STARTED` / `api.agent_started` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_AGENTS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_ATTENTION_CLEAR` | `AttentionClear` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.attention_clear` | `RESULT_ATTENTION_CLEARED` / `api.attention_cleared` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_ATTENTION` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_ATTENTION_LIST` | `AttentionList` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.attention_list` | `RESULT_ATTENTION_LIST` / `api.attention_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_ATTENTION` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_ATTENTION_RAISE` | `AttentionRaise` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.attention_raise` | `RESULT_ATTENTION_RAISED` / `api.attention_raised` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_ATTENTION` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_BROWSER_OPEN` | `BrowserOpen` | `CAPABILITY_BROWSER_OPEN` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.browser_open, api.authority.workspace_id, api.authority.pane_id, api.authority.ownership_generation, api.authority.target_attachment_id` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 5000 | `complete_or_abort_before_transfer` | before authorized foreground-owner client effect |
| `OPERATION_CLIENT_WINDOW_TITLE_CLEAR` | `ClientWindowTitleClear` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.client_window_title_clear, api.authority.workspace_id, api.authority.pane_id, api.authority.ownership_generation, api.authority.target_attachment_id` | `RESULT_CLIENT_WINDOW_TITLE` / `api.client_window_title` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authorized foreground-owner client effect |
| `OPERATION_CLIENT_WINDOW_TITLE_SET` | `ClientWindowTitleSet` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.client_window_title_set, api.authority.workspace_id, api.authority.pane_id, api.authority.ownership_generation, api.authority.target_attachment_id` | `RESULT_CLIENT_WINDOW_TITLE` / `api.client_window_title` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authorized foreground-owner client effect |
| `OPERATION_EVENTS_SUBSCRIBE` | `EventsSubscribe` | `CAPABILITY_STATE_SUBSCRIBE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.events_subscribe` | `RESULT_SUBSCRIPTION_STARTED` / `api.subscription_started` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_LIFECYCLE` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_EVENTS_WAIT` | `EventsWait` | `CAPABILITY_STATE_SUBSCRIBE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.events_wait` | `RESULT_WAIT_MATCHED` / `api.wait_matched` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_LIFECYCLE` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_INTEGRATION_INSTALL` | `IntegrationInstall` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.integration_install` | `RESULT_INTEGRATION_INSTALL` / `api.integration_install` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_INTEGRATIONS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_INTEGRATION_UNINSTALL` | `IntegrationUninstall` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.integration_uninstall` | `RESULT_INTEGRATION_UNINSTALL` / `api.integration_uninstall` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_INTEGRATIONS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_LAYOUT_APPLY` | `LayoutApply` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.layout_apply` | `RESULT_LAYOUT_APPLY` / `api.layout_apply` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_LAYOUT_EXPORT` | `LayoutExport` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.layout_export` | `RESULT_LAYOUT_EXPORT` / `api.layout_export` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PANES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_LAYOUT_SET_SPLIT_RATIO` | `LayoutSetSplitRatio` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.layout_set_split_ratio` | `RESULT_LAYOUT_SPLIT_RATIO_SET` / `api.layout_split_ratio_set` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_NOTIFICATION_SHOW` | `NotificationShow` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.notification_show, api.authority.workspace_id, api.authority.pane_id, api.authority.ownership_generation, api.authority.target_attachment_id` | `RESULT_NOTIFICATION_SHOW` / `api.notification_show` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authorized foreground-owner client effect |
| `OPERATION_PANE_CLEAR_AGENT_AUTHORITY` | `PaneClearAgentAuthority` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_clear_agent_authority, api.authority.pane_id, api.authority.ownership_generation` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_CLOSE` | `PaneClose` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_close` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_CURRENT` | `PaneCurrent` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.pane_current` | `RESULT_PANE_CURRENT` / `api.pane_current` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PANES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_EDGES` | `PaneEdges` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `selector`: `selector.pane_id` | `RESULT_PANE_EDGES` / `pane_edges` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PANES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_FOCUS` | `PaneFocus` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_focus, api.authority.pane_id, api.authority.ownership_generation` | `RESULT_PANE_INFO` / `api.pane_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_FOCUS_DIRECTION` | `PaneFocusDirection` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `pane_focus_direction`: `pane_focus_direction.target, pane_focus_direction.target.pane_id, pane_focus_direction.direction` | `RESULT_PANE_FOCUS_DIRECTION` / `pane_focus_direction` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_GET` | `PaneGet` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.pane_get` | `RESULT_PANE_INFO` / `api.pane_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PANES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_LAYOUT` | `PaneLayout` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `selector`: `selector.pane_id` | `RESULT_PANE_LAYOUT` / `pane_layout` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PANES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_LIST` | `PaneList` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.pane_list` | `RESULT_PANE_LIST` / `api.pane_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PANES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_MOVE` | `PaneMove` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_move` | `RESULT_PANE_MOVE` / `api.pane_move` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_NEIGHBOR` | `PaneNeighbor` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `pane_neighbor`: `pane_neighbor.target, pane_neighbor.target.pane_id, pane_neighbor.direction` | `RESULT_PANE_NEIGHBOR` / `pane_neighbor` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PANES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_PROCESS_INFO` | `PaneProcessInfo` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.pane_process_info` | `RESULT_PANE_PROCESS_INFO` / `api.pane_process_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PANES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_READ` | `PaneRead` | `CAPABILITY_TERMINAL_READ` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_TERMINAL_OBSERVE, ROLE_AUTOMATION` | `api`: `api.pane_read` | `RESULT_PANE_READ` / `api.pane_read` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PANES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_RELEASE_AGENT` | `PaneReleaseAgent` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_release_agent, api.authority.pane_id, api.authority.ownership_generation` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_RENAME` | `PaneRename` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_rename` | `RESULT_PANE_INFO` / `api.pane_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_REPORT_AGENT` | `PaneReportAgent` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_report_agent` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_REPORT_AGENT_SESSION` | `PaneReportAgentSession` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_report_agent_session` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_REPORT_METADATA` | `PaneReportMetadata` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_report_metadata` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_RESIZE` | `PaneResize` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `pane_directional_resize`: `pane_directional_resize.target, pane_directional_resize.target.pane_id, pane_directional_resize.direction, pane_directional_resize.amount` | `RESULT_PANE_RESIZE` / `pane_resize` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_SEND_INPUT` | `PaneSendInput` | `CAPABILITY_TERMINAL_INPUT` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.pane_send_input, api.authority.pane_id, api.authority.ownership_generation` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_SEND_KEYS` | `PaneSendKeys` | `CAPABILITY_TERMINAL_INPUT` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.pane_send_keys, api.authority.pane_id, api.authority.ownership_generation` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_SEND_TEXT` | `PaneSendText` | `CAPABILITY_TERMINAL_INPUT` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.pane_send_text, api.authority.pane_id, api.authority.ownership_generation` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_SPLIT` | `PaneSplit` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_split` | `RESULT_PANE_INFO` / `api.pane_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_SWAP` | `PaneSwap` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_swap` | `RESULT_PANE_SWAP` / `api.pane_swap` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_TCP_LISTENER_RESOLVE` | `PaneTcpListenerResolve` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_tcp_listener_resolve` | `RESULT_PANE_TCP_LISTENER_RESOLVED` / `api.pane_tcp_listener_resolved` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_TCP_LISTENERS` | `PaneTcpListeners` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.pane_tcp_listeners` | `RESULT_PANE_TCP_LISTENERS` / `api.pane_tcp_listeners` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PANES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_WAIT_FOR_OUTPUT` | `PaneWaitForOutput` | `CAPABILITY_TERMINAL_READ` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_TERMINAL_OBSERVE, ROLE_AUTOMATION` | `api`: `api.pane_wait_for_output` | `RESULT_OUTPUT_MATCHED` / `api.output_matched` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PANE_ZOOM` | `PaneZoom` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.pane_zoom` | `RESULT_PANE_ZOOM` / `api.pane_zoom` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PANES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PING` | `Ping` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.ping` | `RESULT_PONG` / `api.pong` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_SESSION` | true | 5000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PLUGIN_ACTION_INVOKE` | `PluginActionInvoke` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.plugin_action_invoke` | `RESULT_PLUGIN_ACTION_INVOKED` / `api.plugin_action_invoked` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PLUGINS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PLUGIN_ACTION_LIST` | `PluginActionList` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.plugin_action_list` | `RESULT_PLUGIN_ACTION_LIST` / `api.plugin_action_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PLUGINS` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PLUGIN_DISABLE` | `PluginDisable` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.plugin_disable` | `RESULT_PLUGIN_DISABLED` / `api.plugin_disabled` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PLUGINS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PLUGIN_ENABLE` | `PluginEnable` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.plugin_enable` | `RESULT_PLUGIN_ENABLED` / `api.plugin_enabled` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PLUGINS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PLUGIN_LINK` | `PluginLink` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.plugin_link` | `RESULT_PLUGIN_LINKED` / `api.plugin_linked` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PLUGINS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PLUGIN_LIST` | `PluginList` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.plugin_list` | `RESULT_PLUGIN_LIST` / `api.plugin_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PLUGINS` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PLUGIN_LOG_LIST` | `PluginLogList` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.plugin_log_list` | `RESULT_PLUGIN_LOG_LIST` / `api.plugin_log_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PLUGINS` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PLUGIN_PANE_CLOSE` | `PluginPaneClose` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.plugin_pane_close` | `RESULT_PLUGIN_PANE_CLOSED` / `api.plugin_pane_closed` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PLUGINS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PLUGIN_PANE_FOCUS` | `PluginPaneFocus` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.plugin_pane_focus` | `RESULT_PLUGIN_PANE_FOCUSED` / `api.plugin_pane_focused` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PLUGINS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PLUGIN_PANE_OPEN` | `PluginPaneOpen` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.plugin_pane_open` | `RESULT_PLUGIN_PANE_OPENED` / `api.plugin_pane_opened` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PLUGINS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PLUGIN_UNLINK` | `PluginUnlink` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.plugin_unlink` | `RESULT_PLUGIN_UNLINKED` / `api.plugin_unlinked` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PLUGINS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SERVER_AGENT_MANIFESTS` | `ServerAgentManifests` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.server_agent_manifests` | `RESULT_AGENT_MANIFEST_STATUS` / `api.agent_manifest_status` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SERVER_LIVE_HANDOFF` | `ServerLiveHandoff` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.server_live_handoff` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SERVER_RELOAD_AGENT_MANIFESTS` | `ServerReloadAgentManifests` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.server_reload_agent_manifests` | `RESULT_AGENT_MANIFEST_RELOAD` / `api.agent_manifest_reload` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SERVER_RELOAD_CONFIG` | `ServerReloadConfig` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.server_reload_config` | `RESULT_CONFIG_RELOAD` / `api.config_reload` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SERVER_STOP` | `ServerStop` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.server_stop` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SESSION_SNAPSHOT` | `SessionSnapshot` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.session_snapshot` | `RESULT_SESSION_SNAPSHOT` / `api.session_snapshot` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_SESSION` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_TAB_CLOSE` | `TabClose` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.tab_close` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_TABS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_TAB_CREATE` | `TabCreate` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.tab_create` | `RESULT_TAB_CREATED` / `api.tab_created` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_TABS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_TAB_FOCUS` | `TabFocus` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.tab_focus` | `RESULT_TAB_INFO` / `api.tab_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_TABS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_TAB_GET` | `TabGet` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.tab_get` | `RESULT_TAB_INFO` / `api.tab_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_TABS` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_TAB_LIST` | `TabList` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.tab_list` | `RESULT_TAB_LIST` / `api.tab_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_TABS` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_TAB_MOVE` | `TabMove` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.tab_move` | `RESULT_TAB_LIST` / `api.tab_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_TABS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_TAB_RENAME` | `TabRename` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.tab_rename` | `RESULT_TAB_INFO` / `api.tab_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_TABS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_CANDIDATES` | `WorkspaceCandidates` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `workspace_candidates`: `workspace_candidates.roots, workspace_candidates.max_depth, workspace_candidates.limit` | `RESULT_WORKSPACE_CANDIDATES` / `workspace_candidates` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_WORKSPACES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_CLOSE` | `WorkspaceClose` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.workspace_close` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_COLLECT` | `WorkspaceCollect` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.workspace_collect` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_CREATE` | `WorkspaceCreate` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.workspace_create` | `RESULT_WORKSPACE_CREATED` / `api.workspace_created` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_EXTEND` | `WorkspaceExtend` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.workspace_extend` | `RESULT_WORKSPACE_RESOURCES` / `api.workspace_resources` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_FOCUS` | `WorkspaceFocus` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.workspace_focus` | `RESULT_WORKSPACE_INFO` / `api.workspace_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_GET` | `WorkspaceGet` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.workspace_get` | `RESULT_WORKSPACE_INFO` / `api.workspace_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_WORKSPACES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_LIST` | `WorkspaceList` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `api`: `api.workspace_list` | `RESULT_WORKSPACE_LIST` / `api.workspace_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_WORKSPACES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_MOVE` | `WorkspaceMove` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.workspace_move` | `RESULT_WORKSPACE_LIST` / `api.workspace_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_PIN` | `WorkspacePin` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.workspace_pin` | `RESULT_WORKSPACE_RESOURCES` / `api.workspace_resources` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_RENAME` | `WorkspaceRename` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.workspace_rename` | `RESULT_WORKSPACE_INFO` / `api.workspace_info` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_RESOURCES` | `WorkspaceResources` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `selector`: `selector.workspace_id` | `RESULT_WORKSPACE_RESOURCES` / `workspace_resources` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_WORKSPACES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_STOP` | `WorkspaceStop` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.workspace_stop` | `RESULT_OK` / `api.ok` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKSPACE_UNPIN` | `WorkspaceUnpin` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.workspace_unpin` | `RESULT_WORKSPACE_RESOURCES` / `api.workspace_resources` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKTREE_CREATE` | `WorktreeCreate` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.worktree_create` | `RESULT_WORKTREE_CREATED` / `api.worktree_created` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKTREE_LIST` | `WorktreeList` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `worktree_list`: `worktree_list.workspace_id, worktree_list.cwd` | `RESULT_WORKTREE_LIST` / `worktree_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_WORKSPACES` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKTREE_OPEN` | `WorktreeOpen` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.worktree_open` | `RESULT_WORKTREE_OPENED` / `api.worktree_opened` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_WORKTREE_REMOVE` | `WorktreeRemove` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `api`: `api.worktree_remove` | `RESULT_WORKTREE_REMOVED` / `api.worktree_removed` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_WORKSPACES` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PORT_PUBLISH` | `PortPublish` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `port`: `port.publish` | `RESULT_OK` / `empty` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PORT_CATALOG` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PORT_UNPUBLISH` | `PortUnpublish` | `CAPABILITY_RUNTIME_MUTATE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `port`: `port.listener_id` | `RESULT_OK` / `empty` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PORT_CATALOG` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PORT_LIST` | `PortList` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `empty`: `` | `RESULT_PORT_CATALOG` / `port_catalog` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PORT_CATALOG` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_PORT_MAPPINGS` | `PortMappings` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `empty`: `` | `RESULT_PORT_MAPPINGS` / `port_mappings` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_NOT_FOUND` | `DOMAIN_PORT_CATALOG` | true | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_CLIPBOARD_READ_TEXT` | `ClipboardReadText` | `CAPABILITY_CLIPBOARD_READ_TEXT` | `ROLE_FULL_APP` | `clipboard`: `clipboard.media_class, clipboard.object_id, clipboard.offer, clipboard.workspace_id, clipboard.pane_id, clipboard.ownership_generation, clipboard.target_attachment_id` | `RESULT_CLIPBOARD_OFFER` / `clipboard_offer` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PRESENTATION_EFFECTS` | false | 30000 | `complete_or_abort_before_transfer` | before authorized foreground-owner client effect |
| `OPERATION_CLIPBOARD_READ_MEDIA` | `ClipboardReadMedia` | `CAPABILITY_CLIPBOARD_READ_MEDIA` | `ROLE_FULL_APP` | `clipboard`: `clipboard.media_class, clipboard.object_id, clipboard.offer, clipboard.workspace_id, clipboard.pane_id, clipboard.ownership_generation, clipboard.target_attachment_id` | `RESULT_CLIPBOARD_OFFER` / `clipboard_offer` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PRESENTATION_EFFECTS` | false | 30000 | `complete_or_abort_before_transfer` | before authorized foreground-owner client effect |
| `OPERATION_CLIPBOARD_WRITE_TEXT` | `ClipboardWriteText` | `CAPABILITY_CLIPBOARD_WRITE_TEXT` | `ROLE_FULL_APP` | `clipboard`: `clipboard.media_class, clipboard.object_id, clipboard.offer, clipboard.workspace_id, clipboard.pane_id, clipboard.ownership_generation, clipboard.target_attachment_id` | `RESULT_OK` / `empty` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PRESENTATION_EFFECTS` | false | 30000 | `complete_or_abort_before_transfer` | before authorized foreground-owner client effect |
| `OPERATION_CLIPBOARD_WRITE_MEDIA` | `ClipboardWriteMedia` | `CAPABILITY_CLIPBOARD_WRITE_MEDIA` | `ROLE_FULL_APP` | `clipboard`: `clipboard.media_class, clipboard.object_id, clipboard.offer, clipboard.workspace_id, clipboard.pane_id, clipboard.ownership_generation, clipboard.target_attachment_id` | `RESULT_OK` / `empty` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PRESENTATION_EFFECTS` | false | 30000 | `complete_or_abort_before_transfer` | before authorized foreground-owner client effect |
| `OPERATION_CLIPBOARD_CONTENT_REQUEST_TEXT` | `ClipboardContentRequestText` | `CAPABILITY_CLIPBOARD_READ_TEXT` | `ROLE_FULL_APP` | `clipboard`: `clipboard.media_class, clipboard.object_id, clipboard.offer, clipboard.workspace_id, clipboard.pane_id, clipboard.ownership_generation, clipboard.target_attachment_id` | `RESULT_CLIPBOARD_OFFER` / `clipboard_offer` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PRESENTATION_EFFECTS` | false | 30000 | `complete_or_abort_before_transfer` | before authorized foreground-owner client effect |
| `OPERATION_CLIPBOARD_CONTENT_REQUEST_MEDIA` | `ClipboardContentRequestMedia` | `CAPABILITY_CLIPBOARD_READ_MEDIA` | `ROLE_FULL_APP` | `clipboard`: `clipboard.media_class, clipboard.object_id, clipboard.offer, clipboard.workspace_id, clipboard.pane_id, clipboard.ownership_generation, clipboard.target_attachment_id` | `RESULT_CLIPBOARD_OFFER` / `clipboard_offer` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_PRESENTATION_EFFECTS` | false | 30000 | `complete_or_abort_before_transfer` | before authorized foreground-owner client effect |
| `OPERATION_UPDATE_STAGE` | `UpdateStage` | `CAPABILITY_UPDATE_STAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `update`: `update.staged_object_id, update.anti_rollback_sequence, update.channel` | `RESULT_STAGED_OBJECT` / `staged_object` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION, ERROR_CODE_BUSY, ERROR_CODE_INTEGRITY_FAILED, ERROR_CODE_WRONG_TARGET, ERROR_CODE_ROLLBACK_REJECTED` | `DOMAIN_UPDATE_STATUS` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_UPDATE_ACTIVATE_REQUEST` | `UpdateActivateRequest` | `CAPABILITY_UPDATE_ACTIVATE_REQUEST` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `update`: `update.staged_object_id, update.anti_rollback_sequence, update.channel` | `RESULT_UPDATE_TRANSACTION` / `update_transaction` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION, ERROR_CODE_BUSY, ERROR_CODE_INTEGRITY_FAILED, ERROR_CODE_WRONG_TARGET, ERROR_CODE_ROLLBACK_REJECTED` | `DOMAIN_UPDATE_STATUS` | false | 30000 | `transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SESSION_CREATE` | `SessionCreate` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `mutation`: `mutation.name, mutation.root` | `RESULT_OK` / `empty` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SESSION_DELETE` | `SessionDelete` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `mutation`: `mutation.target.session_id` | `RESULT_OK` / `empty` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SESSION_RESET` | `SessionReset` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `mutation`: `mutation.target.session_id` | `RESULT_OK` / `empty` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SESSION_START` | `SessionStart` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `mutation`: `mutation.target.session_id` | `RESULT_OK` / `empty` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SESSION_STOP` | `SessionStop` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `mutation`: `mutation.target.session_id` | `RESULT_OK` / `empty` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND, ERROR_CODE_CONFLICT, ERROR_CODE_FAILED_PRECONDITION` | `DOMAIN_SESSION` | false | 30000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_LINK_PEERS` | `LinkPeers` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `empty`: `` | `RESULT_LINK_PEERS` / `link_peers` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE` | `DOMAIN_PEER_CATALOG` | true | 30000 | `complete_or_abort_before_transfer` | at immutable observability snapshot fence |
| `OPERATION_LINK_INSPECT` | `LinkInspect` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `empty`: `` | `RESULT_LINK_INSPECT` / `link_inspection` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE` | `DOMAIN_PEER_CATALOG` | true | 30000 | `complete_or_abort_before_transfer` | at immutable observability snapshot fence |
| `OPERATION_LINK_CAPABILITIES` | `LinkCapabilities` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `empty`: `` | `RESULT_LINK_CAPABILITIES` / `link_capabilities` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE` | `DOMAIN_PEER_CATALOG` | true | 30000 | `complete_or_abort_before_transfer` | at immutable observability snapshot fence |
| `OPERATION_LINK_DOMAINS` | `LinkDomains` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `empty`: `` | `RESULT_LINK_DOMAINS` / `link_domains` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE` | `DOMAIN_PEER_CATALOG` | true | 30000 | `complete_or_abort_before_transfer` | at immutable observability snapshot fence |
| `OPERATION_LINK_STREAMS` | `LinkStreams` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `empty`: `` | `RESULT_LINK_STREAMS` / `link_streams` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE` | `DOMAIN_PEER_CATALOG` | true | 30000 | `complete_or_abort_before_transfer` | at immutable observability snapshot fence |
| `OPERATION_LINK_EVENTS` | `LinkEvents` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `empty`: `` | `RESULT_LINK_EVENTS` / `link_events` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE` | `DOMAIN_PEER_CATALOG` | true | 30000 | `complete_or_abort_before_transfer` | at immutable observability snapshot fence |
| `OPERATION_LINK_DOCTOR` | `LinkDoctor` | `CAPABILITY_RUNTIME_QUERY` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `empty`: `` | `RESULT_LINK_DOCTOR` / `link_doctor` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE` | `DOMAIN_PEER_CATALOG` | true | 30000 | `complete_or_abort_before_transfer` | at immutable observability snapshot fence |
| `OPERATION_SESSION_LIST` | `SessionList` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `empty`: `` | `RESULT_SESSION_LIST` / `session_list` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE` | `DOMAIN_SESSION` | true | 5000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SESSION_CATALOG` | `SessionCatalog` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `empty`: `` | `RESULT_SESSION_CATALOG` / `session_catalog` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE` | `DOMAIN_SESSION` | true | 5000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |
| `OPERATION_SESSION_INSPECT` | `SessionInspect` | `CAPABILITY_SESSION_MANAGE` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `selector`: `selector.session_id` | `RESULT_SESSION_INSPECT` / `session_inspect` | `ERROR_CODE_CANCELLED, ERROR_CODE_DEADLINE_EXCEEDED, ERROR_CODE_PERMISSION_DENIED, ERROR_CODE_RESOURCE_EXHAUSTED, ERROR_CODE_INTERNAL, ERROR_CODE_UNAVAILABLE, ERROR_CODE_INVALID_ARGUMENT, ERROR_CODE_NOT_FOUND` | `DOMAIN_SESSION` | true | 5000 | `complete_or_abort_before_transfer` | before authoritative state mutation; queries commit at snapshot fence |

## Validation failure matrix

| Failure | Outcome | Code | Exact handling |
|---|---|---|---|
| zero frame length | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | best-effort ProtocolError only when safe |
| prefix above 1 MiB | CLOSE_NO_DRAIN | ERROR_CODE_RESOURCE_EXHAUSTED | never allocate or drain body |
| truncated frame EOF | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | no response required |
| malformed Protobuf | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | best effort only |
| missing envelope body | CLOSE | ERROR_CODE_UNSUPPORTED_MESSAGE | cannot correlate |
| invalid identifier length | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | all IDs exact |
| wrong server or attachment ID | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | identity violation |
| zero/replayed/nonmonotonic message_id | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | anti-replay |
| pre-handshake non-ClientHello | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | ClientHello sole first body |
| initial protocol range excludes major 1 or compatible minor | CLOSE | ERROR_CODE_UNSUPPORTED_MESSAGE | send CLOSE_REASON_UNSUPPORTED_VERSION when framing is safe; allocate no attachment |
| transport principal authentication failure | CLOSE | ERROR_CODE_PERMISSION_DENIED | send CLOSE_REASON_AUTHENTICATION_FAILED when safe; grant nothing |
| unknown/unspecified role or capability in ClientHello | CLOSE | ERROR_CODE_UNSUPPORTED_MESSAGE | invalid closed negotiation value; allocate no active attachment |
| requested role not admitted for authenticated principal/carrier | CLOSE | ERROR_CODE_PERMISSION_DENIED | authentication succeeds but authorization negotiation fails; grant nothing |
| post-handshake duplicate ClientHello | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | negotiation frozen |
| major/minor change after handshake | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | negotiation frozen |
| known envelope body from prohibited endpoint direction | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | known wrong-direction control/request/response/state/presentation/handoff body is fatal |
| domain/payload mismatch | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | closed typed domain |
| unknown required enum/oneof outside decoded Request | CLOSE | ERROR_CODE_UNSUPPORTED_MESSAGE | cannot act safely |
| unknown decoded Request operation | RESPONSE | ERROR_CODE_UNSUPPORTED_OPERATION | one correlated response |
| unauthorized decoded Request | RESPONSE | ERROR_CODE_PERMISSION_DENIED | operation role AND granted capability AND domain grant are all required; remain connected |
| Request while attachment PROVISIONAL | RESPONSE | ERROR_CODE_FAILED_PRECONDITION | respond once committed=false; remain PROVISIONAL; no handler admission |
| Request while attachment DRAINING | RESPONSE | ERROR_CODE_UNAVAILABLE | respond once committed=false; remain DRAINING; no handler admission |
| reconnect nonce rejected | RECONNECT_REJECT_CLOSE | ERROR_CODE_PERMISSION_DENIED | ReconnectResult accepted=false then CLOSE_REASON_RECONNECT_REJECTED; revoke provisional state |
| reconnect nonce expired | RECONNECT_REJECT_CLOSE | ERROR_CODE_DEADLINE_EXCEEDED | ReconnectResult accepted=false then CLOSE_REASON_RECONNECT_REJECTED; nonce atomically consumed as expired |
| invalid request arguments | RESPONSE | ERROR_CODE_INVALID_ARGUMENT | remain connected |
| request/stream/subscription quota | RESPONSE_OR_STREAM_ABORT | ERROR_CODE_RESOURCE_EXHAUSTED | remain connected |
| StreamOpen reuses known stream_id | STREAM_ABORT | ERROR_CODE_ALREADY_EXISTS | abort that stream_id; attachment remains |
| StreamAccept outside OPENING including duplicate | STREAM_ABORT | ERROR_CODE_CONFLICT | first accept is unique; abort that stream_id; attachment remains |
| StreamData outside legal sender direction/open state | STREAM_ABORT | ERROR_CODE_FAILED_PRECONDITION | no bytes applied; abort that stream_id |
| StreamCredit outside legal receiver direction/nonterminal state | STREAM_ABORT | ERROR_CODE_FAILED_PRECONDITION | no credit applied; abort that stream_id |
| StreamHalfClose outside legal direction/state | STREAM_ABORT | ERROR_CODE_FAILED_PRECONDITION | same-direction duplicate is the sole idempotent exception |
| StreamFinish outside legal blob purpose/sender direction/state | STREAM_ABORT | ERROR_CODE_FAILED_PRECONDITION | port/terminal/event streams never accept Finish |
| StreamComplete outside FINISHING or from nonreceiver | STREAM_ABORT | ERROR_CODE_FAILED_PRECONDITION | finalization fence not reached |
| non-Open stream body for unknown stream_id | STREAM_ABORT | ERROR_CODE_NOT_FOUND | emit one bounded abort; allocate no stream |
| stream body after COMPLETE or ABORTED tombstone | IGNORE_AUDIT | ERROR_CODE_PROTOCOL_VIOLATION | state remains terminal; bounded tombstone absorbs late races |
| stream offset/credit/hash/length error | STREAM_ABORT | ERROR_CODE_INTEGRITY_FAILED | attachment remains unless arithmetic overflow |
| stream arithmetic overflow | CLOSE | ERROR_CODE_PROTOCOL_VIOLATION | checked arithmetic |
| control reserve exhausted | HARD_CLOSE | ERROR_CODE_RESOURCE_EXHAUSTED | no Close enqueue |

## Exhaustive envelope body direction and attachment-state matrix

| Body | Legal sender | Legal attachment/handoff state | Every wrong direction |
|---|---|---|---|
| client_hello | CLIENT | NEW only | CLOSE protocol violation |
| server_hello | SERVER | NEGOTIATING only | CLOSE protocol violation |
| ping | EITHER | post-ServerHello nonclosed | CLOSE protocol violation |
| pong | EITHER | post-ServerHello nonclosed with matching Ping | CLOSE protocol violation |
| capability_grant | SERVER | ACTIVE only | CLOSE protocol violation |
| capability_revoke | SERVER | ACTIVE or DRAINING | CLOSE protocol violation |
| reconnect_nonce_issue | SERVER | ACTIVE only | CLOSE protocol violation |
| reconnect_accept | CLIENT | PROVISIONAL only | CLOSE protocol violation |
| reconnect_result | SERVER | PROVISIONAL only | CLOSE protocol violation |
| drain | SERVER | ACTIVE only | CLOSE protocol violation |
| drain_ready | CLIENT | DRAINING only | CLOSE protocol violation |
| detach | EITHER | ACTIVE or DRAINING | CLOSE protocol violation |
| close | EITHER | any framed state | hard close without reply |
| protocol_error | EITHER | post-ClientHello nonclosed | CLOSE protocol violation |
| request | CLIENT | ACTIVE; PROVISIONAL/DRAINING use validation matrix | CLOSE protocol violation |
| response | SERVER | ACTIVE or DRAINING with matching request | CLOSE protocol violation |
| cancel | CLIENT | ACTIVE or DRAINING with matching request | CLOSE protocol violation |
| subscribe | CLIENT | ACTIVE only | CLOSE protocol violation |
| snapshot | SERVER | ACTIVE or DRAINING with installed subscription | CLOSE protocol violation |
| delta | SERVER | ACTIVE or DRAINING with installed subscription | CLOSE protocol violation |
| resync_required | SERVER | ACTIVE or DRAINING with installed subscription | CLOSE protocol violation |
| stream_open | PURPOSE_DIRECTION | ACTIVE only | CLOSE protocol violation |
| stream_accept | PURPOSE_DIRECTION | ACTIVE or DRAINING; stream OPENING | CLOSE protocol violation |
| stream_data | PURPOSE_DIRECTION | ACTIVE or DRAINING; stream matrix | CLOSE protocol violation |
| stream_credit | PURPOSE_DIRECTION | ACTIVE or DRAINING; stream matrix | CLOSE protocol violation |
| stream_half_close | PURPOSE_DIRECTION | ACTIVE or DRAINING; stream matrix | CLOSE protocol violation |
| stream_finish | PURPOSE_DIRECTION | ACTIVE or DRAINING; stream matrix | CLOSE protocol violation |
| stream_complete | PURPOSE_DIRECTION | ACTIVE or DRAINING; stream matrix | CLOSE protocol violation |
| stream_abort | EITHER_STREAM_ENDPOINT | ACTIVE or DRAINING; stream matrix | CLOSE protocol violation |
| presentation_baseline | SERVER | ACTIVE only | CLOSE protocol violation |
| presentation_frame | SERVER | ACTIVE only | CLOSE protocol violation |
| input_batch | CLIENT | ACTIVE only | CLOSE protocol violation |
| presentation_control | CLIENT | ACTIVE only | CLOSE protocol violation |
| client_effect | SERVER | ACTIVE FULL_APP target only | CLOSE protocol violation |
| client_effect_result | CLIENT | ACTIVE with matching effect | CLOSE protocol violation |
| handoff_prepare | OLD_SERVER | handoff OWNING/PREPARE | abort handoff and close server link |
| handoff_restored | NEW_SERVER | handoff PREPARE | abort handoff and close server link |
| handoff_ready | NEW_SERVER | handoff RESTORED | abort handoff and close server link |
| handoff_commit | OLD_SERVER | handoff READY | fail closed and close server link |
| handoff_owned | NEW_SERVER | handoff COMMIT | fail closed and close server link |
| handoff_abort | EITHER_SERVER | before OWNED | close server link; ownership matrix decides resume |
| observability_event | SERVER | ACTIVE or DRAINING with authorized subscription | CLOSE protocol violation |
| client_control_plane_request | SERVER | ACTIVE FULL_APP with CLIENT_CONTROL_PLANE grant | CLOSE protocol violation |
| client_control_plane_result | CLIENT | ACTIVE FULL_APP with CLIENT_CONTROL_PLANE grant; owner correlates request | CLOSE protocol violation |

## Attachment transition matrix

| From | Event/race | To/action |
|---|---|---|
| NEW | valid compatible ClientHello and authenticated principal | NEGOTIATING with frozen version/principal/role candidate |
| NEW or NEGOTIATING | version/authentication/role-capability negotiation fails | CLOSED without grants or activation |
| NEGOTIATING | fresh authorized | ACTIVE via centralized activate_attachment exactly once |
| NEGOTIATING | named reconnect requested | PROVISIONAL with no operations/subscriptions/streams/effectful grants |
| PROVISIONAL | nonce consume wins and every binding matches | ACTIVE via centralized activate_attachment exactly once |
| PROVISIONAL | concurrent nonce consume loses/rejects/expires | ReconnectResult(false), CLOSED, revoke provisional state |
| PROVISIONAL | Request arrives | PROVISIONAL; FAILED_PRECONDITION response, no admission |
| ACTIVE | duplicate ReconnectAccept or second activation attempt | CLOSED protocol violation; activation side effects remain exactly once |
| ACTIVE | drain initiated before new admission fence | DRAINING; existing work follows request/stream matrices |
| DRAINING | new Request/Subscribe/StreamOpen | DRAINING; reject without admission |
| DRAINING | detach/timeout/OWNED fence | CLOSED |
| ANY | fatal violation/transport loss | CLOSED |

## Request transition and cancellation matrix

| From | Event/race | To/action |
|---|---|---|
| ABSENT | valid unique Request on ACTIVE attachment passes all authorization gates | ACTIVE request; reserve quota before handler admission |
| ABSENT | Request on PROVISIONAL or DRAINING attachment | ABSENT; correlated FAILED_PRECONDITION or UNAVAILABLE, committed=false |
| ACTIVE uncommitted | Cancel dequeued while deadline has not elapsed | TERMINAL CANCELLED; handler is fenced from commit |
| ACTIVE uncommitted | deadline is elapsed when timer or Cancel is dequeued | TERMINAL DEADLINE_EXCEEDED; deadline deterministically precedes Cancel |
| ACTIVE uncommitted | handler commit/snapshot fence linearizes first | COMMITTED; cancellation and deadline can no longer replace result |
| COMMITTED | Cancel/deadline races with handler completion | TERMINAL real result committed=true |
| ACTIVE uncommitted | handler fails before commit | TERMINAL exact handler Error committed=false |
| ACTIVE query | immutable snapshot fence succeeds | TERMINAL exact result committed=true |
| ACTIVE mutation | authoritative mutation commit fence succeeds | TERMINAL exact result committed=true |
| TERMINAL | late Cancel/deadline/handler result | TERMINAL unchanged; ignore and audit |
| ACTIVE at handoff | operation row says transfer | serialize one request hash/deadline/commit state; otherwise complete-or-abort before transfer |

## Stream transition matrix

| From | Event/race | To/action |
|---|---|---|
| ABSENT | authorized unique StreamOpen reserves quota | OPENING |
| OPENING | first StreamAccept | OPEN; initial credit installed once |
| OPEN or direction-open half-closed | legal in-direction Data | same state; checked offset/sent counters advance atomically |
| OPEN, either half-closed, or FINISHING | legal opposite-direction Credit | same state; checked granted counter advances atomically |
| OPEN | first local HalfClose | LOCAL_HALF_CLOSED |
| OPEN | first remote HalfClose | REMOTE_HALF_CLOSED |
| LOCAL_HALF_CLOSED or REMOTE_HALF_CLOSED | duplicate same-direction HalfClose | same state; idempotent |
| LOCAL_HALF_CLOSED or REMOTE_HALF_CLOSED | first opposite HalfClose on port/terminal/event stream | FINISHING; no further Data |
| OPEN or legal half-closed | blob sender Finish with exact length+digest | FINISHING; Finish acts as sender half-close |
| FINISHING | receiver validates/finalizes then Complete linearizes | COMPLETE |
| any nonterminal | Abort/error/timeout linearizes before Complete | ABORTED; Abort wins over concurrent Data/Credit/HalfClose/Finish |
| FINISHING | Complete linearizes before Abort | COMPLETE; later Abort is tombstoned |
| OPEN or half-closed | Finish races with HalfClose | valid Finish linearizes to FINISHING; same-direction HalfClose becomes idempotent |
| OPENING or later | duplicate StreamAccept | ABORTED with CONFLICT |
| COMPLETE or ABORTED | bounded late stream body | terminal unchanged; ignore and audit tombstone |
| unknown stream_id | non-Open stream body | one NOT_FOUND StreamAbort; allocate nothing |

## Exhaustive stream body × state/direction matrix

| Body | Legal states | Legal sender | Success | Every other case |
|---|---|---|---|---|
| StreamOpen | ABSENT only | either endpoint if purpose authorization and direction agree | OPENING | known ID => ALREADY_EXISTS StreamAbort |
| StreamAccept | OPENING only | StreamOpen receiver only | OPEN | other state/duplicate => CONFLICT StreamAbort |
| StreamData | OPEN or half-closed with sender direction still open | declared sender only | state preserved; offset/sent advance | otherwise FAILED_PRECONDITION StreamAbort |
| StreamCredit | OPEN, either half-closed, or FINISHING | declared data receiver only | state preserved; granted advances | otherwise FAILED_PRECONDITION StreamAbort |
| StreamHalfClose | OPEN or half-closed | named direction owner only | first close changes state; duplicate same direction preserves | otherwise FAILED_PRECONDITION StreamAbort |
| StreamFinish | OPEN or half-closed with blob sender direction open | blob sender only | FINISHING | wrong purpose/direction/state => FAILED_PRECONDITION StreamAbort |
| StreamComplete | FINISHING only after verified finalization | blob receiver only | COMPLETE | otherwise FAILED_PRECONDITION StreamAbort |
| StreamAbort | any known nonterminal | either endpoint | ABORTED | terminal tombstone => ignore+audit; unknown ID => one NOT_FOUND abort |

## Server handoff transition and race matrix

| From | Event/race | To/action |
|---|---|---|
| OWNING | old holds exclusive owner lock; Drain+quiesce at frame boundary | PREPARE record sequence n fsynced; old remains sole reader/writer |
| PREPARE | replacement validates manifest, state digest, FD bijection, and nonce joins | RESTORED; no reader/writer activation |
| RESTORED | replacement fsyncs READY ownership record for epoch e+1 | READY; replacement still barred by old owner lock |
| READY | old validates exact READY record | old fsyncs COMMIT(e+1,new_process_epoch), permanently disables old readers/writers, then releases owner lock |
| COMMIT | matching replacement acquires exclusive owner lock and rereads durable COMMIT | replacement may become sole reader/writer |
| COMMIT | replacement fsyncs OWNED record before acknowledgment | OWNED; old closes duplicate FDs after matching acknowledgment |
| before COMMIT | validation failure, timeout, or replacement crash | ABORT fsynced; old discards replacement duplicates and resumes queues |
| old crash before COMMIT | owner lock releases but durable phase is PREPARE/READY | replacement closes transferred FDs; clients reconnect to new logical server identity |
| old crash after COMMIT fsync | old I/O fence is durable and owner lock releases | only named new_process_epoch may acquire lock and recover COMMIT to OWNED |
| new crash before COMMIT | old still owns lock and COMMIT absent | old ABORTs and resumes |
| new crash after COMMIT before OWNED | old is fenced forever | transferred FDs close; recovery records failure and clients reconnect; no old resume |
| new crash after OWNED | ordinary owner crash | owner lock releases; clients reconnect; old remains fenced |
| any phase | ownership record epoch/process/digest/sequence mismatch or nonmonotonic phase | fail closed; neither process reads/writes transferred Link sockets |
| manifest validation | transferable nonce join | each nonce is unique and references exactly one manifest attachment whose client ID, role, session and principal byte-match the issue/binding |
| manifest validation | orphan/duplicate nonce or principal mismatch | reject PREPARE; old retains or invalidates nonce, never transfers it |

## Default-deny role × capability grant matrix

| Capability | ROLE_AUTOMATION | ROLE_FULL_APP | ROLE_TERMINAL_CONTROL | ROLE_TERMINAL_OBSERVE |
|---|---|---|---|---|
| `CAPABILITY_ARTIFACT_RECEIVE` | deny | grant | deny | deny |
| `CAPABILITY_BROWSER_OPEN` | grant | grant | deny | deny |
| `CAPABILITY_CLIENT_CONTROL_PLANE` | deny | grant | deny | deny |
| `CAPABILITY_CLIPBOARD_READ_MEDIA` | deny | grant | deny | deny |
| `CAPABILITY_CLIPBOARD_READ_TEXT` | deny | grant | deny | deny |
| `CAPABILITY_CLIPBOARD_WRITE_MEDIA` | deny | grant | deny | deny |
| `CAPABILITY_CLIPBOARD_WRITE_TEXT` | deny | grant | deny | deny |
| `CAPABILITY_PORT_MAP_LOOPBACK` | deny | grant | deny | deny |
| `CAPABILITY_RUNTIME_MUTATE` | grant | grant | deny | deny |
| `CAPABILITY_RUNTIME_QUERY` | grant | grant | grant | deny |
| `CAPABILITY_SESSION_MANAGE` | grant | grant | deny | deny |
| `CAPABILITY_STATE_SUBSCRIBE` | grant | grant | grant | grant |
| `CAPABILITY_TERMINAL_INPUT` | grant | grant | grant | deny |
| `CAPABILITY_TERMINAL_READ` | grant | grant | grant | grant |
| `CAPABILITY_UPDATE_ACTIVATE_REQUEST` | grant | grant | deny | deny |
| `CAPABILITY_UPDATE_STAGE` | grant | grant | deny | deny |

Capabilities are non-delegable. Revocation cancels owned requests/streams/mappings. Operation authorization is the conjunction of ACTIVE attachment state, the operation row's allowed role, its currently granted required capability, and its role-domain grant; every missing conjunct denies. In particular, AUTOMATION's broad runtime capability never grants FULL_APP-only title or notification operations.

### Role × domain grants

| Role | Exact domains |
|---|---|
| `ROLE_AUTOMATION` | `DOMAIN_SESSION`, `DOMAIN_WORKSPACES`, `DOMAIN_TABS`, `DOMAIN_PANES`, `DOMAIN_TERMINALS`, `DOMAIN_PROCESSES`, `DOMAIN_RESOURCES`, `DOMAIN_LIFECYCLE`, `DOMAIN_ATTENTION`, `DOMAIN_PEER_CATALOG`, `DOMAIN_UPDATE_STATUS`, `DOMAIN_PORT_CATALOG`, `DOMAIN_INTEGRATIONS`, `DOMAIN_PLUGINS`, `DOMAIN_AGENTS` |
| `ROLE_FULL_APP` | `DOMAIN_SESSION`, `DOMAIN_WORKSPACES`, `DOMAIN_TABS`, `DOMAIN_PANES`, `DOMAIN_TERMINALS`, `DOMAIN_PROCESSES`, `DOMAIN_RESOURCES`, `DOMAIN_LIFECYCLE`, `DOMAIN_ATTENTION`, `DOMAIN_PEER_CATALOG`, `DOMAIN_UPDATE_STATUS`, `DOMAIN_PORT_CATALOG`, `DOMAIN_INTEGRATIONS`, `DOMAIN_PLUGINS`, `DOMAIN_AGENTS`, `DOMAIN_PRESENTATION_EFFECTS` |
| `ROLE_TERMINAL_CONTROL` | `DOMAIN_SESSION`, `DOMAIN_WORKSPACES`, `DOMAIN_TABS`, `DOMAIN_PANES`, `DOMAIN_TERMINALS`, `DOMAIN_AGENTS` |
| `ROLE_TERMINAL_OBSERVE` | `DOMAIN_SESSION`, `DOMAIN_PANES`, `DOMAIN_TERMINALS` |

### Role × stream-purpose grants

| Role | Exact stream purposes |
|---|---|
| `ROLE_AUTOMATION` | `artifact`, `terminal_input`, `terminal_output`, `event_feed` |
| `ROLE_FULL_APP` | `port_connect`, `clipboard_blob`, `file_object`, `artifact`, `graphics_blob`, `terminal_input`, `terminal_output`, `event_feed` |
| `ROLE_TERMINAL_CONTROL` | `terminal_input`, `terminal_output`, `event_feed` |
| `ROLE_TERMINAL_OBSERVE` | `terminal_output`, `event_feed` |

### Stream purpose × direction authorization

| Purpose | Direction | Allowed roles | Required capability |
|---|---|---|---|
| `port_connect` | `BIDIRECTIONAL` | `ROLE_FULL_APP` | `CAPABILITY_PORT_MAP_LOOPBACK` |
| `clipboard_blob` | `CLIENT_TO_SERVER` | `ROLE_FULL_APP` | `CAPABILITY_CLIPBOARD_WRITE_MEDIA` |
| `clipboard_blob` | `SERVER_TO_CLIENT` | `ROLE_FULL_APP` | `CAPABILITY_CLIPBOARD_READ_MEDIA` |
| `file_object` | `SERVER_TO_CLIENT` | `ROLE_FULL_APP` | `CAPABILITY_ARTIFACT_RECEIVE` |
| `artifact` | `CLIENT_TO_SERVER` | `ROLE_FULL_APP, ROLE_AUTOMATION` | `CAPABILITY_UPDATE_STAGE` |
| `graphics_blob` | `SERVER_TO_CLIENT` | `ROLE_FULL_APP` | `CAPABILITY_ARTIFACT_RECEIVE` |
| `terminal_input` | `CLIENT_TO_SERVER` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_AUTOMATION` | `CAPABILITY_TERMINAL_INPUT` |
| `terminal_output` | `SERVER_TO_CLIENT` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_TERMINAL_OBSERVE, ROLE_AUTOMATION` | `CAPABILITY_TERMINAL_READ` |
| `event_feed` | `SERVER_TO_CLIENT` | `ROLE_FULL_APP, ROLE_TERMINAL_CONTROL, ROLE_TERMINAL_OBSERVE, ROLE_AUTOMATION` | `CAPABILITY_STATE_SUBSCRIBE` |

Stream authorization requires the ACTIVE attachment, an allowed role, the exact currently granted capability, and the role's stream-purpose grant. Every other role/purpose/direction combination denies before allocation.

## Every variable field and aggregate bound

All arithmetic is checked and admission rejects before allocation. Defaults below are normative unless an exact override is listed.

| Field | Kind | Bound |
|---|---|---|
| `.axis.link.v1.ApiOperationAuthority.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiOperationAuthority.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiOperationAuthority.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiOperationAuthority.target_attachment_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.ApiResultResponsePong.version` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultResponseWorkspaceList.workspaces` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultResponseWorktreeRemoved.path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultResponseWorktreeRemoved.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultResponseTabList.tabs` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultResponseAgentStarted.argv` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultResponseAgentList.agents` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultResponsePaneList.panes` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultResponseOutputMatched.matched_line` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultResponseOutputMatched.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultResponseAttentionList.items` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultResponseAgentManifestReload.manifests` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultResponseAgentManifestStatus.last_result` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultResponseAgentManifestStatus.manifests` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultResponsePluginList.plugins` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultResponsePluginUnlinked.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultResponsePluginActionList.actions` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultResponsePluginLogList.logs` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultResponsePluginPaneClosed.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultResponseConfigReload.diagnostics` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiRequestAgentReadParams.target` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAgentRenameParams.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAgentRenameParams.target` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAgentSendParams.target` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAgentSendParams.text` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAgentStartParams.argv` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiRequestAgentStartParams.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAgentStartParams.env` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiRequestAgentStartParams.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAgentStartParams.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAgentStartParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAgentTarget.target` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAttentionClearParams.key` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAttentionClearParams.source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAttentionRaiseParams.body` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAttentionRaiseParams.key` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAttentionRaiseParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAttentionRaiseParams.source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAttentionRaiseParams.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAttentionRaiseParams.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestAttentionRaiseParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestBrowserOpenParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestBrowserOpenParams.url` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestClientWindowTitleSetParams.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchWorkspaceCreated.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchWorkspaceUpdated.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchWorkspaceClosed.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchWorkspaceRenamed.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchWorkspaceRenamed.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchWorkspaceMoved.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchWorkspaceFocused.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchTabCreated.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchTabCreated.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchTabClosed.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchTabRenamed.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchTabRenamed.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchTabMoved.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchTabFocused.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchPaneCreated.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchPaneCreated.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchPaneClosed.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchPaneFocused.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchPaneMoved.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchPaneOutputChanged.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchPaneExited.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchPaneAgentDetected.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchPaneAgentDetected.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventMatchPaneAgentStatusChanged.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestEventsSubscribeParams.subscriptions` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiRequestLayoutApplyParams.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestLayoutApplyParams.tab_label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestLayoutApplyParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestLayoutExportParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestLayoutExportParams.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestLayoutNodePane.command` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiRequestLayoutNodePane.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestLayoutNodePane.env` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiRequestLayoutNodePane.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestLayoutNodePane.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestLayoutSetSplitRatioParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestLayoutSetSplitRatioParams.path` | `Bool repeated` | maxItems=64 |
| `.axis.link.v1.ApiRequestLayoutSetSplitRatioParams.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestNotificationShowParams.body` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestNotificationShowParams.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestOutputMatchSubstring.value` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestOutputMatchRegex.value` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneClearAgentAuthorityParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneClearAgentAuthorityParams.source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneCurrentParams.caller_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneEdgesParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneFocusDirectionParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneLayoutParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneListParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneMoveDestinationTab.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneMoveDestinationTab.target_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneMoveDestinationNewTab.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneMoveDestinationNewTab.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneMoveDestinationNewWorkspace.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneMoveDestinationNewWorkspace.tab_label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneMoveParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneNeighborParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneProcessInfoParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReadParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReleaseAgentParams.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReleaseAgentParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReleaseAgentParams.source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneRenameParams.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneRenameParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentParams.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentParams.agent_session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentParams.agent_session_path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentParams.custom_status` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentParams.message` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentParams.source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentSessionParams.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentSessionParams.agent_session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentSessionParams.agent_session_path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentSessionParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentSessionParams.session_start_source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportAgentSessionParams.source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportMetadataParams.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportMetadataParams.applies_to_source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportMetadataParams.custom_status` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportMetadataParams.display_agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportMetadataParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportMetadataParams.source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneReportMetadataParams.state_labels` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiRequestPaneReportMetadataParams.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneResizeParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSendInputParams.keys` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSendInputParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSendInputParams.text` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSendKeysParams.keys` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSendKeysParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSendTextParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSendTextParams.text` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSplitParams.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSplitParams.env` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiRequestPaneSplitParams.target_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSplitParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSwapParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSwapParams.source_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneSwapParams.target_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneTarget.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneTcpListenerResolveParams.listener_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneTcpListenerResolveParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneTcpListenersParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneWaitForOutputParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPaneZoomParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginActionInvokeParams.action_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginActionInvokeParams.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginActionListParams.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.clicked_url` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.correlation_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.focused_pane_agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.focused_pane_cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.invocation_source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.link_handler_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.selected_text` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.tab_label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.workspace_cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginInvocationContext.workspace_label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginLinkParams.path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginListParams.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginLogListParams.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginPaneCloseParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginPaneFocusParams.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginPaneOpenParams.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginPaneOpenParams.entrypoint` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginPaneOpenParams.env` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiRequestPluginPaneOpenParams.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginPaneOpenParams.target_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginPaneOpenParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginSetEnabledParams.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginSourceInfo.managed_path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginSourceInfo.owner` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginSourceInfo.repo` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginSourceInfo.requested_ref` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginSourceInfo.resolved_commit` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginSourceInfo.subdir` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestPluginUnlinkParams.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestServerLiveHandoffParams.expected_version` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestSubscriptionPaneOutputMatched.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestSubscriptionPaneAgentStatusChanged.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestSubscriptionPaneScrollChanged.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestTabCreateParams.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestTabCreateParams.env` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiRequestTabCreateParams.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestTabCreateParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestTabListParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestTabMoveParams.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestTabRenameParams.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestTabRenameParams.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestTabTarget.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceCandidatesParams.roots` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceCreateParams.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceCreateParams.env` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiRequestWorkspaceCreateParams.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceExtendParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceMoveParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceRenameParams.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceRenameParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceTarget.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceWorktreeInfo.checkout_path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceWorktreeInfo.repo_key` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceWorktreeInfo.repo_name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorkspaceWorktreeInfo.repo_root` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeCreateParams.base` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeCreateParams.branch` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeCreateParams.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeCreateParams.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeCreateParams.path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeCreateParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeListParams.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeListParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeOpenParams.branch` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeOpenParams.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeOpenParams.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeOpenParams.path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeOpenParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiRequestWorktreeRemoveParams.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentInfo.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentInfo.custom_status` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentInfo.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentInfo.display_agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentInfo.foreground_cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentInfo.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentInfo.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentInfo.state_labels` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultAgentInfo.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentInfo.terminal_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentInfo.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentInfo.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentManifestInfo.active_version` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentManifestInfo.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentManifestInfo.cached_remote_version` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentManifestInfo.remote_update_error` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentManifestInfo.remote_update_result` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentManifestInfo.source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentManifestInfo.source_kind` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentManifestInfo.warning` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentSessionInfo.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentSessionInfo.source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAgentSessionInfo.value` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAttentionItem.body` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAttentionItem.key` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAttentionItem.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAttentionItem.source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAttentionItem.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAttentionItem.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultAttentionItem.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataWorkspaceClosed.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataWorkspaceRenamed.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataWorkspaceRenamed.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataWorkspaceMoved.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataWorkspaceMoved.workspaces` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultEventDataWorkspaceFocused.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataWorkspaceResourcesChanged.action` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataWorkspacePinChanged.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataWorkspaceLifecycleChanged.reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataWorkspaceLifecycleChanged.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataWorktreeRemoved.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataTabClosed.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataTabClosed.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataTabRenamed.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataTabRenamed.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataTabRenamed.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataTabMoved.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataTabMoved.tabs` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultEventDataTabMoved.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataTabFocused.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataTabFocused.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneClosed.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneClosed.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneFocused.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneFocused.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneMoved.closed_tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneMoved.closed_workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneMoved.previous_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneMoved.previous_tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneMoved.previous_workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneOutputChanged.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneOutputChanged.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneExited.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneExited.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneAgentDetected.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneAgentDetected.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneAgentDetected.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneAgentStatusChanged.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneAgentStatusChanged.custom_status` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneAgentStatusChanged.display_agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneAgentStatusChanged.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneAgentStatusChanged.state_labels` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultEventDataPaneAgentStatusChanged.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneAgentStatusChanged.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneTcpListenersChanged.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultEventDataPaneTcpListenersChanged.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.actions` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.build` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.description` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.events` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.link_handlers` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.manifest_path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.min_axis_version` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.panes` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.platforms` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.plugin_root` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.version` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultInstalledPluginInfo.warnings` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultIntegrationInstallResult.messages` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultIntegrationUninstallResult.messages` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultLayoutDescription.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultLayoutDescription.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultLayoutDescription.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultLayoutNodePane.command` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultLayoutNodePane.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultLayoutNodePane.env` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultLayoutNodePane.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultLayoutNodePane.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneEdgesResult.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneFocusDirectionResult.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneFocusDirectionResult.source_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneInfo.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneInfo.custom_status` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneInfo.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneInfo.display_agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneInfo.foreground_cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneInfo.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneInfo.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneInfo.state_labels` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPaneInfo.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneInfo.terminal_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneInfo.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneInfo.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneLayoutPane.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneLayoutSnapshot.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneLayoutSnapshot.panes` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPaneLayoutSnapshot.splits` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPaneLayoutSnapshot.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneLayoutSnapshot.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneLayoutSplit.id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneMoveResult.closed_tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneMoveResult.closed_workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneMoveResult.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneMoveResult.previous_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneMoveResult.previous_tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneMoveResult.previous_workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneNeighborResult.neighbor_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneNeighborResult.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneProcess.executable` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneProcessInfo.foreground_processes` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPaneProcessInfo.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneProcessInfo.processes` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPaneProcessInfo.tty` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneProcessInfoProcess.argv` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneProcessInfoProcess.argv0` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneProcessInfoProcess.cmdline` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneProcessInfoProcess.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneProcessInfoProcess.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneReadResult.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneReadResult.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneReadResult.text` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneReadResult.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneResizeResult.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneResizeResult.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneSwapResult.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneSwapResult.source_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneSwapResult.target_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneTcpDialEndpoint.address` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneTcpListener.id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneTcpListenerSnapshot.listeners` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPaneTcpListenerSnapshot.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneZoomResult.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPaneZoomResult.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginActionInfo.action_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginActionInfo.command` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginActionInfo.contexts` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPluginActionInfo.description` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginActionInfo.platforms` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPluginActionInfo.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginActionInfo.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginCommandLogInfo.action_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginCommandLogInfo.command` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginCommandLogInfo.error` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginCommandLogInfo.event` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginCommandLogInfo.log_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginCommandLogInfo.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginCommandLogInfo.stderr` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginCommandLogInfo.stdout` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.clicked_url` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.correlation_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.focused_pane_agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.focused_pane_cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.invocation_source` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.link_handler_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.selected_text` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.tab_label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.workspace_cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginInvocationContext.workspace_label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestAction.command` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestAction.contexts` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPluginManifestAction.description` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestAction.id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestAction.platforms` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPluginManifestAction.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestBuild.command` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestBuild.platforms` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPluginManifestEventHook.command` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestEventHook.on` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestEventHook.platforms` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPluginManifestLinkHandler.action` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestLinkHandler.id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestLinkHandler.pattern` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestLinkHandler.platforms` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPluginManifestLinkHandler.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestPane.command` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestPane.description` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestPane.id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginManifestPane.platforms` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultPluginManifestPane.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginPaneInfo.entrypoint` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginPaneInfo.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginSourceInfo.managed_path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginSourceInfo.owner` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginSourceInfo.repo` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginSourceInfo.requested_ref` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginSourceInfo.resolved_commit` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultPluginSourceInfo.subdir` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultServerCapabilities.methods` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ApiResultSessionSnapshot.agents` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultSessionSnapshot.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultSessionSnapshot.focused_tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultSessionSnapshot.focused_workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultSessionSnapshot.layouts` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultSessionSnapshot.panes` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultSessionSnapshot.tabs` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultSessionSnapshot.version` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultSessionSnapshot.workspaces` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ApiResultTabInfo.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultTabInfo.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultTabInfo.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceCandidate.path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceCandidate.suggested_name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceInfo.active_tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceInfo.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceInfo.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceLifecycle.preservation_reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceResources.cgroup` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceResources.placement_error` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceResources.reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceResources.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceWorktreeInfo.checkout_path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceWorktreeInfo.repo_key` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceWorktreeInfo.repo_name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorkspaceWorktreeInfo.repo_root` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorktreeInfo.branch` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorktreeInfo.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorktreeInfo.open_workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorktreeInfo.path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorktreeSourceInfo.repo_key` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorktreeSourceInfo.repo_name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorktreeSourceInfo.repo_root` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorktreeSourceInfo.source_checkout_path` | `String` | maxBytes=4096 |
| `.axis.link.v1.ApiResultWorktreeSourceInfo.source_workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.Envelope.server_instance_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.Envelope.attachment_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.ProductIdentity.version` | `String` | maxBytes=4096 |
| `.axis.link.v1.ProductIdentity.build_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ProductIdentity.target_triple` | `String` | maxBytes=4096 |
| `.axis.link.v1.ProductIdentity.channel` | `String` | maxBytes=4096 |
| `.axis.link.v1.TransportPrincipal.windows_sid` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientHello.client_instance_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.ClientHello.supported_capabilities` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ClientHello.presentation_encodings` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ClientHello.connection_name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientHello.hostname` | `String` | maxBytes=4096 |
| `.axis.link.v1.ServerHello.process_epoch` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.ServerHello.session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ServerHello.granted_capabilities` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ReconnectProof.nonce` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.ReconnectProof.session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ReconnectProof.destination_server_lineage` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.ReconnectProof.target_context_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ReconnectNonceIssue.nonce` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.ReconnectNonceIssue.client_instance_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.ReconnectNonceIssue.session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ReconnectNonceIssue.destination_server_lineage` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.ReconnectNonceIssue.target_context_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.TransferableReconnectNonce.issuer_attachment_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.CapabilityGrant.capabilities` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.CapabilityRevoke.capabilities` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.CapabilityRevoke.reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.Drain.reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.Drain.destination_server_lineage` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.DrainReady.active_request_ids` | `Uint64 repeated` | maxItems=64 |
| `.axis.link.v1.DrainReady.active_stream_ids` | `Uint64 repeated` | maxItems=64 |
| `.axis.link.v1.Detach.reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.Close.detail` | `String` | maxBytes=1024 |
| `.axis.link.v1.Error.detail` | `String` | maxBytes=1024 |
| `.axis.link.v1.Request.idempotency_key` | `Bytes` | maxBytes=64, minBytes=1 |
| `.axis.link.v1.ResourceSelector.session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceSelector.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceSelector.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceSelector.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceSelector.agent_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceSelector.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceSelector.integration_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceSelector.worktree_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceSelector.cursor` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceMutation.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceMutation.destination_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceMutation.root` | `String` | maxBytes=4096 |
| `.axis.link.v1.TextInput.text` | `String` | maxBytes=4096 |
| `.axis.link.v1.BinaryInput.data` | `Bytes` | maxBytes=65536 |
| `.axis.link.v1.PaneInput.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneInput.raw_bytes` | `Bytes` | maxBytes=65536 |
| `.axis.link.v1.PaneInput.events` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PaneResize.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentExplainArguments.target` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceCandidatesArguments.roots` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.WorktreeListArguments.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeListArguments.cwd` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneMove.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneMove.destination_tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneSplit.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneSplit.working_directory_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WaitPredicate.pattern` | `String` | maxBytes=4096 |
| `.axis.link.v1.LayoutSpec.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.LayoutSpec.nodes` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.LayoutNode.node_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.LayoutNode.parent_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.LayoutNode.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.RatioInput.node_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.BrowserTarget.url` | `String` | maxBytes=16384 |
| `.axis.link.v1.BrowserTarget.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.BrowserTarget.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.BrowserTarget.target_attachment_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.ClipboardRequest.object_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClipboardRequest.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClipboardRequest.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClipboardRequest.target_attachment_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.ClipboardOffer.object_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClipboardOffer.media_type` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClipboardOffer.sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.ClipboardOffer.text` | `String` | maxBytes=4096 |
| `.axis.link.v1.PortOperation.listener_id` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.PortPublish.local_address` | `String` | maxBytes=4096 |
| `.axis.link.v1.IntegrationSpec.integration_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.IntegrationSpec.version` | `String` | maxBytes=4096 |
| `.axis.link.v1.PluginSpec.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PluginSpec.action_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PluginSpec.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentSpec.agent_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentSpec.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentSpec.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentSpec.text` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentSpec.session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeSpec.worktree_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeSpec.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeSpec.repository_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeSpec.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeSpec.branch` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourcePolicy.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateRequest.staged_object_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.EventSubscription.domains` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.ConnectionSpec.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ConnectionSpec.target` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentRuleEvidence.contains` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.AgentRuleEvidence.regex` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.AgentRuleEvidence.line_regex` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.AgentRuleEvidence.region_preview` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentMatchedRule.id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentMatchedRule.region` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentEvaluatedRule.id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentEvaluatedRule.region` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentExplainResult.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentExplainResult.manifest_source` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentExplainResult.manifest_version` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentExplainResult.cached_remote_version` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentExplainResult.remote_update_status` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentExplainResult.remote_update_error` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentExplainResult.skipped_update_reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentExplainResult.fallback_reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentExplainResult.warning` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentExplainResult.evaluated_rules` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.AgentExplainResult.screen_detection_skip_reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentManifestInfo.agent` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentManifestInfo.source` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentManifestInfo.source_kind` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentManifestInfo.active_version` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentManifestInfo.cached_remote_version` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentManifestInfo.remote_update_result` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentManifestInfo.remote_update_error` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentManifestInfo.warning` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentManifestReloadResult.manifests` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.AgentManifestStatusResult.last_result` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentManifestStatusResult.manifests` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ConfigReloadResult.diagnostics` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.LinkInspection.server_instance_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.LinkInspection.process_epoch` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.LinkInspection.session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.CapabilityCatalog.supported` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.CapabilityCatalog.granted` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.LinkDomainCatalog.domains` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.LinkStreamCatalog.streams` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ObservabilityCatalog.events` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.LinkDoctorReport.checks` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.LinkDoctorReport.failures` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HostSessionRecord.session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostSessionRecord.root` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostSessionCandidate.suggested_name` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostSessionCandidate.root` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostSessionCapabilities.host` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.HostSessionCapabilities.session` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.HostSessionListResult.sessions` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HostSessionListResult.candidates` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HostWorkspaceProjection.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostWorkspaceProjection.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostAgentProjection.agent_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostAgentProjection.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostAgentProjection.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostAgentProjection.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostAgentProjection.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostSessionProjection.session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostSessionProjection.workspaces` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HostSessionProjection.activities` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HostSessionDiagnostic.session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostSessionDiagnostic.detail` | `String` | maxBytes=4096 |
| `.axis.link.v1.HostSessionCatalogResult.sessions` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HostSessionCatalogResult.diagnostics` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.TextResult.text` | `String` | maxBytes=4096 |
| `.axis.link.v1.BinaryResult.data` | `Bytes` | maxBytes=1048576 |
| `.axis.link.v1.ResourceRecord.id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceRecord.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceRecord.parent_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceRecord.status` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceList.items` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ResourceList.next_cursor` | `String` | maxBytes=4096 |
| `.axis.link.v1.SessionState.session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.SessionState.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.SessionState.focused_workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceState.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceState.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceState.focused_tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceState.lifecycle` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceCatalogState.workspaces` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.WorkspaceCatalogState.worktrees` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.TabState.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.TabState.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.TabState.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.TabState.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.TabCatalogState.tabs` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PaneState.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneState.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneState.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneState.status` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneState.agent_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneState.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneCatalogState.panes` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PaneLayoutLeaf.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneLayoutLeaf.path` | `Bool repeated` | maxItems=16 |
| `.axis.link.v1.PaneLayoutBranch.node_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneLayoutBranch.path` | `Bool repeated` | maxItems=16 |
| `.axis.link.v1.PaneLayoutSplit.node_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneLayoutSplit.path` | `Bool repeated` | maxItems=16 |
| `.axis.link.v1.PaneLayoutState.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneLayoutState.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneLayoutState.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneLayoutState.panes` | `Message repeated` | maxItems=24 |
| `.axis.link.v1.PaneLayoutState.splits` | `Message repeated` | maxItems=23 |
| `.axis.link.v1.PaneLayoutState.zoomed_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneNeighborResult.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneNeighborResult.neighbor_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneEdgesResult.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneFocusDirectionResult.reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneFocusDirectionResult.source_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneFocusDirectionResult.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneResizeResult.reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneResizeResult.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PaneResizeResult.focused_pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.TerminalState.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.TerminalCatalogState.terminals` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ProcessState.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ProcessState.executable` | `String` | maxBytes=4096 |
| `.axis.link.v1.ProcessState.status` | `String` | maxBytes=4096 |
| `.axis.link.v1.ProcessCatalogState.processes` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ResourceState.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ResourceCatalogState.workspaces` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.LifecycleState.owner_process_epoch` | `String` | maxBytes=4096 |
| `.axis.link.v1.AttentionItem.attention_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AttentionItem.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AttentionItem.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AttentionItem.level` | `String` | maxBytes=4096 |
| `.axis.link.v1.AttentionItem.summary` | `String` | maxBytes=4096 |
| `.axis.link.v1.AttentionState.items` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PeerState.attachment_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.PeerState.client_instance_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.PeerState.capabilities` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.PeerCatalogState.peers` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.UpdateStatusState.activated_sequences` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ActivatedSequence.channel` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeState.worktree_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeState.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeState.repository_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeState.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeState.branch` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeState.status` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeSourceInfo.repo_key` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeSourceInfo.repo_name` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeSourceInfo.repo_root` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeSourceInfo.source_checkout_path` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeSourceInfo.source_workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeInfo.path` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeInfo.branch` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeInfo.open_workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeInfo.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorktreeListResult.worktrees` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.WorkspaceCandidate.path` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceCandidate.suggested_name` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceCandidatesResult.candidates` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.WorkspaceLifecycleRecord.preservation_reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceResourcesResult.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceResourcesResult.reason` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceResourcesResult.placement_error` | `String` | maxBytes=4096 |
| `.axis.link.v1.WorkspaceResourcesResult.cgroup` | `String` | maxBytes=4096 |
| `.axis.link.v1.IntegrationState.integration_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.IntegrationState.version` | `String` | maxBytes=4096 |
| `.axis.link.v1.IntegrationCatalogState.integrations` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PluginState.plugin_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PluginState.version` | `String` | maxBytes=4096 |
| `.axis.link.v1.PluginState.status` | `String` | maxBytes=4096 |
| `.axis.link.v1.PluginCatalogState.plugins` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.AgentState.agent_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentState.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentState.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentState.status` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentState.session_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.AgentCatalogState.agents` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PresentationEffectsState.window_title` | `String` | maxBytes=4096 |
| `.axis.link.v1.PresentationEffectsState.prefix_input_source` | `String` | maxBytes=4096 |
| `.axis.link.v1.PresentationEffectsState.sound_config_revision` | `String` | maxBytes=4096 |
| `.axis.link.v1.PresentationEffectsState.notifications` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.WorkspaceDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.WorkspaceDelta.removed_ids` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.WorkspaceDelta.worktrees_upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.WorkspaceDelta.removed_worktree_ids` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.TabDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.TabDelta.removed_ids` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.PaneDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PaneDelta.removed_ids` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.TerminalDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.TerminalDelta.removed_pane_ids` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ProcessDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ProcessDelta.removed_pane_ids` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.ResourceDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ResourceDelta.removed_workspace_ids` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.AttentionDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.AttentionDelta.removed_ids` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.PeerDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PeerDelta.removed_attachment_ids` | `Bytes repeated` | maxItems=64, maxBytes=16, minBytes=16 |
| `.axis.link.v1.IntegrationDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.IntegrationDelta.removed_ids` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.PluginDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PluginDelta.removed_ids` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.AgentDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.AgentDelta.removed_ids` | `String repeated` | maxItems=64, maxBytes=4096 |
| `.axis.link.v1.PortConnectPurpose.listener_id` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.ClipboardBlobPurpose.object_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClipboardBlobPurpose.media_type` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClipboardBlobPurpose.sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.FileObjectPurpose.object_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.FileObjectPurpose.media_type` | `String` | maxBytes=4096 |
| `.axis.link.v1.FileObjectPurpose.sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.ArtifactPurpose.object_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.GraphicsBlobPurpose.object_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.GraphicsBlobPurpose.sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.TerminalInputPurpose.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.TerminalOutputPurpose.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.EventFeedPurpose.domains` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.StreamData.data` | `Bytes` | maxBytes=65536 |
| `.axis.link.v1.StreamFinish.sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.PresentationBaseline.ansi` | `Bytes` | maxBytes=1048576 |
| `.axis.link.v1.PresentationBaseline.graphics` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PresentationFrame.ansi` | `Bytes` | maxBytes=1048576 |
| `.axis.link.v1.PresentationFrame.graphics` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.SemanticGrid.cells` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.SemanticPatch.runs` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.CellRun.cells` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.Cell.text` | `String` | maxBytes=4096 |
| `.axis.link.v1.Cursor.shape` | `String` | maxBytes=4096 |
| `.axis.link.v1.GraphicPlacement.object_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.InputBatch.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.InputBatch.events` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.KeyEvent.key` | `String` | maxBytes=4096 |
| `.axis.link.v1.MouseEvent.action` | `String` | maxBytes=4096 |
| `.axis.link.v1.PasteEvent.text` | `String` | maxBytes=4096 |
| `.axis.link.v1.RawInput.data` | `Bytes` | maxBytes=65536 |
| `.axis.link.v1.TerminalAttach.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.TerminalObserve.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.TerminalTakeover.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ScrollAttach.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.KeybindingConfig.revision` | `String` | maxBytes=4096 |
| `.axis.link.v1.InputSource.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.SoundConfig.revision` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientEffect.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientEffect.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientEffect.target_attachment_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.ClientControlPlaneResult.error` | `String` | maxBytes=1024 |
| `.axis.link.v1.ClientControlPlaneConnection.connection` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientControlPlaneCreateSession.connection` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientControlPlaneCreateSession.session` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientControlPlaneCreateSession.root` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientControlPlaneAddConnection.name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientControlPlaneAddConnection.target` | `String` | maxBytes=4096 |
| `.axis.link.v1.ControlPlaneSessionRef.connection` | `String` | maxBytes=4096 |
| `.axis.link.v1.ControlPlaneSessionRef.session` | `String` | maxBytes=4096 |
| `.axis.link.v1.ControlPlaneWorkspaceRef.connection` | `String` | maxBytes=4096 |
| `.axis.link.v1.ControlPlaneWorkspaceRef.session` | `String` | maxBytes=4096 |
| `.axis.link.v1.ControlPlaneWorkspaceRef.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ControlPlaneAgentRef.connection` | `String` | maxBytes=4096 |
| `.axis.link.v1.ControlPlaneAgentRef.session` | `String` | maxBytes=4096 |
| `.axis.link.v1.ControlPlaneAgentRef.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ControlPlaneAgentRef.tab_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ControlPlaneAgentRef.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ControlPlaneAgentRef.agent_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientConnectionView.id` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientSessionView.root` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientSessionCandidateView.connection` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientSessionCandidateView.suggested_name` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientSessionCandidateView.root` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientWorkspaceView.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientAgentView.label` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientAgentView.context` | `String` | maxBytes=4096 |
| `.axis.link.v1.ClientSessionCatalog.connections` | `Message repeated` | maxItems=4096 |
| `.axis.link.v1.ClientSessionCatalog.sessions` | `Message repeated` | maxItems=4096 |
| `.axis.link.v1.ClientSessionCatalog.session_candidates` | `Message repeated` | maxItems=4096 |
| `.axis.link.v1.ClientSessionCatalog.workspaces` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ClientSessionCatalog.agents` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.ClientSessionCatalog.runtime_snapshots` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.WindowTitle.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.Notification.title` | `String` | maxBytes=4096 |
| `.axis.link.v1.Notification.body` | `String` | maxBytes=4096 |
| `.axis.link.v1.Notification.level` | `String` | maxBytes=4096 |
| `.axis.link.v1.PortRecord.listener_id` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.PortRecord.local_address` | `String` | maxBytes=4096 |
| `.axis.link.v1.PortRecord.pane_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PortRecord.workspace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PortRecord.network_namespace_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.PortCatalogState.listeners` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PortCatalogDelta.upserted` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.PortCatalogDelta.removed_listener_ids` | `Bytes repeated` | maxItems=64, maxBytes=32, minBytes=32 |
| `.axis.link.v1.PortMapping.listener_id` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.PortMapping.status` | `String` | maxBytes=4096 |
| `.axis.link.v1.PortMapping.detail` | `String` | maxBytes=4096 |
| `.axis.link.v1.PortMappingState.mappings` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.StagedObject.object_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.StagedObject.sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.StagedObject.media_type` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateManifest.key_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateManifest.version` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateManifest.build_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateManifest.target_triple` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateManifest.sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.SignedUpdateManifest.manifest_protobuf` | `Bytes` | maxBytes=16384, minBytes=1 |
| `.axis.link.v1.SignedUpdateManifest.signatures` | `Message repeated` | maxItems=2 |
| `.axis.link.v1.UpdateSignature.key_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateSignature.signature` | `Bytes` | maxBytes=64, minBytes=64 |
| `.axis.link.v1.UpdateArtifactIdentity.object_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateArtifactIdentity.manifest_sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.UpdateArtifactIdentity.artifact_sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.UpdateArtifactIdentity.version` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateArtifactIdentity.verified_key_ids` | `String repeated` | maxItems=2, maxBytes=4096 |
| `.axis.link.v1.UpdateJournalRecord.transaction_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateJournalRecord.previous_record_sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.UpdateJournalRecord.signed_manifest_sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.UpdateTransaction.transaction_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateTransaction.staged_object_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.UpdateTransaction.participant_attachment_ids` | `Bytes repeated` | maxItems=32, maxBytes=16, minBytes=16 |
| `.axis.link.v1.HandoffAttachmentState.attachment_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.HandoffAttachmentState.client_instance_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.HandoffAttachmentState.capabilities` | `Enum repeated` | maxItems=64 |
| `.axis.link.v1.HandoffAttachmentState.subscriptions` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HandoffAttachmentState.decoder_partial_buffer` | `Bytes` | maxBytes=1048576 |
| `.axis.link.v1.HandoffAttachmentState.queued_envelopes` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HandoffAttachmentState.transferable_requests` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HandoffRequestState.request_payload_sha256` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.QueuedEnvelope.encoded_envelope` | `Bytes` | maxBytes=1048576 |
| `.axis.link.v1.HandoffFd.owner_id` | `String` | maxBytes=4096 |
| `.axis.link.v1.HandoffOwnershipRecord.server_instance_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.HandoffOwnershipRecord.old_process_epoch` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.HandoffOwnershipRecord.new_process_epoch` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.HandoffOwnershipRecord.state_digest` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.HandoffManifest.server_instance_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.HandoffManifest.old_process_epoch` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.HandoffManifest.new_process_epoch` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.HandoffManifest.attachments` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HandoffManifest.transferable_nonces` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HandoffManifest.state_digest` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.HandoffManifest.fds` | `Message repeated` | maxItems=64 |
| `.axis.link.v1.HandoffRestored.state_digest` | `Bytes` | maxBytes=32, minBytes=32 |
| `.axis.link.v1.ObservabilityEvent.attachment_id` | `Bytes` | maxBytes=16, minBytes=16 |
| `.axis.link.v1.ObservabilityEvent.outcome` | `String` | maxBytes=4096 |

### Queue, subscription, memory, disk, timeout, and server aggregate bounds

| Bound | Value | Unit | Exact enforcement |
|---|---:|---|---|
| `clients_per_server` | 32 | count | reject before attachment allocation |
| `requests_per_attachment` | 128 | count | RESOURCE_EXHAUSTED |
| `streams_per_attachment` | 64 | count | RESOURCE_EXHAUSTED |
| `ports_per_attachment` | 128 | count | RESOURCE_EXHAUSTED |
| `subscriptions_per_attachment` | 64 | count | RESOURCE_EXHAUSTED |
| `reliable_queue_messages` | 256 | count | reserve then slow-consumer close |
| `reliable_queue_bytes` | 2097152 | bytes | checked before enqueue |
| `control_reserve_messages` | 16 | count | hard-close if exhausted |
| `control_reserve_bytes` | 131072 | bytes | hard-close if exhausted |
| `inbound_memory_per_attachment` | 4194304 | bytes | reject before allocation |
| `server_inbound_memory` | 134217728 | bytes | reject before allocation |
| `presentation_slot` | 1048576 | bytes | latest one only |
| `default_stream_credit` | 262144 | bytes | additive checked counter |
| `state_delta_retention` | 512 | deltas/domain | resync after gap |
| `idempotency_entries_per_principal` | 1024 | count | 10 minute retention |
| `stream_tombstones_per_attachment` | 128 | count | oldest audited eviction |
| `clipboard_media_object` | 16777216 | bytes | abort before staging |
| `graphics_object` | 16777216 | bytes | abort before staging |
| `update_artifact_object` | 268435456 | bytes | abort before staging |
| `staged_bytes_per_attachment` | 268435456 | bytes | reject before allocation |
| `staged_bytes_per_server` | 1073741824 | bytes | reject before allocation |
| `staged_objects_per_attachment` | 64 | count | RESOURCE_EXHAUSTED |
| `staged_objects_per_server` | 256 | count | RESOURCE_EXHAUSTED |
| `reconnect_nonce_ttl` | 30000 | ms | atomic single-use consume |
| `request_deadline_cap` | 30000 | ms | cap at receipt |
| `stream_idle_timeout` | 30000 | ms | StreamAbort |
| `artifact_absolute_timeout` | 600000 | ms | StreamAbort |
| `slow_consumer_timeout` | 30000 | ms | close |
| `idle_ping` | 15000 | ms | one coalesced outstanding |
| `pong_timeout` | 45000 | ms | close |
| `metadata_aggregate` | 16384 | bytes | reject before decode/allocation |
| `pane_layout_max_depth` | 16 | nodes | reject before recursive descent |
| `pane_layout_max_nodes` | 47 | nodes | checked root walk: at most 24 leaves plus 23 splits |
| `pane_layout_max_panes` | 24 | panes | reject before list/tree materialization |

## State ownership table

| Owner | Location | Facts/services | Invariant |
|---|---|---|---|
| RuntimeState | server | session/workspaces/tabs/panes/terminal models/process/resource/lifecycle/attention/peer/update/ports | pure authoritative data |
| RuntimeServices | server process | PTYs/process observation/dispatch/requests/streams/leases/timers/storage | never in RuntimeState |
| ClientPresentationState | client attachment | mode/selection/modal/palette/layout/scroll/mouse/theme/keybindings/sound | never authoritative runtime |
| AttachmentRuntime | server per attachment | principal/role/capabilities/codec/queues/sequences/requests/streams/subscriptions/baselines | memory-only authority |

## Presentation encoding, baseline, and graphics table

| Encoding | Baseline | Frame | Recovery | Graphics |
|---|---|---|---|---|
| SEMANTIC_CELLS | complete SemanticGrid | SemanticPatch tied to dimensions/baseline | gap or resize requires baseline | Kitty metadata inline; bytes GRAPHICS_BLOB <=16 MiB |
| ANSI_BYTES | complete ANSI bytes | ANSI bytes tied to dimensions/baseline | gap or resize requires baseline | Kitty metadata inline; bytes GRAPHICS_BLOB <=16 MiB |

## Platform carrier and replacement table

| Platform | Carrier | Replacement | Port discovery | Endpoint override |
|---|---|---|---|---|
| Linux | owner-only Unix socket | SCM_RIGHTS atomic transfer when full state transfers | explicit publish + authoritative automatic detection | AXIS_SOCKET_PATH |
| macOS | owner-only Unix socket | SCM_RIGHTS atomic transfer when full state transfers | explicit publish; auto may be unsupported | AXIS_SOCKET_PATH |
| Windows | owner-restricted named pipe/local backend | typed drain/reconnect only | explicit publish; auto may be unsupported | AXIS_SOCKET_PATH |

## Finite bootstrap grammar and fixed templates

State machine: `PROBE_TARGET -> OFFER_SIGNED_MANIFEST -> TRANSFER_ARTIFACT -> VERIFY -> ATOMIC_INSTALL -> START_LINK_SERVER -> EXIT`. Closed target OS: `TARGET_OS_LINUX`, `TARGET_OS_MACOS`, `TARGET_OS_WINDOWS`. Closed target architecture: `TARGET_ARCH_X86_64`, `TARGET_ARCH_AARCH64`. Closed channels: `UPDATE_CHANNEL_STABLE`, `UPDATE_CHANNEL_PREVIEW`.

Allowed fixed command templates (only the shown allowlisted target and enum tokens vary):

```text
ssh -- <allowlisted-target> axis __bootstrap probe --format axis-bootstrap-v1
ssh -- <allowlisted-target> axis __bootstrap install --target-os <target-os-enum> --target-arch <target-arch-enum> --channel <channel-enum>
netbird ssh <allowlisted-target> -- axis __bootstrap probe --format axis-bootstrap-v1
netbird ssh <allowlisted-target> -- axis __bootstrap install --target-os <target-os-enum> --target-arch <target-arch-enum> --channel <channel-enum>
```

Input framing: probe requires immediate EOF; install is u32-be signed-envelope length 1..16512, canonical SignedUpdateManifest protobuf, then u32-be artifact length 1..268435456, exact artifact bytes, immediate EOF; short, trailing, duplicate, or oversized input is BAD_FRAMING before allocation. Signature envelope: manifest_protobuf is 1..16384 bytes and signatures has 1..2 unique key IDs with 64-byte Ed25519 signatures; unknown/reserved fields, duplicate tags, nonminimal varints, noncanonical order, and deterministic re-encode mismatch are BAD_MANIFEST.

Stdout grammar:

```text
AXIS_BOOTSTRAP/1 STATE <closed-state>
AXIS_BOOTSTRAP/1 READY <u32-major> <u32-minor>
AXIS_BOOTSTRAP/1 ERROR <closed-stable-code>
```


## Bootstrap stable errors and process status

| Stable code | Exit status |
|---|---|
| INVALID_TARGET | 10 |
| BAD_FRAMING | 11 |
| BAD_MANIFEST | 12 |
| BAD_SIGNATURE | 13 |
| TARGET_MISMATCH | 14 |
| ROLLBACK_REJECTED | 15 |
| DIGEST_MISMATCH | 16 |
| INSTALL_FAILED | 17 |
| START_FAILED | 18 |
| OUTPUT_LIMIT | 19 |

## Bootstrap transition and failure matrix

| From | Input/event | Success | Failure/cleanup |
|---|---|---|---|
| START | valid fixed probe template and EOF | PROBE_TARGET | otherwise INVALID_TARGET or BAD_FRAMING; no mutation |
| PROBE_TARGET | compatible Link endpoint already ready | EXIT after one READY line, status 0 | probe failure/incompatible endpoint continues only to signed install |
| PROBE_TARGET | install requested with closed enum tokens | OFFER_SIGNED_MANIFEST | unknown token => INVALID_TARGET status 10 |
| OFFER_SIGNED_MANIFEST | one canonical bounded signed envelope read | TRANSFER_ARTIFACT | framing/canonical/signature/target/channel/expiry/strict-sequence failure => matching stable error, status 11..15 |
| TRANSFER_ARTIFACT | exact bounded artifact and EOF read | VERIFY | short/trailing/oversized => BAD_FRAMING; temp removed |
| VERIFY | size+SHA-256+runnable target verified and artifact fsynced | ATOMIC_INSTALL | mismatch => DIGEST_MISMATCH status 16; temp removed |
| ATOMIC_INSTALL | owner-only versioned install rename and file+directory fsync | START_LINK_SERVER | failure => INSTALL_FAILED status 17; prior install remains active |
| START_LINK_SERVER | canonical Link endpoint negotiates exact manifest range | EXIT after one READY line, status 0 | failure => START_FAILED status 18; restore prior pointer and fsync |
| ANY | stdout/stderr or line bound would be exceeded | EXIT after bounded ERROR when possible, status 19 | terminate child and remove temp |
| ANY failure | terminal ERROR emitted once | EXIT nonzero | no later STATE/READY line and no partial activation |
stdout and stderr are each bounded to 65536 bytes and every line to 256 bytes. Forbidden inputs/behavior: caller command, path, environment, shell fragment, runtime request, session/pane/port/clipboard inspection.

## Update authority, Ed25519 crypto, and transaction table

| Concern | Exact v1 contract |
|---|---|
| `activation_order` | fsync COMMIT journal record; atomically write+fsync+rename highest sequence and fsync owner directory; only then switch activation pointer/versioned rename and fsync file+directory; activation before all prior fences is forbidden |
| `anti_rollback` | before staging require manifest sequence strictly greater than durable highest_activated_sequence[channel] using checked uint64 comparison; equality and lower values return ROLLBACK_REJECTED |
| `canonical_manifest` | decode UpdateManifest v1, require all semantic fields and closed enum values, reject unknown/reserved fields, duplicate singular tags, nonminimal varints and noncanonical field order, then require deterministic Prost re-encode byte equality |
| `digest` | SHA-256 of exact canonical manifest bytes for identity and SHA-256 of exact artifact bytes for content |
| `journal_frame` | u32-be canonical UpdateJournalRecord length 1..65536, exact protobuf, 32-byte SHA-256(record), append only; journal_sequence starts 1, increments exactly one, previous_record_sha256 chains records; every append and containing directory creation is fsynced |
| `key_admission` | signature key IDs are unique, UpdateManifest.key_id equals one verifying signature ID, and public keys are exactly 32 bytes in the embedded allowlist; sequence N may add a new key only when at least one signature verifies under a key admitted before N |
| `key_retirement` | old and new keys overlap for at least one successfully OWNED release; retirement release M>N requires valid signatures from both old and new and becomes effective only after M is OWNED and fsynced; retired keys cannot verify sequences above M |
| `phases` | PREPARE -> VERIFY -> READY -> COMMIT -> OWNED |
| `recovery` | scan complete hash-chained records only; truncate a torn final frame; any interior corruption/nonmonotonic event fails closed; recovery may resume only the exact signed transaction named by the last durable record |
| `rollback` | only exact prior_signed_artifact identity recorded in READY (object ID, canonical-manifest SHA-256, artifact SHA-256, sequence, channel, version, verified key IDs) may restore; rollback never lowers highest sequence |
| `rollback_triggers` | only COMMIT/activation failure, replacement ownership failure, or startup health proof failure within 60000 ms; PREPARE/VERIFY/READY failures only clean staging; after OWNED no automatic rollback |
| `signature` | each unique UpdateSignature is Ed25519 over ASCII AXIS-UPDATE-MANIFEST-V1 followed by NUL, u32-be manifest length, and the exact canonical UpdateManifest protobuf bytes |
| `unix` | owner-only versioned artifact, atomic stable symlink/rename, directory fsync, then exact handoff ownership fence |
| `windows` | owner-only side-by-side executable, atomic stable launcher pointer replacement+directory flush, then typed drain/reconnect |

The server is sole coordinator. FULL_APP/AUTOMATION may request but never dictate stage source, destination, paths, participants, timing, or commit. Conflicts return `BUSY`. Affected full-app/control attachments owning transferable work gate READY; observers do not.

## Update transaction, fsync, recovery, and rollback matrix

| From | Event/fence | Durable next action | Failure/recovery |
|---|---|---|---|
| IDLE | canonical signatures/target/channel/time/strict sequence pass | PREPARE record seq=1 fsynced before artifact admission | failure: FAILED record, no staging/activation |
| PREPARE | artifact stream completes, file fsync+SHA-256+size+runnable checks pass | VERIFIED record fsynced; phase VERIFY | failure: delete temp, FAILED fsynced |
| VERIFY | participants drain and exact prior signed artifact identity is retained | READY record with prior identity fsynced | failure/timeout: keep prior active, delete staged, FAILED fsynced |
| READY | commit elected | COMMIT record fsynced, then highest sequence file fsync+rename+directory fsync | crash recovery resumes only this transaction even though sequence is now equal |
| COMMIT | antirollback fence durable | activation pointer/versioned rename and file+directory fsync, then ownership/start health proof | activation/ownership/health failure starts ROLLBACK_BEGIN |
| COMMIT | ownership and health proof succeed within 60000 ms | OWNED record fsynced; prior artifact may then be garbage-collected | timeout starts rollback |
| ROLLBACK_BEGIN | record with exact prior_signed_artifact fsynced | restore exact prior pointer, verify digests, fsync pointer+directory | missing/mismatch prior artifact => FAILED closed; never choose another artifact |
| ROLLBACK_BEGIN | prior ownership/start health proof succeeds | ROLLBACK_OWNED then FAILED records fsynced; highest sequence unchanged | failure remains FAILED with no unverified binary activation |
| recovery PREPARE | last durable event PREPARE | delete incomplete stage and append FAILED | never activate |
| recovery VERIFIED/READY | records and artifacts verify exactly | resume same phase or append FAILED | never advance highest sequence without durable COMMIT |
| recovery COMMIT | highest sequence durable, pointer still prior | resume exact staged activation; otherwise rollback exact prior | equal sequence accepted only as journal-bound recovery |
| recovery COMMIT | pointer staged, OWNED absent | run ownership+health proof then OWNED or rollback | old binary cannot regain ownership outside rollback fence |
| recovery OWNED | all hashes/pointer/owner match | transaction complete | mismatch fails closed and requires operator repair |
| recovery ROLLBACK_BEGIN | prior identity verifies | complete rollback and append ROLLBACK_OWNED+FAILED | never resume staged activation |
| recovery FAILED | terminal record | cleanup nonactive staged bytes only | never mutate active pointer or highest sequence |

## Architecture allowlist summary

Deny by default: **true**. Reviewed physical sites: **247**. Final client/server allowlist contains only the Axis Link framed carrier. Bootstrap and server-server handoff are the only protocol exceptions; PTY/platform internals, in-process paths, and tests are separate categories. The exact checked list is `docs/next/schema/axis-link-v1-architecture-allowlist.json`.

## Complete current-surface migration matrix

Every inventory record is mapped; mappings are exact strings consumed by schema tests. `SCHEMA_INPUT` rows are supporting declarations, not additional wire surfaces.

| Stable inventory ID | Kind | Current class | Final closed target |
|---|---|---|---|
| `message:api_event:AttentionCleared` | `api_event` | `LINK_STREAM` | `Delta.attention.AttentionDelta.removed_ids` |
| `message:api_event:AttentionRaised` | `api_event` | `LINK_STREAM` | `Delta.attention.AttentionDelta.upserted` |
| `message:api_event:AttentionUpdated` | `api_event` | `LINK_STREAM` | `Delta.attention.AttentionDelta.upserted` |
| `message:api_event:LayoutUpdated` | `api_event` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_event:PaneAgentDetected` | `api_event` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_event:PaneAgentStatusChanged` | `api_event` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_event:PaneClosed` | `api_event` | `LINK_STREAM` | `Delta.panes.PaneDelta.removed_ids` |
| `message:api_event:PaneCreated` | `api_event` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_event:PaneExited` | `api_event` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_event:PaneFocused` | `api_event` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_event:PaneMoved` | `api_event` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_event:PaneOutputChanged` | `api_event` | `LINK_STREAM` | `Delta.terminals.TerminalDelta.upserted` |
| `message:api_event:PaneTcpListenersChanged` | `api_event` | `LINK_STREAM` | `Delta.port_catalog.PortCatalogDelta` |
| `message:api_event:TabClosed` | `api_event` | `LINK_STREAM` | `Delta.tabs.TabDelta.removed_ids` |
| `message:api_event:TabCreated` | `api_event` | `LINK_STREAM` | `Delta.tabs.TabDelta.upserted` |
| `message:api_event:TabFocused` | `api_event` | `LINK_STREAM` | `Delta.tabs.TabDelta.upserted` |
| `message:api_event:TabMoved` | `api_event` | `LINK_STREAM` | `Delta.tabs.TabDelta.upserted` |
| `message:api_event:TabRenamed` | `api_event` | `LINK_STREAM` | `Delta.tabs.TabDelta.upserted` |
| `message:api_event:WorkspaceClosed` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.removed_ids` |
| `message:api_event:WorkspaceCreated` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_event:WorkspaceFocused` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_event:WorkspaceLifecycleChanged` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_event:WorkspaceMoved` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_event:WorkspacePinChanged` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_event:WorkspaceRenamed` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_event:WorkspaceResourcesChanged` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_event:WorkspaceUpdated` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_event:WorktreeCreated` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.worktrees_upserted` |
| `message:api_event:WorktreeOpened` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.worktrees_upserted` |
| `message:api_event:WorktreeRemoved` | `api_event` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.removed_worktree_ids` |
| `message:api_method:AgentExplain` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_AGENT_EXPLAIN` |
| `message:api_method:AgentFocus` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_AGENT_FOCUS` |
| `message:api_method:AgentGet` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_AGENT_GET` |
| `message:api_method:AgentList` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_AGENT_LIST` |
| `message:api_method:AgentRead` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_AGENT_READ` |
| `message:api_method:AgentRename` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_AGENT_RENAME` |
| `message:api_method:AgentSend` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_AGENT_SEND` |
| `message:api_method:AgentStart` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_AGENT_START` |
| `message:api_method:AttentionClear` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_ATTENTION_CLEAR` |
| `message:api_method:AttentionList` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_ATTENTION_LIST` |
| `message:api_method:AttentionRaise` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_ATTENTION_RAISE` |
| `message:api_method:BrowserOpen` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_BROWSER_OPEN` |
| `message:api_method:ClientWindowTitleClear` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_CLIENT_WINDOW_TITLE_CLEAR` |
| `message:api_method:ClientWindowTitleSet` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_CLIENT_WINDOW_TITLE_SET` |
| `message:api_method:EventsSubscribe` | `api_method` | `LINK_STREAM` | `request.operation.OPERATION_EVENTS_SUBSCRIBE` |
| `message:api_method:EventsWait` | `api_method` | `LINK_STREAM` | `request.operation.OPERATION_EVENTS_WAIT` |
| `message:api_method:IntegrationInstall` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_INTEGRATION_INSTALL` |
| `message:api_method:IntegrationUninstall` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_INTEGRATION_UNINSTALL` |
| `message:api_method:LayoutApply` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_LAYOUT_APPLY` |
| `message:api_method:LayoutExport` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_LAYOUT_EXPORT` |
| `message:api_method:LayoutSetSplitRatio` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_LAYOUT_SET_SPLIT_RATIO` |
| `message:api_method:NotificationShow` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_NOTIFICATION_SHOW` |
| `message:api_method:PaneClearAgentAuthority` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_CLEAR_AGENT_AUTHORITY` |
| `message:api_method:PaneClose` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_CLOSE` |
| `message:api_method:PaneCurrent` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_CURRENT` |
| `message:api_method:PaneEdges` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_EDGES` |
| `message:api_method:PaneFocus` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_FOCUS` |
| `message:api_method:PaneFocusDirection` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_FOCUS_DIRECTION` |
| `message:api_method:PaneGet` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_GET` |
| `message:api_method:PaneLayout` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_LAYOUT` |
| `message:api_method:PaneList` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_LIST` |
| `message:api_method:PaneMove` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_MOVE` |
| `message:api_method:PaneNeighbor` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_NEIGHBOR` |
| `message:api_method:PaneProcessInfo` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_PROCESS_INFO` |
| `message:api_method:PaneRead` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_READ` |
| `message:api_method:PaneReleaseAgent` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_RELEASE_AGENT` |
| `message:api_method:PaneRename` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_RENAME` |
| `message:api_method:PaneReportAgent` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_REPORT_AGENT` |
| `message:api_method:PaneReportAgentSession` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_REPORT_AGENT_SESSION` |
| `message:api_method:PaneReportMetadata` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_REPORT_METADATA` |
| `message:api_method:PaneResize` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_RESIZE` |
| `message:api_method:PaneSendInput` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_SEND_INPUT` |
| `message:api_method:PaneSendKeys` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_SEND_KEYS` |
| `message:api_method:PaneSendText` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_SEND_TEXT` |
| `message:api_method:PaneSplit` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_SPLIT` |
| `message:api_method:PaneSwap` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_SWAP` |
| `message:api_method:PaneTcpListenerResolve` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_TCP_LISTENER_RESOLVE` |
| `message:api_method:PaneTcpListeners` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_TCP_LISTENERS` |
| `message:api_method:PaneWaitForOutput` | `api_method` | `LINK_STREAM` | `request.operation.OPERATION_PANE_WAIT_FOR_OUTPUT` |
| `message:api_method:PaneZoom` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PANE_ZOOM` |
| `message:api_method:Ping` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PING` |
| `message:api_method:PluginActionInvoke` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PLUGIN_ACTION_INVOKE` |
| `message:api_method:PluginActionList` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PLUGIN_ACTION_LIST` |
| `message:api_method:PluginDisable` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PLUGIN_DISABLE` |
| `message:api_method:PluginEnable` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PLUGIN_ENABLE` |
| `message:api_method:PluginLink` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PLUGIN_LINK` |
| `message:api_method:PluginList` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PLUGIN_LIST` |
| `message:api_method:PluginLogList` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PLUGIN_LOG_LIST` |
| `message:api_method:PluginPaneClose` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PLUGIN_PANE_CLOSE` |
| `message:api_method:PluginPaneFocus` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PLUGIN_PANE_FOCUS` |
| `message:api_method:PluginPaneOpen` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PLUGIN_PANE_OPEN` |
| `message:api_method:PluginUnlink` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_PLUGIN_UNLINK` |
| `message:api_method:ServerAgentManifests` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_SERVER_AGENT_MANIFESTS` |
| `message:api_method:ServerLiveHandoff` | `api_method` | `LINK_CONTROL` | `request.operation.OPERATION_SERVER_LIVE_HANDOFF` |
| `message:api_method:ServerReloadAgentManifests` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_SERVER_RELOAD_AGENT_MANIFESTS` |
| `message:api_method:ServerReloadConfig` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_SERVER_RELOAD_CONFIG` |
| `message:api_method:ServerStop` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_SERVER_STOP` |
| `message:api_method:SessionSnapshot` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_SESSION_SNAPSHOT` |
| `message:api_method:TabClose` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_TAB_CLOSE` |
| `message:api_method:TabCreate` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_TAB_CREATE` |
| `message:api_method:TabFocus` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_TAB_FOCUS` |
| `message:api_method:TabGet` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_TAB_GET` |
| `message:api_method:TabList` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_TAB_LIST` |
| `message:api_method:TabMove` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_TAB_MOVE` |
| `message:api_method:TabRename` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_TAB_RENAME` |
| `message:api_method:WorkspaceCandidates` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_CANDIDATES` |
| `message:api_method:WorkspaceClose` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_CLOSE` |
| `message:api_method:WorkspaceCollect` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_COLLECT` |
| `message:api_method:WorkspaceCreate` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_CREATE` |
| `message:api_method:WorkspaceExtend` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_EXTEND` |
| `message:api_method:WorkspaceFocus` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_FOCUS` |
| `message:api_method:WorkspaceGet` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_GET` |
| `message:api_method:WorkspaceList` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_LIST` |
| `message:api_method:WorkspaceMove` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_MOVE` |
| `message:api_method:WorkspacePin` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_PIN` |
| `message:api_method:WorkspaceRename` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_RENAME` |
| `message:api_method:WorkspaceResources` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_RESOURCES` |
| `message:api_method:WorkspaceStop` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_STOP` |
| `message:api_method:WorkspaceUnpin` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKSPACE_UNPIN` |
| `message:api_method:WorktreeCreate` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKTREE_CREATE` |
| `message:api_method:WorktreeList` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKTREE_LIST` |
| `message:api_method:WorktreeOpen` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKTREE_OPEN` |
| `message:api_method:WorktreeRemove` | `api_method` | `LINK_REQUEST` | `request.operation.OPERATION_WORKTREE_REMOVE` |
| `message:api_result:AgentExplain` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_AGENT_EXPLAIN` |
| `message:api_result:AgentInfo` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_AGENT_INFO` |
| `message:api_result:AgentList` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_AGENT_LIST` |
| `message:api_result:AgentManifestReload` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_AGENT_MANIFEST_RELOAD` |
| `message:api_result:AgentManifestStatus` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_AGENT_MANIFEST_STATUS` |
| `message:api_result:AgentStarted` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_AGENT_STARTED` |
| `message:api_result:AttentionCleared` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_ATTENTION_CLEARED` |
| `message:api_result:AttentionList` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_ATTENTION_LIST` |
| `message:api_result:AttentionRaised` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_ATTENTION_RAISED` |
| `message:api_result:ClientWindowTitle` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_CLIENT_WINDOW_TITLE` |
| `message:api_result:ConfigReload` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_CONFIG_RELOAD` |
| `message:api_result:IntegrationInstall` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_INTEGRATION_INSTALL` |
| `message:api_result:IntegrationUninstall` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_INTEGRATION_UNINSTALL` |
| `message:api_result:LayoutApply` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_LAYOUT_APPLY` |
| `message:api_result:LayoutExport` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_LAYOUT_EXPORT` |
| `message:api_result:LayoutSplitRatioSet` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_LAYOUT_SPLIT_RATIO_SET` |
| `message:api_result:NotificationShow` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_NOTIFICATION_SHOW` |
| `message:api_result:Ok` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_OK` |
| `message:api_result:OutputMatched` | `api_result` | `LINK_STREAM` | `response.result.RESULT_OUTPUT_MATCHED` |
| `message:api_result:PaneCurrent` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_CURRENT` |
| `message:api_result:PaneEdges` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_EDGES` |
| `message:api_result:PaneFocusDirection` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_FOCUS_DIRECTION` |
| `message:api_result:PaneInfo` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_INFO` |
| `message:api_result:PaneLayout` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_LAYOUT` |
| `message:api_result:PaneList` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_LIST` |
| `message:api_result:PaneMove` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_MOVE` |
| `message:api_result:PaneNeighbor` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_NEIGHBOR` |
| `message:api_result:PaneProcessInfo` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_PROCESS_INFO` |
| `message:api_result:PaneRead` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_READ` |
| `message:api_result:PaneResize` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_RESIZE` |
| `message:api_result:PaneSwap` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_SWAP` |
| `message:api_result:PaneTcpListenerResolved` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_TCP_LISTENER_RESOLVED` |
| `message:api_result:PaneTcpListeners` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_TCP_LISTENERS` |
| `message:api_result:PaneZoom` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PANE_ZOOM` |
| `message:api_result:PluginActionInvoked` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PLUGIN_ACTION_INVOKED` |
| `message:api_result:PluginActionList` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PLUGIN_ACTION_LIST` |
| `message:api_result:PluginDisabled` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PLUGIN_DISABLED` |
| `message:api_result:PluginEnabled` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PLUGIN_ENABLED` |
| `message:api_result:PluginLinked` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PLUGIN_LINKED` |
| `message:api_result:PluginList` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PLUGIN_LIST` |
| `message:api_result:PluginLogList` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PLUGIN_LOG_LIST` |
| `message:api_result:PluginPaneClosed` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PLUGIN_PANE_CLOSED` |
| `message:api_result:PluginPaneFocused` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PLUGIN_PANE_FOCUSED` |
| `message:api_result:PluginPaneOpened` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PLUGIN_PANE_OPENED` |
| `message:api_result:PluginUnlinked` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PLUGIN_UNLINKED` |
| `message:api_result:Pong` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_PONG` |
| `message:api_result:SessionSnapshot` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_SESSION_SNAPSHOT` |
| `message:api_result:SubscriptionStarted` | `api_result` | `LINK_STREAM` | `response.result.RESULT_SUBSCRIPTION_STARTED` |
| `message:api_result:TabCreated` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_TAB_CREATED` |
| `message:api_result:TabInfo` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_TAB_INFO` |
| `message:api_result:TabList` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_TAB_LIST` |
| `message:api_result:WaitMatched` | `api_result` | `LINK_STREAM` | `response.result.RESULT_WAIT_MATCHED` |
| `message:api_result:WorkspaceCandidates` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_WORKSPACE_CANDIDATES` |
| `message:api_result:WorkspaceCreated` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_WORKSPACE_CREATED` |
| `message:api_result:WorkspaceInfo` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_WORKSPACE_INFO` |
| `message:api_result:WorkspaceList` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_WORKSPACE_LIST` |
| `message:api_result:WorkspaceResources` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_WORKSPACE_RESOURCES` |
| `message:api_result:WorktreeCreated` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_WORKTREE_CREATED` |
| `message:api_result:WorktreeList` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_WORKTREE_LIST` |
| `message:api_result:WorktreeOpened` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_WORKTREE_OPENED` |
| `message:api_result:WorktreeRemoved` | `api_result` | `LINK_REQUEST` | `response.result.RESULT_WORKTREE_REMOVED` |
| `message:api_subscription:AttentionCleared` | `api_subscription` | `LINK_STREAM` | `Delta.attention.AttentionDelta.removed_ids` |
| `message:api_subscription:AttentionRaised` | `api_subscription` | `LINK_STREAM` | `Delta.attention.AttentionDelta.upserted` |
| `message:api_subscription:AttentionUpdated` | `api_subscription` | `LINK_STREAM` | `Delta.attention.AttentionDelta.upserted` |
| `message:api_subscription:LayoutUpdated` | `api_subscription` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_subscription:PaneAgentDetected` | `api_subscription` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_subscription:PaneAgentStatusChanged` | `api_subscription` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_subscription:PaneClosed` | `api_subscription` | `LINK_STREAM` | `Delta.panes.PaneDelta.removed_ids` |
| `message:api_subscription:PaneCreated` | `api_subscription` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_subscription:PaneExited` | `api_subscription` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_subscription:PaneFocused` | `api_subscription` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_subscription:PaneMoved` | `api_subscription` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:api_subscription:PaneOutputMatched` | `api_subscription` | `LINK_STREAM` | `ResultCode.RESULT_OUTPUT_MATCHED` |
| `message:api_subscription:PaneScrollChanged` | `api_subscription` | `LINK_STREAM` | `Delta.terminals.TerminalDelta.upserted` |
| `message:api_subscription:PaneTcpListenersChanged` | `api_subscription` | `LINK_STREAM` | `Delta.port_catalog.PortCatalogDelta` |
| `message:api_subscription:TabClosed` | `api_subscription` | `LINK_STREAM` | `Delta.tabs.TabDelta.removed_ids` |
| `message:api_subscription:TabCreated` | `api_subscription` | `LINK_STREAM` | `Delta.tabs.TabDelta.upserted` |
| `message:api_subscription:TabFocused` | `api_subscription` | `LINK_STREAM` | `Delta.tabs.TabDelta.upserted` |
| `message:api_subscription:TabMoved` | `api_subscription` | `LINK_STREAM` | `Delta.tabs.TabDelta.upserted` |
| `message:api_subscription:TabRenamed` | `api_subscription` | `LINK_STREAM` | `Delta.tabs.TabDelta.upserted` |
| `message:api_subscription:WorkspaceClosed` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.removed_ids` |
| `message:api_subscription:WorkspaceCreated` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_subscription:WorkspaceFocused` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_subscription:WorkspaceLifecycleChanged` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_subscription:WorkspaceMoved` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_subscription:WorkspacePinChanged` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_subscription:WorkspaceRenamed` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_subscription:WorkspaceResourcesChanged` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_subscription:WorkspaceUpdated` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.upserted` |
| `message:api_subscription:WorktreeCreated` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.worktrees_upserted` |
| `message:api_subscription:WorktreeOpened` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.worktrees_upserted` |
| `message:api_subscription:WorktreeRemoved` | `api_subscription` | `LINK_STREAM` | `Delta.workspaces.WorkspaceDelta.removed_worktree_ids` |
| `message:attachment_state:Connected` | `attachment_state` | `LINK_CONTROL` | `attachment_state.connected` |
| `message:attachment_state:Disconnected` | `attachment_state` | `LINK_CONTROL` | `attachment_state.disconnected` |
| `message:subscription_event_kind:PaneAgentStatusChanged` | `subscription_event_kind` | `LINK_STREAM` | `Delta.panes.PaneDelta.upserted` |
| `message:subscription_event_kind:PaneOutputMatched` | `subscription_event_kind` | `LINK_STREAM` | `ResultCode.RESULT_OUTPUT_MATCHED` |
| `message:subscription_event_kind:ScrollChanged` | `subscription_event_kind` | `LINK_STREAM` | `Delta.terminals.TerminalDelta.upserted` |
| `semantic:src/api/schema.rs:Method` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.Method` |
| `semantic:src/api/schema.rs:Request` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.Request` |
| `semantic:src/api/schema/agents.rs:AgentInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AgentInfo` |
| `semantic:src/api/schema/agents.rs:AgentReadParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AgentReadParams` |
| `semantic:src/api/schema/agents.rs:AgentRenameParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AgentRenameParams` |
| `semantic:src/api/schema/agents.rs:AgentSendParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AgentSendParams` |
| `semantic:src/api/schema/agents.rs:AgentSessionInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AgentSessionInfo` |
| `semantic:src/api/schema/agents.rs:AgentStartParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AgentStartParams` |
| `semantic:src/api/schema/attention.rs:AttentionClearParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AttentionClearParams` |
| `semantic:src/api/schema/attention.rs:AttentionRaiseParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AttentionRaiseParams` |
| `semantic:src/api/schema/common.rs:AgentStatus` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AgentStatus` |
| `semantic:src/api/schema/common.rs:AgentTarget` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AgentTarget` |
| `semantic:src/api/schema/common.rs:BrowserOpenParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.BrowserOpenParams` |
| `semantic:src/api/schema/common.rs:ClientWindowTitleReason` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ClientWindowTitleReason` |
| `semantic:src/api/schema/common.rs:ClientWindowTitleSetParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ClientWindowTitleSetParams` |
| `semantic:src/api/schema/common.rs:EmptyParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.EmptyParams` |
| `semantic:src/api/schema/common.rs:NotificationShowParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.NotificationShowParams` |
| `semantic:src/api/schema/common.rs:NotificationShowReason` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.NotificationShowReason` |
| `semantic:src/api/schema/common.rs:NotificationShowSound` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.NotificationShowSound` |
| `semantic:src/api/schema/common.rs:PaneAgentState` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneAgentState` |
| `semantic:src/api/schema/common.rs:PaneTarget` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneTarget` |
| `semantic:src/api/schema/common.rs:ReadFormat` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ReadFormat` |
| `semantic:src/api/schema/common.rs:ReadSource` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ReadSource` |
| `semantic:src/api/schema/common.rs:SplitDirection` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.SplitDirection` |
| `semantic:src/api/schema/common.rs:TabTarget` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.TabTarget` |
| `semantic:src/api/schema/common.rs:WorkspaceTarget` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorkspaceTarget` |
| `semantic:src/api/schema/events.rs:EventData` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.EventData` |
| `semantic:src/api/schema/events.rs:EventEnvelope` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.EventEnvelope` |
| `semantic:src/api/schema/events.rs:EventKind` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.EventKind` |
| `semantic:src/api/schema/events.rs:EventMatch` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.EventMatch` |
| `semantic:src/api/schema/events.rs:EventsSubscribeParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.EventsSubscribeParams` |
| `semantic:src/api/schema/events.rs:EventsWaitParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.EventsWaitParams` |
| `semantic:src/api/schema/events.rs:OutputMatch` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.OutputMatch` |
| `semantic:src/api/schema/events.rs:PaneAgentStatusChangedEvent` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneAgentStatusChangedEvent` |
| `semantic:src/api/schema/events.rs:PaneOutputMatchedEvent` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneOutputMatchedEvent` |
| `semantic:src/api/schema/events.rs:PaneScrollChangedEvent` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneScrollChangedEvent` |
| `semantic:src/api/schema/events.rs:PaneWaitForOutputParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneWaitForOutputParams` |
| `semantic:src/api/schema/events.rs:Subscription` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.Subscription` |
| `semantic:src/api/schema/events.rs:SubscriptionEventData` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.SubscriptionEventData` |
| `semantic:src/api/schema/events.rs:SubscriptionEventEnvelope` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.SubscriptionEventEnvelope` |
| `semantic:src/api/schema/events.rs:SubscriptionEventKind` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.SubscriptionEventKind` |
| `semantic:src/api/schema/integrations.rs:IntegrationInstallParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.IntegrationInstallParams` |
| `semantic:src/api/schema/integrations.rs:IntegrationInstallResult` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.IntegrationInstallResult` |
| `semantic:src/api/schema/integrations.rs:IntegrationTarget` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.IntegrationTarget` |
| `semantic:src/api/schema/integrations.rs:IntegrationUninstallParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.IntegrationUninstallParams` |
| `semantic:src/api/schema/integrations.rs:IntegrationUninstallResult` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.IntegrationUninstallResult` |
| `semantic:src/api/schema/panes.rs:LayoutApplyParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.LayoutApplyParams` |
| `semantic:src/api/schema/panes.rs:LayoutDescription` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.LayoutDescription` |
| `semantic:src/api/schema/panes.rs:LayoutExportParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.LayoutExportParams` |
| `semantic:src/api/schema/panes.rs:LayoutNode` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.LayoutNode` |
| `semantic:src/api/schema/panes.rs:LayoutPane` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.LayoutPane` |
| `semantic:src/api/schema/panes.rs:LayoutSetSplitRatioParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.LayoutSetSplitRatioParams` |
| `semantic:src/api/schema/panes.rs:PaneClearAgentAuthorityParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneClearAgentAuthorityParams` |
| `semantic:src/api/schema/panes.rs:PaneCurrentParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneCurrentParams` |
| `semantic:src/api/schema/panes.rs:PaneDirection` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneDirection` |
| `semantic:src/api/schema/panes.rs:PaneEdgesParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneEdgesParams` |
| `semantic:src/api/schema/panes.rs:PaneEdgesResult` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneEdgesResult` |
| `semantic:src/api/schema/panes.rs:PaneFocusDirectionParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneFocusDirectionParams` |
| `semantic:src/api/schema/panes.rs:PaneFocusDirectionReason` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneFocusDirectionReason` |
| `semantic:src/api/schema/panes.rs:PaneFocusDirectionResult` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneFocusDirectionResult` |
| `semantic:src/api/schema/panes.rs:PaneInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneInfo` |
| `semantic:src/api/schema/panes.rs:PaneLayoutPane` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneLayoutPane` |
| `semantic:src/api/schema/panes.rs:PaneLayoutParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneLayoutParams` |
| `semantic:src/api/schema/panes.rs:PaneLayoutRect` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneLayoutRect` |
| `semantic:src/api/schema/panes.rs:PaneLayoutSnapshot` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneLayoutSnapshot` |
| `semantic:src/api/schema/panes.rs:PaneLayoutSplit` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneLayoutSplit` |
| `semantic:src/api/schema/panes.rs:PaneListParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneListParams` |
| `semantic:src/api/schema/panes.rs:PaneMoveDestination` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneMoveDestination` |
| `semantic:src/api/schema/panes.rs:PaneMoveParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneMoveParams` |
| `semantic:src/api/schema/panes.rs:PaneMoveReason` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneMoveReason` |
| `semantic:src/api/schema/panes.rs:PaneMoveResult` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneMoveResult` |
| `semantic:src/api/schema/panes.rs:PaneNeighborParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneNeighborParams` |
| `semantic:src/api/schema/panes.rs:PaneNeighborResult` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneNeighborResult` |
| `semantic:src/api/schema/panes.rs:PaneProcess` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneProcess` |
| `semantic:src/api/schema/panes.rs:PaneProcessInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneProcessInfo` |
| `semantic:src/api/schema/panes.rs:PaneProcessInfoParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneProcessInfoParams` |
| `semantic:src/api/schema/panes.rs:PaneProcessInfoProcess` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneProcessInfoProcess` |
| `semantic:src/api/schema/panes.rs:PaneReadParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneReadParams` |
| `semantic:src/api/schema/panes.rs:PaneReadResult` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneReadResult` |
| `semantic:src/api/schema/panes.rs:PaneReleaseAgentParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneReleaseAgentParams` |
| `semantic:src/api/schema/panes.rs:PaneRenameParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneRenameParams` |
| `semantic:src/api/schema/panes.rs:PaneReportAgentParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneReportAgentParams` |
| `semantic:src/api/schema/panes.rs:PaneReportAgentSessionParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneReportAgentSessionParams` |
| `semantic:src/api/schema/panes.rs:PaneReportMetadataParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneReportMetadataParams` |
| `semantic:src/api/schema/panes.rs:PaneResizeParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneResizeParams` |
| `semantic:src/api/schema/panes.rs:PaneResizeReason` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneResizeReason` |
| `semantic:src/api/schema/panes.rs:PaneResizeResult` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneResizeResult` |
| `semantic:src/api/schema/panes.rs:PaneScrollInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneScrollInfo` |
| `semantic:src/api/schema/panes.rs:PaneSendInputParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneSendInputParams` |
| `semantic:src/api/schema/panes.rs:PaneSendKeysParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneSendKeysParams` |
| `semantic:src/api/schema/panes.rs:PaneSendTextParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneSendTextParams` |
| `semantic:src/api/schema/panes.rs:PaneSplitParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneSplitParams` |
| `semantic:src/api/schema/panes.rs:PaneSwapParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneSwapParams` |
| `semantic:src/api/schema/panes.rs:PaneSwapReason` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneSwapReason` |
| `semantic:src/api/schema/panes.rs:PaneSwapResult` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneSwapResult` |
| `semantic:src/api/schema/panes.rs:PaneTcpDialEndpoint` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneTcpDialEndpoint` |
| `semantic:src/api/schema/panes.rs:PaneTcpListener` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneTcpListener` |
| `semantic:src/api/schema/panes.rs:PaneTcpListenerResolveParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneTcpListenerResolveParams` |
| `semantic:src/api/schema/panes.rs:PaneTcpListenerSnapshot` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneTcpListenerSnapshot` |
| `semantic:src/api/schema/panes.rs:PaneTcpListenersParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneTcpListenersParams` |
| `semantic:src/api/schema/panes.rs:PaneZoomMode` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneZoomMode` |
| `semantic:src/api/schema/panes.rs:PaneZoomParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneZoomParams` |
| `semantic:src/api/schema/panes.rs:PaneZoomReason` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneZoomReason` |
| `semantic:src/api/schema/panes.rs:PaneZoomResult` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PaneZoomResult` |
| `semantic:src/api/schema/panes.rs:TcpListenerBind` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.TcpListenerBind` |
| `semantic:src/api/schema/panes.rs:TcpListenerFamily` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.TcpListenerFamily` |
| `semantic:src/api/schema/plugins.rs:InstalledPluginInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.InstalledPluginInfo` |
| `semantic:src/api/schema/plugins.rs:PluginActionContext` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginActionContext` |
| `semantic:src/api/schema/plugins.rs:PluginActionInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginActionInfo` |
| `semantic:src/api/schema/plugins.rs:PluginActionInvokeParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginActionInvokeParams` |
| `semantic:src/api/schema/plugins.rs:PluginActionListParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginActionListParams` |
| `semantic:src/api/schema/plugins.rs:PluginCommandLogInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginCommandLogInfo` |
| `semantic:src/api/schema/plugins.rs:PluginCommandStatus` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginCommandStatus` |
| `semantic:src/api/schema/plugins.rs:PluginInvocationContext` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginInvocationContext` |
| `semantic:src/api/schema/plugins.rs:PluginLinkParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginLinkParams` |
| `semantic:src/api/schema/plugins.rs:PluginListParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginListParams` |
| `semantic:src/api/schema/plugins.rs:PluginLogListParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginLogListParams` |
| `semantic:src/api/schema/plugins.rs:PluginManifestAction` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginManifestAction` |
| `semantic:src/api/schema/plugins.rs:PluginManifestBuild` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginManifestBuild` |
| `semantic:src/api/schema/plugins.rs:PluginManifestEventHook` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginManifestEventHook` |
| `semantic:src/api/schema/plugins.rs:PluginManifestLinkHandler` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginManifestLinkHandler` |
| `semantic:src/api/schema/plugins.rs:PluginManifestPane` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginManifestPane` |
| `semantic:src/api/schema/plugins.rs:PluginPaneCloseParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginPaneCloseParams` |
| `semantic:src/api/schema/plugins.rs:PluginPaneFocusParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginPaneFocusParams` |
| `semantic:src/api/schema/plugins.rs:PluginPaneInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginPaneInfo` |
| `semantic:src/api/schema/plugins.rs:PluginPaneOpenParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginPaneOpenParams` |
| `semantic:src/api/schema/plugins.rs:PluginPanePlacement` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginPanePlacement` |
| `semantic:src/api/schema/plugins.rs:PluginPlatform` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginPlatform` |
| `semantic:src/api/schema/plugins.rs:PluginSetEnabledParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginSetEnabledParams` |
| `semantic:src/api/schema/plugins.rs:PluginSourceInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginSourceInfo` |
| `semantic:src/api/schema/plugins.rs:PluginSourceKind` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginSourceKind` |
| `semantic:src/api/schema/plugins.rs:PluginUnlinkParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PluginUnlinkParams` |
| `semantic:src/api/schema/response.rs:AgentManifestInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AgentManifestInfo` |
| `semantic:src/api/schema/response.rs:ErrorBody` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ErrorBody` |
| `semantic:src/api/schema/response.rs:ErrorResponse` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ErrorResponse` |
| `semantic:src/api/schema/response.rs:ResponseResult` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ResponseResult` |
| `semantic:src/api/schema/response.rs:SuccessResponse` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.SuccessResponse` |
| `semantic:src/api/schema/server.rs:PingParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.PingParams` |
| `semantic:src/api/schema/server.rs:ServerCapabilities` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ServerCapabilities` |
| `semantic:src/api/schema/server.rs:ServerLiveHandoffParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ServerLiveHandoffParams` |
| `semantic:src/api/schema/session.rs:SessionSnapshot` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.SessionSnapshot` |
| `semantic:src/api/schema/tabs.rs:TabCreateParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.TabCreateParams` |
| `semantic:src/api/schema/tabs.rs:TabInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.TabInfo` |
| `semantic:src/api/schema/tabs.rs:TabListParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.TabListParams` |
| `semantic:src/api/schema/tabs.rs:TabMoveParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.TabMoveParams` |
| `semantic:src/api/schema/tabs.rs:TabRenameParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.TabRenameParams` |
| `semantic:src/api/schema/workspaces.rs:WorkspaceCandidate` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorkspaceCandidate` |
| `semantic:src/api/schema/workspaces.rs:WorkspaceCandidatesParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorkspaceCandidatesParams` |
| `semantic:src/api/schema/workspaces.rs:WorkspaceCreateParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorkspaceCreateParams` |
| `semantic:src/api/schema/workspaces.rs:WorkspaceExtendParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorkspaceExtendParams` |
| `semantic:src/api/schema/workspaces.rs:WorkspaceInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorkspaceInfo` |
| `semantic:src/api/schema/workspaces.rs:WorkspaceMoveParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorkspaceMoveParams` |
| `semantic:src/api/schema/workspaces.rs:WorkspaceRenameParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorkspaceRenameParams` |
| `semantic:src/api/schema/workspaces.rs:WorkspaceResources` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorkspaceResources` |
| `semantic:src/api/schema/workspaces.rs:WorkspaceWorktreeInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorkspaceWorktreeInfo` |
| `semantic:src/api/schema/worktrees.rs:WorktreeCreateParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorktreeCreateParams` |
| `semantic:src/api/schema/worktrees.rs:WorktreeInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorktreeInfo` |
| `semantic:src/api/schema/worktrees.rs:WorktreeListParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorktreeListParams` |
| `semantic:src/api/schema/worktrees.rs:WorktreeOpenParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorktreeOpenParams` |
| `semantic:src/api/schema/worktrees.rs:WorktreeRemoveParams` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorktreeRemoveParams` |
| `semantic:src/api/schema/worktrees.rs:WorktreeSourceInfo` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.WorktreeSourceInfo` |
| `semantic:src/connection.rs:AttachmentState` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.AttachmentState` |
| `semantic:src/connection.rs:ClientAttachment` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ClientAttachment` |
| `semantic:src/connection.rs:ConnectionError` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ConnectionError` |
| `semantic:src/connection.rs:ConnectionReadiness` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ConnectionReadiness` |
| `semantic:src/connection.rs:ConnectionRecord` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ConnectionRecord` |
| `semantic:src/connection.rs:ConnectionService` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.ConnectionService` |
| `semantic:src/connection.rs:RuntimeApiClient` | `semantic_type` | `SCHEMA_INPUT` | `schema_input.supporting_type.RuntimeApiClient` |
| `source:src/api/mod.rs:module:endpoint_env:128c808fcb80:1` | `source_site` | `LINK_REQUEST` | `axis.link.v1.carrier` |
| `source:src/api/mod.rs:module:endpoint_env:d979eef5ec4b:1` | `source_site` | `LINK_REQUEST` | `axis.link.v1.carrier` |
| `source:src/app/api/plugins/mod.rs:link_plugin_pane_launch_env:endpoint_env:8f6535ec0c1b:1` | `source_site` | `LINK_CONTROL` | `axis.link.v1.carrier` |
| `source:src/app/api/plugins/mod.rs:link_plugin_pane_protected_env_key:endpoint_env:a3332a4addc3:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/app/api/plugins/panes.rs:plugin_pane_launch_env:endpoint_env:8f6535ec0c1b:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/app/api/plugins/panes.rs:plugin_pane_protected_env_key:endpoint_env:a3332a4addc3:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/app/api/plugins/runtime.rs:start_plugin_command:child_stdio:3474ab04e0d0:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/app/api/plugins/runtime.rs:start_plugin_command:child_stdio:7b2a892e1d4c:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/app/api/plugins/runtime.rs:start_plugin_command:child_stdio:d1a87c0f7719:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/app/api/plugins/runtime.rs:start_plugin_command:endpoint_env:8f6535ec0c1b:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/app/input/navigate.rs:custom_command_env:endpoint_env:8f6535ec0c1b:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/app/input/navigate.rs:write_scrollback_temp_file:framing_write:5c18274a80ea:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/app/mod.rs:begin:framing_write:5578d5c33d22:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/app/mod.rs:drop:framing_write:d0312398e516:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/app/theme_sync.rs:query_host_terminal_theme:framing_write:f2916a4c2b54:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/bootstrap.rs:read_block:framing_read:a82570845033:1` | `source_site` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.framing_read` |
| `source:src/bootstrap.rs:read_len:framing_read:74f9db44eb86:1` | `source_site` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.framing_read` |
| `source:src/cli/completion.rs:run_completion_command:framing_write:c0b560c38b0e:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/cli/plugin.rs:git_output:process_spawn:337a5da3a6a7:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/cli/plugin.rs:run_git:process_spawn:337a5da3a6a7:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/cli/plugin.rs:run_plugin_build_command:child_stdio:3474ab04e0d0:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/cli/plugin.rs:run_plugin_build_command:child_stdio:7b2a892e1d4c:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/cli/plugin.rs:run_plugin_build_command:child_stdio:d1a87c0f7719:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/cli/plugin.rs:scrub_axis_runtime_env:endpoint_env:bb49373297d9:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/client/mod.rs:drop:framing_write:736c505cf3a0:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/client/mod.rs:impl_Write:framing_write:51939b9ee73f:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/client/mod.rs:impl_Write:framing_write:91a6a630d86e:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/client/mod.rs:impl_Write:framing_write:d39e6237c9c7:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/client/mod.rs:impl_Write:framing_write:de87b7a25d56:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/client/mod.rs:render_projection:framing_write:ff4eceb0c673:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/client/port_loopback.rs:reconcile:tcp_socket:bd3052b7c6ab:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/client/port_loopback.rs:tick:listener_accept:43889f0984ca:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/config/io.rs:create_remote_connection:framing_write:5c18274a80ea:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/config/io.rs:delete_remote_connection:framing_write:f7cc557ca2d1:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/config/io.rs:write_config_candidate:framing_write:c11f155edbd8:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/detect/manifest_update.rs:atomic_write:framing_write:de87b7a25d56:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/detect/manifest_update.rs:fetch_text:child_stdio:3474ab04e0d0:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/detect/manifest_update.rs:fetch_text:child_stdio:67303c034622:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/integration/env.rs:apply_pane_base_env:endpoint_env:66c52c9c495c:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/integration/version.rs:enforce_agent_version:process_spawn:02ebc6b52c9a:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/ipc.rs:bind_local_listener:interprocess_socket:6d1cf0fa6b94:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/ipc.rs:bind_local_listener:interprocess_socket:6d1cf0fa6b94:2` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/ipc.rs:bind_local_listener:interprocess_socket:82977e04950a:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/ipc.rs:bind_local_listener:interprocess_socket:82977e04950a:2` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/ipc.rs:connect_local_stream:interprocess_socket:075c275bf1d7:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/ipc.rs:connect_local_stream:interprocess_socket:075c275bf1d7:2` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/ipc.rs:connect_local_stream:interprocess_socket:bc06387294d9:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/ipc.rs:connect_local_stream:interprocess_socket:bc06387294d9:2` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/kitty_graphics.rs:clear_all_host_graphics:framing_write:d3ff90eb8562:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/kitty_graphics.rs:paint_local_pane_graphics:framing_write:981445715cf7:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/main.rs:main:endpoint_env:0d186d459f85:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/main.rs:main:framing_write:59b9e7fc2fe8:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/main.rs:main:framing_write:5dcd1628655a:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/main.rs:main:framing_write:8eeb9c3e7ca4:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/main.rs:set_host_color_scheme_reports:framing_write:3e7f0929f9df:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/pane.rs:from_handoff_fd:inherited_fd:5f1ad1de86cc:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/platform/fallback.rs:detached_custom_command_process_platform:process_spawn:55c7e837cbef:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/linux.rs:detached_custom_command_process_platform:process_spawn:55c7e837cbef:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/linux.rs:exec_staged_client_platform:process_spawn:f5f05bdd0562:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/linux.rs:impl_Fn:framing_read:74f9db44eb86:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_read` |
| `source:src/platform/linux.rs:impl_Fn:inherited_fd:6d29786fdff8:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/platform/linux.rs:read_clipboard_image_with_spawned_command_max:child_stdio:3474ab04e0d0:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/linux.rs:read_clipboard_image_with_spawned_command_max:child_stdio:d1a87c0f7719:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/linux.rs:read_clipboard_text_with_command:child_stdio:3474ab04e0d0:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/linux.rs:read_clipboard_text_with_command:child_stdio:d1a87c0f7719:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/linux.rs:run_clipboard_command:child_stdio:95eb105ddf47:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/linux.rs:run_clipboard_command:child_stdio:e5ed18108d8e:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/linux.rs:run_clipboard_command:framing_write:de87b7a25d56:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/platform/linux.rs:run_clipboard_image_command:child_stdio:95eb105ddf47:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/linux.rs:run_clipboard_image_command:child_stdio:e5ed18108d8e:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/linux.rs:run_clipboard_image_command:framing_write:de87b7a25d56:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/platform/linux.rs:write_managed_live_handoff_drop_in:framing_write:be72912f4f4f:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/platform/macos.rs:detached_custom_command_process_platform:process_spawn:55c7e837cbef:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/macos.rs:exec_staged_client_platform:process_spawn:f5f05bdd0562:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/macos.rs:impl_Fn:framing_read:74f9db44eb86:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_read` |
| `source:src/platform/macos.rs:impl_Fn:inherited_fd:6d29786fdff8:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/platform/macos.rs:open_url:process_spawn:8303ab00c435:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/macos.rs:read_clipboard_image:process_spawn:960c82203401:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/macos.rs:read_clipboard_text:child_stdio:3474ab04e0d0:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/macos.rs:read_clipboard_text:child_stdio:d1a87c0f7719:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/macos.rs:read_clipboard_text:process_spawn:d3fafb0ede45:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/macos.rs:run_clipboard_command:child_stdio:95eb105ddf47:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/macos.rs:run_clipboard_command:child_stdio:e5ed18108d8e:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.child_stdio` |
| `source:src/platform/macos.rs:run_clipboard_command:framing_write:de87b7a25d56:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/platform/macos.rs:run_clipboard_command:process_spawn:e1b6ce5862b2:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/macos.rs:show_desktop_notification:process_spawn:05a7d5f9569c:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/macos.rs:write_clipboard_image:framing_write:de87b7a25d56:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/platform/macos.rs:write_clipboard_image:process_spawn:960c82203401:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/mod.rs:acquire_with_timeout:framing_write:b8a5fa7dc530:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/platform/mod.rs:attest_managed_server_child:framing_write:2f6380257e85:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/platform/mod.rs:terminate_managed_daemon:process_spawn:531a2700630b:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/platform/windows.rs:detached_custom_command_process_with_comspec:process_spawn:72ed5dbf038f:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/plugin_command.rs:command_for_program:process_spawn:05a7d5f9569c:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/plugin_command.rs:command_for_program:process_spawn:67ff42cafba6:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/plugin_command.rs:command_for_program:process_spawn:ca78767147ed:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/protocol/axis_link_v1/carrier.rs:accept:listener_accept:43889f0984ca:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/axis_link_v1/carrier.rs:bridge_unchanged:framing_write:fb1a01d3368b:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/axis_link_v1/carrier.rs:write_envelope:framing_write:e55576538169:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/axis_link_v1/staging.rs:delete_finalized:filesystem_unlinkat:878f27027742:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_unlinkat` |
| `source:src/protocol/axis_link_v1/staging.rs:link_anonymous_payload:filesystem_linkat:bd256f29cd72:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_linkat` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_create_file:filesystem_openat:6a11196b1436:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_openat` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_create_file:inherited_fd:13dd9b917e21:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_link:filesystem_linkat:8a6947c2cf50:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_linkat` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_directory:filesystem_openat:41b3528a17ae:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_openat` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_directory:inherited_fd:13dd9b917e21:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_file:filesystem_openat:7b9d4dbf668a:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_openat` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_file:inherited_fd:13dd9b917e21:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_root:filesystem_mkdirat:8008e122d5de:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_mkdirat` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_root:inherited_fd:13dd9b917e21:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_dirfd:388be43bbc9d:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_dirfd` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_dirfd:7a26aa7c0d36:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_dirfd` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_dirfd:c4778682cfd7:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_dirfd` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_openat:65223e581624:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_openat` |
| `source:src/protocol/axis_link_v1/staging.rs:mac_unlink_exact:filesystem_unlinkat:2ae797097bea:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_unlinkat` |
| `source:src/protocol/axis_link_v1/staging.rs:open_anonymous_payload:filesystem_openat:4107bcf9e98c:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_openat` |
| `source:src/protocol/axis_link_v1/staging.rs:open_anonymous_payload:inherited_fd:13dd9b917e21:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/protocol/axis_link_v1/staging.rs:open_root:filesystem_mkdirat:93925077fdba:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_mkdirat` |
| `source:src/protocol/axis_link_v1/staging.rs:open_root:filesystem_openat:0cc607758353:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_openat` |
| `source:src/protocol/axis_link_v1/staging.rs:open_root:inherited_fd:13dd9b917e21:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/protocol/axis_link_v1/staging.rs:openat_directory:filesystem_openat:41b3528a17ae:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_openat` |
| `source:src/protocol/axis_link_v1/staging.rs:openat_directory:inherited_fd:13dd9b917e21:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/protocol/axis_link_v1/staging.rs:openat_file:filesystem_openat:65f883efedf3:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_openat` |
| `source:src/protocol/axis_link_v1/staging.rs:openat_file:inherited_fd:13dd9b917e21:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_dirfd:388be43bbc9d:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_dirfd` |
| `source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_dirfd:7a26aa7c0d36:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_dirfd` |
| `source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_dirfd:c4778682cfd7:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_dirfd` |
| `source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_openat:51761cb77ad1:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.filesystem_openat` |
| `source:src/protocol/axis_link_v1/staging.rs:write:framing_write:de87b7a25d56:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/protocol/render_ansi.rs:close_hyperlink:framing_write:6072126a86ff:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:08429fd90c2c:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:3a7534f665b7:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:5578d5c33d22:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:6072126a86ff:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:6072126a86ff:2` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:719b687ae6cb:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:d0312398e516:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:fffb646e9164:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:write_all_cells:framing_write:08429fd90c2c:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:write_all_cells:framing_write:a9aab158f92e:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:write_all_cells:framing_write:fffb646e9164:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:write_changed_cells:framing_write:a9aab158f92e:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:write_host_cursor_state:framing_write:719b687ae6cb:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:write_host_cursor_state:framing_write:9d52ae16260d:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:write_ime_anchor_cursor_state:framing_write:719b687ae6cb:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/protocol/render_ansi.rs:write_ime_anchor_cursor_state:framing_write:9d52ae16260d:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/pty/actor.rs:write_all_locked:framing_write:de87b7a25d56:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/pty/backend/unix.rs:spawn_with_portable_pty:inherited_fd:ccf237dd7f76:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/pty/fd.rs:create_wake_pipe:inherited_fd:690544dbc894:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/pty/fd.rs:create_wake_pipe:inherited_fd:6d29786fdff8:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.inherited_fd` |
| `source:src/remote/bridge.rs:bridge_command_process:process_spawn:bc05e2cc1408:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:bridge_command_process:process_spawn:bc3d871eb0b6:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:bridge_connection:child_stdio:95eb105ddf47:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:bridge_connection:child_stdio:d1a87c0f7719:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:copy_flush_counted:framing_write:8e4ccc8a3504:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:copy_flush_until_exit:framing_write:8e4ccc8a3504:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:impl_FnOnce:endpoint_env:24d7f35c05b9:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:impl_FnOnce:process_spawn:e078c0ea21bd:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:spawn_bridge_child:child_stdio:3474ab04e0d0:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:spawn_bridge_child:child_stdio:7b2a892e1d4c:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:spawn_bridge_child:child_stdio:e5ed18108d8e:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:start:listener_accept:43889f0984ca:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:start:unix_socket:60bab16295db:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/bridge.rs:write_managed_ssh_config:framing_write:c6cc57c568fe:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/remote/host.rs:base_command:process_spawn:bc3d871eb0b6:1` | `source_site` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.process_spawn` |
| `source:src/remote/host.rs:command:process_spawn:bc05e2cc1408:1` | `source_site` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.process_spawn` |
| `source:src/remote/host.rs:run_bootstrap_command:child_stdio:3474ab04e0d0:1` | `source_site` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.child_stdio` |
| `source:src/remote/host.rs:run_bootstrap_command:child_stdio:7b2a892e1d4c:1` | `source_site` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.child_stdio` |
| `source:src/remote/host.rs:run_bootstrap_command:child_stdio:95eb105ddf47:1` | `source_site` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.child_stdio` |
| `source:src/remote/host.rs:run_bootstrap_command:child_stdio:e5ed18108d8e:1` | `source_site` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.child_stdio` |
| `source:src/remote/unix.rs:run_remote_client_bridge:unix_socket:1e264d1f1039:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/selection.rs:write_osc52_bytes:framing_write:3e7f0929f9df:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/server/autodetect.rs:build_server_daemon_command:endpoint_env:65c4028d2c34:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/server/autodetect.rs:build_server_daemon_command:process_spawn:5ed2b05bc206:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/server/client_transport.rs:fill:framing_read:5b5846d2bd50:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_read` |
| `source:src/server/handoff.rs:accept_and_validate_on:framing_write:ff4eceb0c673:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.framing_write` |
| `source:src/server/handoff.rs:accept_with_timeout:listener_accept:43889f0984ca:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.listener_accept` |
| `source:src/server/handoff.rs:bind_listener:unix_socket:12143bcca95a:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.unix_socket` |
| `source:src/server/handoff.rs:receive:framing_write:2b8144716312:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.framing_write` |
| `source:src/server/handoff.rs:receive:framing_write:42b719957551:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.framing_write` |
| `source:src/server/handoff.rs:receive:framing_write:ff4eceb0c673:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.framing_write` |
| `source:src/server/handoff.rs:receive:unix_socket:2ba41579b3ca:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.unix_socket` |
| `source:src/server/handoff.rs:report_committed:framing_write:ece0da2c98a9:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.framing_write` |
| `source:src/server/handoff.rs:report_owned:framing_write:b7067de991f5:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.framing_write` |
| `source:src/server/handoff.rs:report_ready:framing_write:99dd3af1f2ec:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.framing_write` |
| `source:src/server/handoff.rs:report_restored:framing_write:2c75c073c4b4:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.framing_write` |
| `source:src/server/handoff.rs:spawn_handoff_import:process_spawn:5ed2b05bc206:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.process_spawn` |
| `source:src/server/handoff.rs:spawn_handoff_import_from_verified_path:process_spawn:f4d75e18e800:1` | `source_site` | `SERVER_HANDOFF_EXCEPTION` | `exception.server_handoff.process_spawn` |
| `source:src/server/headless.rs:spawn_windows_client_accept_thread:listener_accept:43889f0984ca:1` | `source_site` | `TRANSPORT_ONLY` | `axis.link.v1.carrier` |
| `source:src/server/update.rs:append:framing_write:583f62adaf6e:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_write` |
| `source:src/server/update.rs:append:framing_write:d3ff90eb8562:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_write` |
| `source:src/server/update.rs:append:framing_write:e47ac492d592:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_write` |
| `source:src/server/update.rs:atomic_write:framing_write:de87b7a25d56:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_write` |
| `source:src/server/update.rs:atomic_write:framing_write:de87b7a25d56:2` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_write` |
| `source:src/server/update.rs:copy_bounded_hash:framing_write:0484b0eb24a5:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_write` |
| `source:src/server/update.rs:create_private_file:filesystem_openat:6a11196b1436:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_openat` |
| `source:src/server/update.rs:create_private_file:inherited_fd:13dd9b917e21:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.inherited_fd` |
| `source:src/server/update.rs:directory_names:filesystem_dirfd:388be43bbc9d:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_dirfd` |
| `source:src/server/update.rs:directory_names:filesystem_dirfd:7a26aa7c0d36:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_dirfd` |
| `source:src/server/update.rs:directory_names:filesystem_dirfd:c4778682cfd7:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_dirfd` |
| `source:src/server/update.rs:directory_names:filesystem_openat:65223e581624:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_openat` |
| `source:src/server/update.rs:impl_Read:framing_read:09cedc257c82:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_read` |
| `source:src/server/update.rs:impl_Read:framing_write:d7cb09e1ed2a:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_write` |
| `source:src/server/update.rs:link_named_noreplace:filesystem_linkat:483f0e9d8c8a:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_linkat` |
| `source:src/server/update.rs:open_artifact_unverified:filesystem_openat:65f883efedf3:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_openat` |
| `source:src/server/update.rs:open_artifact_unverified:inherited_fd:13dd9b917e21:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.inherited_fd` |
| `source:src/server/update.rs:open_private_file:filesystem_openat:230cbf93bc51:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_openat` |
| `source:src/server/update.rs:open_private_file:inherited_fd:13dd9b917e21:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.inherited_fd` |
| `source:src/server/update.rs:open_private_file_unverified:filesystem_openat:bc35772a3813:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_openat` |
| `source:src/server/update.rs:open_private_file_unverified:inherited_fd:13dd9b917e21:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.inherited_fd` |
| `source:src/server/update.rs:open_source_artifact:inherited_fd:13dd9b917e21:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.inherited_fd` |
| `source:src/server/update.rs:open_update_root_with_creation:filesystem_mkdirat:8008e122d5de:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_mkdirat` |
| `source:src/server/update.rs:open_update_root_with_creation:inherited_fd:13dd9b917e21:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.inherited_fd` |
| `source:src/server/update.rs:openat_directory:filesystem_openat:41b3528a17ae:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_openat` |
| `source:src/server/update.rs:openat_directory:inherited_fd:13dd9b917e21:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.inherited_fd` |
| `source:src/server/update.rs:persist_staged_index:framing_write:d3ff90eb8562:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_write` |
| `source:src/server/update.rs:recover_journal:framing_read:0f263d3f436e:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_read` |
| `source:src/server/update.rs:recover_journal:framing_read:112c306e5767:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_read` |
| `source:src/server/update.rs:recover_journal:framing_read:74f9db44eb86:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.framing_read` |
| `source:src/server/update.rs:remove_named:filesystem_unlinkat:2ae797097bea:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_unlinkat` |
| `source:src/server/update.rs:rename_named:filesystem_renameat:31bdb5b26d5f:1` | `source_site` | `ADMINISTRATIVE_EXCEPTION` | `exception.administrative.filesystem_renameat` |
| `source:src/session.rs:active_api_socket_path:endpoint_env:14d952511f85:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/session.rs:active_restart_after_update_guidance:endpoint_env:23327ca308bd:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/session.rs:active_restart_after_update_guidance:endpoint_env:5bf1022b2e68:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/session.rs:configure_from_args:endpoint_env:0d186d459f85:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/session.rs:impl_FnOnce:endpoint_env:65c4028d2c34:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/session.rs:impl_FnOnce:process_spawn:e078c0ea21bd:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/sound.rs:output:process_spawn:fffab0dc8bff:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/sound.rs:play_bytes:framing_write:528f9e7ec13c:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/sound.rs:run_player:process_spawn:cfb16d6364f8:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/sound.rs:run_windows_player:process_spawn:4dd2b204a0d7:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/terminal_modes.rs:clear_host_mouse_reporting:framing_write:c35e2cdede9e:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/terminal_notify.rs:show_notification:framing_write:9278c652102c:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.framing_write` |
| `source:src/update.rs:check_homebrew_latest:process_spawn:93608dbba91b:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/update.rs:download_signed_artifact:process_spawn:93608dbba91b:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/update.rs:fetch_json_manifest:process_spawn:93608dbba91b:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/update.rs:running_update_targets:endpoint_env:9781959c9362:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.endpoint_env` |
| `source:src/update.rs:write_framed:framing_write:45fa685b5cc6:1` | `source_site` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.framing_write` |
| `source:src/update.rs:write_framed:framing_write:8114cb18c03c:1` | `source_site` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.framing_write` |
| `source:src/update.rs:write_framed:framing_write:b51fb0f78e2d:1` | `source_site` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.framing_write` |
| `source:src/workspace/git/discovery.rs:git_trimmed_stdout:process_spawn:16ac8e4591bf:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/workspace/git/status.rs:git_ahead_behind_between:process_spawn:16ac8e4591bf:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/workspace/git/test_support.rs:run_git:process_spawn:16ac8e4591bf:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/worktree.rs:checkout_has_dirty_files:process_spawn:16ac8e4591bf:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/worktree.rs:git_common_worktrees_dir:process_spawn:16ac8e4591bf:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/worktree.rs:list_existing_worktrees:process_spawn:16ac8e4591bf:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/worktree.rs:local_branch_exists:process_spawn:16ac8e4591bf:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `source:src/worktree.rs:run_worktree_command:process_spawn:f6ce5449a4fa:1` | `source_site` | `IN_PROCESS_NO_BOUNDARY` | `in_process.process_spawn` |
| `surface:bootstrap_installer` | `logical_surface` | `BOOTSTRAP_EXCEPTION` | `exception.bootstrap.AXIS_BOOTSTRAP/1` |
| `surface:control_plane` | `logical_surface` | `LINK_REQUEST` | `OperationCode.OPERATION_SESSION_CREATE|OperationCode.OPERATION_SESSION_DELETE|OperationCode.OPERATION_SESSION_RESET|OperationCode.OPERATION_SESSION_START|OperationCode.OPERATION_SESSION_STOP` |
| `surface:effects` | `logical_surface` | `LINK_STATE` | `ClientEffect.browser_open|ClientEffect.clipboard|ClientEffect.window_title|ClientEffect.notification` |
| `surface:full_tui` | `logical_surface` | `LINK_PRESENTATION` | `Envelope.presentation_baseline|Envelope.presentation_frame|Envelope.presentation_control|Envelope.input_batch` |
| `surface:pane_listener_projection` | `logical_surface` | `LINK_STREAM` | `Domain.DOMAIN_PORT_CATALOG|Snapshot.port_catalog|Delta.port_catalog` |
| `surface:platform_effect_helpers` | `logical_surface` | `IN_PROCESS_NO_BOUNDARY` | `in_process.client_effect_runtime` |
| `surface:plugin_integration` | `logical_surface` | `LINK_REQUEST` | `OperationCode.OPERATION_PLUGIN_ACTION_INVOKE|OperationCode.OPERATION_PLUGIN_ACTION_LIST|OperationCode.OPERATION_PLUGIN_DISABLE|OperationCode.OPERATION_PLUGIN_ENABLE|OperationCode.OPERATION_PLUGIN_LINK|OperationCode.OPERATION_PLUGIN_LIST|OperationCode.OPERATION_PLUGIN_LOG_LIST|OperationCode.OPERATION_PLUGIN_PANE_CLOSE|OperationCode.OPERATION_PLUGIN_PANE_FOCUS|OperationCode.OPERATION_PLUGIN_PANE_OPEN|OperationCode.OPERATION_PLUGIN_UNLINK|Domain.DOMAIN_PLUGINS` |
| `surface:reconnect` | `logical_surface` | `LINK_CONTROL` | `Envelope.reconnect_nonce_issue|Envelope.reconnect_accept|Envelope.reconnect_result` |
| `surface:remote_carriers` | `logical_surface` | `TRANSPORT_ONLY` | `transport.raw_axis_link_frames` |
| `surface:runtime_api_client` | `logical_surface` | `LINK_REQUEST` | `OperationCode.OPERATION_AGENT_EXPLAIN|OperationCode.OPERATION_AGENT_FOCUS|OperationCode.OPERATION_AGENT_GET|OperationCode.OPERATION_AGENT_LIST|OperationCode.OPERATION_AGENT_READ|OperationCode.OPERATION_AGENT_RENAME|OperationCode.OPERATION_AGENT_SEND|OperationCode.OPERATION_AGENT_START|OperationCode.OPERATION_ATTENTION_CLEAR|OperationCode.OPERATION_ATTENTION_LIST|OperationCode.OPERATION_ATTENTION_RAISE|OperationCode.OPERATION_BROWSER_OPEN|OperationCode.OPERATION_CLIENT_WINDOW_TITLE_CLEAR|OperationCode.OPERATION_CLIENT_WINDOW_TITLE_SET|OperationCode.OPERATION_EVENTS_SUBSCRIBE|OperationCode.OPERATION_EVENTS_WAIT|OperationCode.OPERATION_INTEGRATION_INSTALL|OperationCode.OPERATION_INTEGRATION_UNINSTALL|OperationCode.OPERATION_LAYOUT_APPLY|OperationCode.OPERATION_LAYOUT_EXPORT|OperationCode.OPERATION_LAYOUT_SET_SPLIT_RATIO|OperationCode.OPERATION_NOTIFICATION_SHOW|OperationCode.OPERATION_PANE_CLEAR_AGENT_AUTHORITY|OperationCode.OPERATION_PANE_CLOSE|OperationCode.OPERATION_PANE_CURRENT|OperationCode.OPERATION_PANE_EDGES|OperationCode.OPERATION_PANE_FOCUS|OperationCode.OPERATION_PANE_FOCUS_DIRECTION|OperationCode.OPERATION_PANE_GET|OperationCode.OPERATION_PANE_LAYOUT|OperationCode.OPERATION_PANE_LIST|OperationCode.OPERATION_PANE_MOVE|OperationCode.OPERATION_PANE_NEIGHBOR|OperationCode.OPERATION_PANE_PROCESS_INFO|OperationCode.OPERATION_PANE_READ|OperationCode.OPERATION_PANE_RELEASE_AGENT|OperationCode.OPERATION_PANE_RENAME|OperationCode.OPERATION_PANE_REPORT_AGENT|OperationCode.OPERATION_PANE_REPORT_AGENT_SESSION|OperationCode.OPERATION_PANE_REPORT_METADATA|OperationCode.OPERATION_PANE_RESIZE|OperationCode.OPERATION_PANE_SEND_INPUT|OperationCode.OPERATION_PANE_SEND_KEYS|OperationCode.OPERATION_PANE_SEND_TEXT|OperationCode.OPERATION_PANE_SPLIT|OperationCode.OPERATION_PANE_SWAP|OperationCode.OPERATION_PANE_TCP_LISTENER_RESOLVE|OperationCode.OPERATION_PANE_TCP_LISTENERS|OperationCode.OPERATION_PANE_WAIT_FOR_OUTPUT|OperationCode.OPERATION_PANE_ZOOM|OperationCode.OPERATION_PING|OperationCode.OPERATION_PLUGIN_ACTION_INVOKE|OperationCode.OPERATION_PLUGIN_ACTION_LIST|OperationCode.OPERATION_PLUGIN_DISABLE|OperationCode.OPERATION_PLUGIN_ENABLE|OperationCode.OPERATION_PLUGIN_LINK|OperationCode.OPERATION_PLUGIN_LIST|OperationCode.OPERATION_PLUGIN_LOG_LIST|OperationCode.OPERATION_PLUGIN_PANE_CLOSE|OperationCode.OPERATION_PLUGIN_PANE_FOCUS|OperationCode.OPERATION_PLUGIN_PANE_OPEN|OperationCode.OPERATION_PLUGIN_UNLINK|OperationCode.OPERATION_SERVER_AGENT_MANIFESTS|OperationCode.OPERATION_SERVER_LIVE_HANDOFF|OperationCode.OPERATION_SERVER_RELOAD_AGENT_MANIFESTS|OperationCode.OPERATION_SERVER_RELOAD_CONFIG|OperationCode.OPERATION_SERVER_STOP|OperationCode.OPERATION_SESSION_SNAPSHOT|OperationCode.OPERATION_TAB_CLOSE|OperationCode.OPERATION_TAB_CREATE|OperationCode.OPERATION_TAB_FOCUS|OperationCode.OPERATION_TAB_GET|OperationCode.OPERATION_TAB_LIST|OperationCode.OPERATION_TAB_MOVE|OperationCode.OPERATION_TAB_RENAME|OperationCode.OPERATION_WORKSPACE_CANDIDATES|OperationCode.OPERATION_WORKSPACE_CLOSE|OperationCode.OPERATION_WORKSPACE_COLLECT|OperationCode.OPERATION_WORKSPACE_CREATE|OperationCode.OPERATION_WORKSPACE_EXTEND|OperationCode.OPERATION_WORKSPACE_FOCUS|OperationCode.OPERATION_WORKSPACE_GET|OperationCode.OPERATION_WORKSPACE_LIST|OperationCode.OPERATION_WORKSPACE_MOVE|OperationCode.OPERATION_WORKSPACE_PIN|OperationCode.OPERATION_WORKSPACE_RENAME|OperationCode.OPERATION_WORKSPACE_RESOURCES|OperationCode.OPERATION_WORKSPACE_STOP|OperationCode.OPERATION_WORKSPACE_UNPIN|OperationCode.OPERATION_WORKTREE_CREATE|OperationCode.OPERATION_WORKTREE_LIST|OperationCode.OPERATION_WORKTREE_OPEN|OperationCode.OPERATION_WORKTREE_REMOVE` |
| `surface:semantic_ansi_kitty` | `logical_surface` | `LINK_PRESENTATION` | `PresentationEncoding.PRESENTATION_ENCODING_SEMANTIC_CELLS|PresentationEncoding.PRESENTATION_ENCODING_ANSI_BYTES|StreamOpen.graphics_blob` |
| `surface:terminal_attach` | `logical_surface` | `LINK_CONTROL` | `PresentationControl.terminal_attach|PresentationControl.terminal_observe|PresentationControl.terminal_takeover` |
| `surface:terminal_input_scroll_resize` | `logical_surface` | `LINK_STREAM` | `Envelope.input_batch|StreamOpen.terminal_input` |

Matrix count: **648** records, **0** unmapped.
