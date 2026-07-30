# Axis Link Task 10 cutover

Task 10 moves peer identity and compatible updates onto Axis Link and replaces direct executable mutation with a signed, durable transaction.

## Runtime path

- Every negotiated attachment retains exact version, build ID, channel, target triple, protocol range, role, capabilities, state, and bounded queue/stream metrics in `runtime.peer_catalog`.
- Update artifacts use the canonical `ARTIFACT` stream. Canonical signed metadata, target/channel/protocol/time policy, key policy, and anti-rollback sequence are authenticated before staging allocation or receive credit. Length and SHA-256 are checked again at finalization.
- `UPDATE_STAGE` imports the receiver-owned finalized object into coordinator-owned durable storage. Sender IDs and paths never become local path authority.
- `UPDATE_ACTIVATE_REQUEST` freezes the exact participant set, drains new work, and runs `PREPARE -> VERIFY -> READY -> COMMIT -> OWNED`. The durable journal, active/prior pointers, release-key state, and sequence fences are fsynced and recovered fail closed.
- Unix replacement reuses the server-to-server descriptor handoff for PTYs and reconnect state. The predecessor releases the coordinator lock only after runtimes are frozen; the replacement validates exact transaction and executable identity before binding. Failures before ownership restore the prior server; committed failures restore the exact prior signed artifact without lowering anti-rollback state.
- Windows uses the same secure side-by-side artifact store and fails before commit because exact endpoint/ownership transfer is not yet available. There is no shell-installer fallback.

## Finite bootstrap

The only incompatible/missing-server exception is the closed `AXIS_BOOTSTRAP/1` state machine:

- probe: `axis __bootstrap probe --format axis-bootstrap-v1`
- install: fixed target OS, architecture, and channel enums
- stdin: one bounded big-endian-length signed envelope followed by one bounded artifact
- stdout: bounded `STATE`, terminal `READY`, or one terminal stable `ERROR`

Bootstrap accepts no command, shell, environment, destination path, session, pane, port, clipboard, or runtime operation. Remote OpenSSH/NetBird launchers use only these fixed argv forms. Hosts without a preinstalled audited launcher fail unsupported rather than downloading through a shell.

## Release trust

Stable and preview workflows create canonical signed manifest envelopes only on the protected `axis-release-signer` runner, using an inherited private-key file descriptor. Production verification remains intentionally fail closed until reviewed stable/preview public keys and admission sequences are supplied in `production_update_key_policies`.

## Validation

Focused coverage includes signature/key rotation vectors, preallocation rejection, upload credit and cleanup, durable stage/index recovery, symlink/hardlink/root replacement attacks, anti-rollback, every journal recovery class, exact two-release retention, pointer rollback, update operation arguments, remote bootstrap framing/argv, managed launch ownership, and the full Unix live-handoff suite. Cross-target schema smoke remains host-independent; native Windows/macOS runtime acceptance and NetBird cross-peer acceptance require their external environments.
