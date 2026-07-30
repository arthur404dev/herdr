# Axis Link Task 8 cutover inventory

## Port catalog record

The catalog is authoritative state; relay bytes are a Link stream. A representative record is:

```text
PortRecord {
  listener_id: <opaque 32-byte lifetime identity>,
  port: 3000,
  family: V4,
  bind_scope: Loopback,
  protocol: Tcp,
  generation: 1,
  available: true,
  local_address: "127.0.0.1",
  process_id: 1234,              # optional Linux discovery evidence
  process_start_time: 5678,      # optional Linux discovery evidence
  socket_inode: 9012,            # optional Linux discovery evidence
  network_namespace_id: "…",    # optional Linux discovery evidence
}
```

IDs are opaque. Consumers reconcile by `listener_id` and catalog generation; they must not treat a local relay socket or TCP tuple as pane transport identity.

## Producers by platform

- Linux automatically detects listeners and publishes catalog state in process. Detection is a state producer, not a network transport.
- macOS and Windows require explicit publication until an automatic producer is implemented. Explicit publication is also in-process state production.
- OpenSSH and NetBird remain transparent Axis Link byte carriers. They do not reserve or forward feature ports.

## Telemetry

Task 8 telemetry is bounded to Link operation/result status, catalog generation/change counts, relay open/close/error counts, and byte counts. It must not contain terminal payload bytes, credentials, command text, environment values, listener payloads, or stable local socket paths. Counts describe observed Link activity, not delivery guarantees; a missing close event after process loss is not proof that a relay remained active.

## Deleted implementation inventory

- `src/remote/port_forward.rs`: removed local feature-port reservation and forwarding helper.
- `src/server/tcp_gateway.rs`: removed feature TCP gateway listener and private framing protocol.
- `GatewayForward`, `AXIS_PORT_GATEWAY`, and SSH/NetBird `-L`: removed.
- Private listener-demand subscription helper: removed; catalog refresh is driven by approved Link operations/state production.
- `src/api/subscriptions.rs` and `src/api/wait.rs`: removed legacy private API stream/wait implementation.

The generated Task 7 Axis Link operation/result declarations remain compatibility inputs. They are not a TCP transport or permission to restore one.

## Acceptance evidence

Local production-path acceptance runs twice through the real server, explicit publication, transparent remote-client bridge, isolated remote FullApp client, loopback mapper, canonical `PORT_CONNECT` stream, and origin HTTP listener:

```sh
tests/live_port_relay.sh
```

`.tui-live-checkpoint/task8-live-port-relay.log` records two successful runs with the exact response body and SHA-256, origin request, request/response `StreamData`, both half-close directions, and mapping cleanup. `tests/port_link.rs` separately covers publication, rejection of wildcard/LAN binds, stale listener identity, and shutdown cleanup.

A cross-peer NetBird run remains an external acceptance check because no designated reachable Axis peer was available:

```sh
# PENDING EXTERNAL — NetBird remains a transparent Axis Link carrier
cargo run -- --remote <netbird-target> port list
```

Record the exact command, exit, redacted catalog identities, relay byte checks, and diagnostics when that peer is available.
