# Axis Link Task 12 final acceptance

Status: **blocked on external native/live acceptance; local implementation and verification pass**

This report verifies the completed Axis Link-only architecture in the isolated
`feature/axis-link` worktree. It does not approve a commit, merge, preview,
stable release, or root-doc promotion.

## Contract identity

- Base commit: `b9bc4d6624440ce89a29868a8266727e6d2f366d`.
- Protobuf SHA-256: `8cd01a394cd96888b60e710272d49b63bed340c860f21c170ad04c30c86516a6`.
- Descriptor SHA-256: `763ed30d7bd707085363ab64b11e30e8a06c2f050a5f412ee3553e6df756d1a6`.
- Closed contract: 121 operations, four roles, 13 operation domains, 13
  operation capabilities, nine stream authorization rows, and 15 update
  transitions.
- Communication inventory: 647 records, 246 exact production source sites,
  zero unclassified sites.
- Runtime client/server protocols: Axis Link only. The exact finite exceptions
  remain signed bootstrap installation and local server-to-server FD handoff.
- Endpoint override: `AXIS_SOCKET_PATH` only.

## Acceptance traceability

| Contract area | Executable evidence |
| --- | --- |
| Framing, malformed input, bounds, and closed typing | `core::tests::codec_rejects_lengths_before_body_allocation_and_truncation`, `malformed_and_newer_missing_body_are_fatal`, `exact_max_frame_is_valid_and_max_plus_one_rejects_before_allocation`, recursive wire-depth tests, schema validation suite. |
| Principal, handshake, role, and capability matrix | `attachment::tests::hello_is_validated_and_frozen_from_transport_evidence`, `compiled_grants_match_ratified_contract`, `generated_contract_authorizes_every_operation_and_stream_conjunctively`, `port_operation_and_attachment_authorization_matrix_is_exact`. |
| Replay and reconnect | `nonce_binding_expiry_replay_redaction_and_concurrent_winner`, `provisional_reconnect_consumes_once_then_runs_canonical_activation`, `core::tests::reconnect_snapshot_restores_sequence_and_admission`, Doctor nonce/provisional diagnostics. |
| Requests, cancellation, deadlines, and idempotency | `runtime::tests::request_validation_quota_cancel_deadline_disconnect_and_commit_races`, `request_deadline_caps_permissions_and_non_idempotent_keys_are_exact`, `concurrent_idempotency_executes_once_replays_and_detects_collisions`, shared-execution cancellation tests. |
| Revisioned domains and resync | `retention_is_exactly_512_then_gap_requires_resync`, `projection_gap_is_atomic_and_two_clients_converge_via_snapshot`, `subscription_fence_orders_concurrent_mutation_and_clients_are_independent`, `revision_overflow_rotates_identity_and_forces_full_snapshots`. |
| Queues, fairness, and slow consumers | `core::tests::queue_bounds_reserve_coalescing_and_hard_close_without_enqueue`, `weighted_round_robin_has_exact_cycle_and_no_starvation`, `control_flood_and_bidirectional_saturation_preserve_progress`, `fake_time_drives_liveness_and_slow_consumer`. |
| Stream lifecycle and accounting | `stream::tests::blob_transition_credit_hash_length_and_tombstone_are_exact`, `accept_credit_half_close_finish_complete_and_abort_matrix`, malformed/race tests, and `runtime::tests::link_streams_reports_authoritative_local_counters`. |
| Staging and file safety | `staging::tests::root_owner_mode_directory_and_symlink_checks_fail_closed`, root/source replacement race tests, exact-FD finalization/collision tests, startup GC and export cleanup tests. |
| Clipboard, browser, and host effects | `client_runtime` authority/digest/cleanup tests, `runtime::tests::server_clipboard_effect_derives_inner_authority_and_rejects_wrong_capability`, live fake clipboard/browser routing, and actual-path redaction canaries. |
| Port catalog and relay | `tests/port_link.rs`, `server::port_relay` stale/revoke/disconnect/accounting tests, and two production-path live relay runs covering publish, map, bytes, dual half-close, removal, and cleanup. |
| Updates, rollback, and handoff | Update manifest known-answer/signature/target/channel/anti-rollback tests; server update crash/rollback matrix; handoff pre/post-commit fault tables; live pane/PTY/listener-preserving handoff. |
| Unix and Windows replacement | Unix FD ownership/fault tests and live handoff; Windows typed drain/reconnect fault table and target Clippy. Native Windows execution remains external. |
| Old/minor/malicious peers | Protocol-edge negotiation, wire preflight, slow-consumer, replay, wrong-state, wrong-identity, quota, and update-policy tests. No compatibility fallback is reachable. |
| Observability and redaction | `link peers|inspect|capabilities|domains|streams|events|doctor`; live stream counters; capture-time/origin event provenance; Doctor domain/attachment/reconnect/cleanup/queue/stream/update invariants; actual browser query, clipboard, file metadata, artifact, argv/env, nonce, and capability canaries absent from ProtoJSON. |
| External Protobuf and ProtoJSON | `scripts/axis_link_external_consumer.py`: 362,993-byte descriptor, 56-byte framed request, 121 operation codes, canonical ProtoJSON; 29 schema tests. |
| Architecture and package recurrence | Communication inventory and exact physical-site allowlist; deleted-path and dependency guards; generated clean-diff; package-content assertions for Link assets and absence of legacy paths/bincode. |

## Local and cross-target results

- Final serial `NEXTEST_TEST_THREADS=1 just check`: 3,194/3,194 Nextest
  tests passed, four skipped; 124 maintenance tests; 29 schema tests; Windows
  target Clippy; four schema targets; Bun integration and marketplace tests.
- Runtime observability tests: 73/73. Attachment lifecycle tests: 20/20.
- Clean native `cargo check --all-targets --locked`: pass.
- Full `aarch64-apple-darwin` binary check: pass.
- Generated schema clean-diff: pass; 13 generated artifacts current.
- External consumer and `cargo package --no-verify` content gate: pass; 830
  packaged files, Link contract assets present, guarded legacy paths absent.
- Full registry package verification is still constrained by the pre-existing
  unpublished patched `portable-pty` API. Package contents and release binary
  guards pass; this report does not treat `--no-verify` as registry publication.

## Live Linux evidence

| Scenario | Result | Evidence SHA-256 |
| --- | --- | --- |
| Port publish/catalog/map/relay/removal, two runs | pass | `5906d59b383dd73c40cb58fc1f2518bfa096c69da62af66766a41a5708791d54` |
| Clipboard/browser exact-owner routing with fake OS tools, two runs | pass | `f02d1f81aa7aa01cbcb9b014659297008b6eaee9a793be515e78dc37203da3bf` |
| Pane/PTY/listener-safe live handoff, 15 tests | pass | `1282b2aeefdf42d4f87c5f7a6de4f61abb9a845fdfa56aa0c42694bdc3349188` |
| Signed manifest verifier, 10 tests | pass | `7ed444b4f20b58121febb1a81853a763294243cf8004225b9fb22f57e49b7d4c` |
| Update coordinator and rollback, 24 tests | pass | `1ee2fcc1bbab2e9842098de2f9908c73be815903eed6e9040bd327ffb3f23859` |
| Version broadcast | pass | `68b2b9ae3f1c786c534a33f157fe45f547274b46d4d34dcaedcc852c7634434e` |
| Task-owned process/socket cleanup | pass | `5104885ebe76e1752b7c5cab6e4f6e2eeb229f1838fd3f9a50a16c079423bcee` |
| Live systemd/cgroup stop | **blocked**: no delegated cgroup stop capability | `20c07dcfdf7018b47028b30158ca1447eab5d859868f503066549d9c958470f8` |

The live artifacts are under `.tui-live-checkpoint/` and contain no production
keys, reconnect nonces, clipboard payloads, artifact bytes, environment
secrets, or browser query data.

## Build and package artifacts

| Artifact | SHA-256 |
| --- | --- |
| Final full check log | `03463296dbe396ed82d53c5ff98344c61cb07f5f125b0c4ccf80c9ed80b13c40` |
| Final clean native build log | `029e36a57900df136376e3824cd8f649a7608480c15d0a5152d23354f85730b1` |
| Final macOS target check log | `78b1a3512674b2ca8a286b3c122c80b50018d5026b2394bfbbcc7dde98de72f2` |
| External consumer/package gate log | `b762cb0aaefa776d5e8f8bf7d085300246924c45e39e37d8b98c626c7d5866b3` |

## Independent final roundtable

Four fresh read-only reviewers inspected the exact candidate and evidence:

| Role | Verdict | Internal required fixes |
| --- | --- | --- |
| Protocol | **blocked** on external gates | none |
| Security | **blocked** on external gates | none |
| Cross-platform/operations | **blocked** on external gates | none |
| Maintainer/architecture | **blocked** on external gates | none |

The reconciled verdict is unanimous: the local implementation is internally
ready, the prior observability omission is closed, and no compatibility or
architecture defect remains; Task 12 must not be completed because native,
real-peer, delegated-cgroup, and production-key evidence is unavailable. The
roundtable must rerun against the exact candidate after those gates pass.

## Changed-file inventory

The complete migration branch currently has 179 tracked files changed and 99
untracked files (221 status entries); the dirty state predates this final gate
and remains intentionally uncommitted. The final observability correction and
acceptance evidence touched only:

- `src/protocol/axis_link_v1/runtime.rs`;
- `src/protocol/axis_link_v1/attachment.rs`;
- `tools/link-schema/src/main.rs`;
- `proto/generated/SHA256SUMS` through deterministic regeneration;
- `docs/next/AXIS_LINK_V1_SCHEMA_AUDIT.md`;
- the English CLI and English/Japanese/Chinese Axis Link API pages; and
- this Task 12 acceptance report.

No root stable documentation, release metadata, package version, commit, tag,
branch publication, or deployment was changed.

## Non-waived external blockers

Task 12 and release readiness remain blocked until all of these produce live
evidence against this exact candidate:

1. a Linux user/systemd environment with delegated cgroup stop capability;
2. a designated reachable OpenSSH peer and NetBird peer for attach, reconnect,
   and port mapping;
3. native macOS execution for carrier ownership and client effects;
4. native Windows execution for named-pipe SID/ACL and typed reconnect behavior;
5. reviewed production Ed25519 release public keys/sequences and protected
   signer provisioning. Production update admission remains disabled while the
   policy is empty.

No compatibility transport, test key, fallback signer, weakened cgroup policy,
or synthetic peer may satisfy these gates. Root stable docs and release actions
remain out of scope until the blockers are cleared and Task 12 is rerun.
