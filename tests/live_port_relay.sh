#!/usr/bin/env bash
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
EVIDENCE=${AXIS_LIVE_EVIDENCE:-$ROOT/.tui-live-checkpoint/task8-live-port-relay.log}
for tool in unshare ip script curl python3 sha256sum; do
  command -v "$tool" >/dev/null || { echo "SKIP: missing $tool"; exit 77; }
done
unshare -Ur true 2>/dev/null || { echo "SKIP: unprivileged user namespaces unavailable"; exit 77; }
unshare -Urn sh -c 'ip link set lo up' 2>/dev/null || { echo "SKIP: network namespaces unavailable"; exit 77; }
mkdir -p "$(dirname "$EVIDENCE")"
ZIG_TMP=$(mktemp -d /tmp/axis-link-zig-live.XXXXXX)
cleanup() {
  [[ -d $ZIG_TMP && -O $ZIG_TMP && $ZIG_TMP == /tmp/axis-link-zig-live.* ]] && rm -rf "$ZIG_TMP"
}
trap cleanup EXIT INT TERM
export ZIG_GLOBAL_CACHE_DIR="$ZIG_TMP/global"
export ZIG_LOCAL_CACHE_DIR="$ZIG_TMP/local"
cargo build --manifest-path "$ROOT/Cargo.toml" --bin axis
: >"$EVIDENCE"
for run in 1 2; do
  unshare -Ur env AXIS_LIVE_BIN="$ROOT/target/debug/axis" AXIS_LIVE_EVIDENCE="$EVIDENCE" \
    cargo test --manifest-path "$ROOT/Cargo.toml" remote::bridge::tests::live_production_port_relay -- --ignored --exact --nocapture
done
