#!/usr/bin/env python3
"""Create and immediately verify a canonical Axis update manifest envelope."""

import argparse
import base64
import json
import os
import re
import struct
import subprocess
import sys
import tempfile

DOMAIN = b"AXIS-UPDATE-MANIFEST-V1\0"
CHANNELS = {"stable": 1, "preview": 2}
TARGETS = {
    "x86_64-unknown-linux-musl": (1, 1),
    "aarch64-unknown-linux-musl": (1, 2),
    "x86_64-apple-darwin": (2, 1),
    "aarch64-apple-darwin": (2, 2),
    "x86_64-pc-windows-msvc": (3, 1),
}
U32_MAX = (1 << 32) - 1
U64_MAX = (1 << 64) - 1


def varint(value: int) -> bytes:
    if value < 0 or value > U64_MAX:
        raise ValueError("integer is outside uint64 range")
    out = bytearray()
    while value > 0x7f:
        out.append((value & 0x7f) | 0x80)
        value >>= 7
    out.append(value)
    return bytes(out)


def field_varint(tag: int, value: int) -> bytes:
    return b"" if value == 0 else varint(tag << 3) + varint(value)


def field_bytes(tag: int, value: bytes) -> bytes:
    return b"" if not value else varint((tag << 3) | 2) + varint(len(value)) + value


def token(value: str, name: str, maximum: int, punctuation: str) -> bytes:
    pattern = rf"[A-Za-z0-9][A-Za-z0-9{re.escape(punctuation)}]{{0,{maximum - 1}}}"
    if not re.fullmatch(pattern, value):
        raise ValueError(f"invalid {name}")
    return value.encode("ascii")


def encode_manifest(args: argparse.Namespace) -> bytes:
    if args.channel not in CHANNELS:
        raise ValueError("unknown channel")
    if args.target_triple not in TARGETS:
        raise ValueError("unsupported target triple")
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,127}", args.key_id):
        raise ValueError("invalid key id")
    numbers = {
        "protocol major min": (args.protocol_major_min, U32_MAX),
        "protocol major max": (args.protocol_major_max, U32_MAX),
        "protocol minor max": (args.protocol_minor_max, U32_MAX),
        "size": (args.size, U64_MAX),
        "created": (args.created, U64_MAX),
        "expires": (args.expires, U64_MAX),
        "sequence": (args.sequence, U64_MAX),
    }
    if any(value < 0 or value > maximum for value, maximum in numbers.values()):
        raise ValueError("numeric input is outside its protobuf range")
    if args.protocol_major_min > args.protocol_major_max:
        raise ValueError("protocol minimum exceeds maximum")
    if args.size == 0 or args.sequence == 0:
        raise ValueError("size and sequence must be positive")
    if args.expires <= args.created:
        raise ValueError("expiry must be after creation")
    if not re.fullmatch(r"[0-9a-f]{64}", args.sha256):
        raise ValueError("sha256 must be 64 lowercase hexadecimal characters")
    target_os, target_arch = TARGETS[args.target_triple]
    values = (
        field_varint(1, 1),
        field_bytes(2, token(args.key_id, "key id", 128, "._-:")),
        field_varint(3, CHANNELS[args.channel]),
        field_bytes(4, token(args.version, "version", 128, ".+-")),
        field_bytes(5, token(args.build_id, "build id", 256, "._+-")),
        field_varint(6, args.protocol_major_min),
        field_varint(7, args.protocol_major_max),
        field_varint(8, args.protocol_minor_max),
        field_bytes(9, args.target_triple.encode("ascii")),
        field_varint(10, args.size),
        field_bytes(11, bytes.fromhex(args.sha256)),
        field_varint(12, args.created),
        field_varint(13, args.expires),
        field_varint(14, args.sequence),
        field_varint(15, target_os),
        field_varint(16, target_arch),
    )
    return b"".join(values)


def openssl(args: list[str], pass_fds: tuple[int, ...] = ()) -> bytes:
    result = subprocess.run(
        ["openssl", "pkeyutl", *args], stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, check=False, pass_fds=pass_fds,
    )
    if result.returncode:
        raise ValueError("OpenSSL signing or verification failed")
    return result.stdout


def sign(manifest: bytes, key_fd: int, public_key: str) -> tuple[bytes, bytes]:
    if key_fd < 0:
        raise ValueError("private key fd must be non-negative")
    try:
        os.fstat(key_fd)
    except OSError as error:
        raise ValueError("private key fd is not open") from error
    message = DOMAIN + struct.pack(">I", len(manifest)) + manifest
    with tempfile.TemporaryDirectory(prefix="axis-sign-") as directory:
        message_path = os.path.join(directory, "message")
        signature_path = os.path.join(directory, "signature")
        message_fd = os.open(message_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        try:
            os.write(message_fd, message)
        finally:
            os.close(message_fd)
        signature = openssl(
            ["-sign", "-rawin", "-in", message_path, "-inkey", f"/proc/self/fd/{key_fd}"],
            (key_fd,),
        )
        if len(signature) != 64:
            raise ValueError("OpenSSL returned a non-Ed25519 signature")
        signature_fd = os.open(signature_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        try:
            os.write(signature_fd, signature)
        finally:
            os.close(signature_fd)
        result = subprocess.run(
            ["openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-inkey", public_key,
             "-in", message_path, "-sigfile", signature_path], stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL, check=False,
        )
        if result.returncode:
            raise ValueError("signature verification failed")
    return signature, message


def encode_envelope(manifest: bytes, key_id: str, signature: bytes) -> bytes:
    update_signature = field_bytes(1, key_id.encode()) + field_bytes(2, signature)
    envelope = field_bytes(1, manifest) + field_bytes(2, update_signature)
    if envelope != field_bytes(1, manifest) + field_bytes(2, update_signature):
        raise ValueError("noncanonical envelope")
    return envelope


def parser() -> argparse.ArgumentParser:
    result = argparse.ArgumentParser(description=__doc__)
    result.add_argument("--key-id", required=True)
    result.add_argument("--channel", required=True, choices=tuple(CHANNELS))
    result.add_argument("--version", required=True)
    result.add_argument("--build-id", required=True)
    result.add_argument("--protocol-major-min", required=True, type=int)
    result.add_argument("--protocol-major-max", required=True, type=int)
    result.add_argument("--protocol-minor-max", required=True, type=int)
    result.add_argument("--target-triple", required=True)
    result.add_argument("--size", required=True, type=int)
    result.add_argument("--sha256", required=True)
    result.add_argument("--created", required=True, type=int)
    result.add_argument("--expires", required=True, type=int)
    result.add_argument("--sequence", required=True, type=int)
    result.add_argument("--public-key", required=True)
    result.add_argument("--private-key-fd", type=int, default=0)
    return result


def main(argv: list[str] | None = None) -> int:
    try:
        args = parser().parse_args(argv)
        manifest = encode_manifest(args)
        signature, _ = sign(manifest, args.private_key_fd, args.public_key)
        envelope = encode_envelope(manifest, args.key_id, signature)
        print(json.dumps({
            "key_id": args.key_id,
            "channel": args.channel,
            "version": args.version,
            "build_id": args.build_id,
            "target_triple": args.target_triple,
            "size": args.size,
            "sha256": args.sha256,
            "anti_rollback_sequence": args.sequence,
            "signed_manifest": base64.b64encode(envelope).decode("ascii"),
        }, separators=(",", ":")))
        return 0
    except (ValueError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
