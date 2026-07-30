#!/usr/bin/env python3
"""Dependency-free external Axis Link descriptor/ProtoJSON conformance consumer."""

import argparse
import base64
import json
import struct
from pathlib import Path


def read_varint(data: bytes, offset: int) -> tuple[int, int]:
    value = 0
    shift = 0
    while offset < len(data) and shift < 70:
        byte = data[offset]
        offset += 1
        value |= (byte & 0x7F) << shift
        if byte < 0x80:
            return value, offset
        shift += 7
    raise ValueError("truncated or overflowing varint")


def fields(data: bytes) -> dict[int, list[object]]:
    result: dict[int, list[object]] = {}
    offset = 0
    while offset < len(data):
        key, offset = read_varint(data, offset)
        number, wire = key >> 3, key & 7
        if number == 0:
            raise ValueError("zero field number")
        if wire == 0:
            value, offset = read_varint(data, offset)
        elif wire == 2:
            length, offset = read_varint(data, offset)
            end = offset + length
            if end > len(data):
                raise ValueError("truncated length-delimited field")
            value, offset = data[offset:end], end
        else:
            raise ValueError(f"fixture uses unsupported wire type {wire}")
        result.setdefault(number, []).append(value)
    return result


def consume(root: Path) -> dict[str, object]:
    framed = (root / "docs/next/schema/fixtures/client-hello.bin").read_bytes()
    declared = struct.unpack(">I", framed[:4])[0]
    if not 0 < declared <= 1_048_576 or declared != len(framed) - 4:
        raise ValueError("invalid Axis Link frame prefix")
    envelope = fields(framed[4:])
    if envelope[1] != [1] or envelope[5] != [1] or envelope[6] != [1]:
        raise ValueError("unexpected envelope scalar fields")
    if len(envelope[3][0]) != 16 or len(envelope[4][0]) != 16:
        raise ValueError("identifier length mismatch")
    request = fields(envelope[40][0])
    if request[1] != [1] or request[2] != [51] or request[3] != [5000]:
        raise ValueError("request correlation/operation mismatch")
    if fields(request[5][0]).get(1) != [b""]:
        raise ValueError("operation arguments are not the closed empty variant")

    protojson = json.loads((root / "docs/next/schema/fixtures/client-hello.json").read_text())
    if not isinstance(protojson["messageId"], str) or protojson["messageId"] != "1":
        raise ValueError("ProtoJSON u64 is not a decimal string")
    if len(base64.b64decode(protojson["serverInstanceId"], validate=True)) != 16:
        raise ValueError("ProtoJSON bytes are not canonical base64")
    if protojson["priority"] != "PRIORITY_CONTROL":
        raise ValueError("ProtoJSON enum is not symbolic")

    descriptor = (root / "proto/generated/axis_link_v1_descriptor.bin").read_bytes()
    for marker in (
        b"axis.link.v1",
        b"Envelope",
        b"OperationCode",
        b"UpdateManifest",
        b"PaneNeighborArguments",
        b"PaneLayoutState",
        b"AgentExplainResult",
        b"WorktreeListResult",
    ):
        if marker not in descriptor:
            raise ValueError(f"descriptor missing {marker!r}")
    schema = json.loads((root / "docs/next/schema/axis-link-v1.schema.json").read_text())
    envelope_schema = schema["$defs"]["axis.link.v1.Envelope"]
    if envelope_schema["additionalProperties"] is not False:
        raise ValueError("JSON Schema does not reject unknown request fields")
    request_schema = schema["$defs"]["axis.link.v1.Request"]
    if request_schema["additionalProperties"] is not False:
        raise ValueError("typed Automation requests accept unknown fields")
    operations = schema["$defs"]["axis.link.v1.OperationCode"]["enum"]
    if len(operations) != 122 or "OPERATION_PING" not in operations:
        raise ValueError("typed Automation operation registry is incomplete")
    arguments_schema = schema["$defs"]["axis.link.v1.OperationArguments"]
    if arguments_schema["additionalProperties"] is not False:
        raise ValueError("typed Automation arguments accept unknown variants")
    neighbor_schema = schema["$defs"]["axis.link.v1.PaneNeighborArguments"]
    if set(neighbor_schema["properties"]) != {"target", "direction"}:
        raise ValueError("pane neighbor arguments are not exact")
    neighbor_json = json.loads(
        (root / "docs/next/schema/fixtures/pane-neighbor.json").read_text()
    )
    arguments = neighbor_json["request"]["arguments"]["paneNeighbor"]
    if arguments["direction"] != "DIRECTION_LEFT" or arguments["target"] != {"paneId": "pane-7"}:
        raise ValueError("pane neighbor ProtoJSON fixture is not canonical")
    return {
        "frame_bytes": declared,
        "request_id": request[1][0],
        "operation": "OPERATION_PING",
        "descriptor_bytes": len(descriptor),
        "operation_codes": len(operations) - 1,
        "protojson": "canonical",
    }


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    print(json.dumps(consume(args.root), sort_keys=True))


if __name__ == "__main__":
    main()
