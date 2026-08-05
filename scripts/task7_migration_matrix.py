#!/usr/bin/env python3
"""Generate/check the Task 7 legacy-API to Axis Link parity matrix."""

import argparse
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CONTRACT = ROOT / "proto/axis_link_v1_contract.json"
OUTPUT = ROOT / "docs/next/AXIS_LINK_TASK7_MIGRATION.md"


def render() -> str:
    contract = json.loads(CONTRACT.read_text())
    rows = [
        operation
        for operation in contract["operations"]
        if operation.get("schema_audit", {}).get("legacy_method")
    ]
    rows.sort(key=lambda operation: operation["schema_audit"]["legacy_method"])
    if len(rows) != 93:
        raise ValueError(f"expected 93 legacy methods, found {len(rows)}")

    lines = [
        "# Task 7 API migration and parity matrix",
        "",
        "This checked artifact closes every method from the retired newline-delimited JSON API. "
        "`MIGRATED` means the method is a fixed `OperationCode` with closed generated arguments, result, "
        "status, and error codes over an Automation-role Axis Link attachment. No row is a dynamic method tunnel.",
        "",
        "## Host and session boundary decisions",
        "",
        "| Surface | Status | Task 7 behavior | Rationale |",
        "| --- | --- | --- | --- |",
        "| Local session list/create/start/stopped reset/delete/default/refresh | LOCAL_IN_PROCESS | Filesystem and process orchestration; no protocol call | These operations can run before a session endpoint exists. |",
        "| Running-session status/inspect/stop/reset/handoff | SELECTED_SESSION_LINK | Fixed operations against the explicitly selected session endpoint | Runtime authority belongs to that session. |",
        "| Remote selected running session | SELECTED_SESSION_LINK | Transparent carrier transports Axis Link bytes | The carrier does not reinterpret operations or errors. |",
        "| Remote host-wide session list/inspect/create/start/stop/reset/delete | HOST_SESSION_LINK | Typed Automation Link operations through the configured default session authority | The fixed launcher may start an absent default authority; no shell, JSON, or stdin protocol is used. |",
        "| `src/client/legacy.rs`, `src/server/legacy_client_transport.rs` | DELETED | Legacy TUI transport was physically removed at the atomic cutover | Axis Link is the only runtime client/server path. |",
        "",
        "## All 93 retired JSON methods",
        "",
        "| # | Legacy method | Status | Fixed Link operation | Domain | Success status/result | Allowed Link errors |",
        "| ---: | --- | --- | --- | --- | --- | --- |",
    ]
    for index, operation in enumerate(rows, 1):
        audit = operation["schema_audit"]
        success = f"{operation['result']} / `{operation['result_value']}`"
        errors = ", ".join(operation["allowed_errors"])
        lines.append(
            f"| {index} | `{audit['legacy_method']}` | MIGRATED | `{operation['name']}` | "
            f"`{operation['domain']}` | `{success}` | `{errors}` |"
        )
    lines += [
        "",
        "## Error and stream parity",
        "",
        "Legacy success envelopes become the typed result shown above. Legacy invalid params, not-found, conflict, "
        "permission, capacity, deadline, unavailable, and internal failures become the operation's closed allowed "
        "`ErrorCode` set; unknown or mismatched operation/argument/result combinations are rejected by the Link runtime.",
        "",
        "Event waits no longer consume an unversioned JSON line stream. Automation subscribes with a domain and "
        "`after_revision`, applies contiguous deltas, rejects gaps, and resynchronizes from an authoritative snapshot.",
        "",
    ]
    return "\n".join(lines)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    expected = render()
    if args.check:
        if not OUTPUT.exists() or OUTPUT.read_text() != expected:
            raise SystemExit("Task 7 migration matrix is stale; run scripts/task7_migration_matrix.py")
        print("Task 7 migration matrix ok: 93 methods")
    else:
        OUTPUT.write_text(expected)
        print("wrote Task 7 migration matrix: 93 methods")


if __name__ == "__main__":
    main()
