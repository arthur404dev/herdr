# Axis Link Task 11 atomic cutover

Task 11 contracts the migration branch to one runtime client/server protocol: Axis Link v1 over the canonical session endpoint. Local Unix/named-pipe carriers, OpenSSH, and NetBird transport unchanged Link frames. The only non-client/server exceptions are the finite signed bootstrap installer and local server-to-server handoff.

## Deleted runtime paths

- `src/protocol/wire.rs`: legacy bincode `ClientMessage`/`ServerMessage` protocol and framing.
- `src/client/legacy.rs`, `src/client/input.rs`, `src/client/input/windows_vti.rs`: legacy client transport/input implementation; retained shared types live under `src/protocol/`.
- `src/server/legacy_client_transport.rs`, `src/server/socket_paths.rs`: second client socket and derived path aliases.
- `src/api/server.rs`, `src/api/subscriptions.rs`, `src/api/wait.rs`: JSON socket listener, newline dispatcher, and socket-owned wait/subscription machinery.
- `src/server/tcp_gateway.rs`, `src/remote/port_forward.rs`: feature TCP gateway and forwarding protocol.
- `src/host_control.rs`: host-control transport and runtime helper.
- `src/server/clipboard_image.rs`: one-off clipboard transfer path.
- `scripts/smoke_live_handoff_sessions.sh`: obsolete dual-socket/JSON smoke helper.
- `src/server/link_operations/compat.rs`, `src/server/link_operations/pane.rs`: temporary Link-to-JSON translation and pane catch-all.
- Legacy client/server integration tests whose only subject was a deleted transport.

The `bincode` dependency and all legacy protocol-version/framing code are removed. `AXIS_SOCKET_PATH` is the only endpoint override; the former client-socket override and derived `axis-client.sock` path no longer exist.

## Typed operation contraction

The temporary `src/server/link_operations/compat.rs` Link-to-API translator is deleted. Every exact-service operation decodes generated Protobuf arguments, calls a typed owner-thread App entrypoint, and constructs a generated `OperationResult` directly. Local JSON/SDK response structs remain presentation formats only; they are not a server protocol or Link dispatch path.

Operation ownership is split by closed families under `src/server/link_operations/`: session, workspace, worktree, tab, layout, agent, pane query/control/geometry/structure/input/metadata, plugin management/actions/panes, effects, ports, and updates. Unknown service operations fail with `UNSUPPORTED_OPERATION`; no compatibility fallback is consulted.

## Recurrence guard

`scripts/communication_inventory.py` rejects every deleted legacy file, stale `#[path]` alias, unclassified IPC primitive, unreviewed process-stdio helper, and unreviewed bind/connect/accept/framing site. Bootstrap and handoff exception sets are exact rather than directory-based. CI, preview, release, and package preparation run the cutover guard.

Generated communication inventory, architecture allowlist, Link descriptor, ProtoJSON, JSON Schema, and protocol docs are regenerated after contraction. Package inputs explicitly include the Link proto, descriptor, contract, generated Rust, and schema assets.

## Compatibility and recovery boundary

There is no mixed-version runtime fallback. A compatible peer negotiates Axis Link. An incompatible or absent server may use only the bounded signed bootstrap installer and then reconnect over Link. Transactional update rollback and local handoff recovery remain the boundaries established in Task 10; no deleted protocol can be reconstructed at runtime.

## Validation

Final evidence records:

- architecture guard and zero-residue searches;
- generated inventory/schema clean-diff checks;
- focused operation-family and old-peer incompatibility tests;
- clean package/build smoke;
- Linux, macOS-target, and Windows-target compile gates;
- full serial `just check`;
- independent no-rogue-path review.
