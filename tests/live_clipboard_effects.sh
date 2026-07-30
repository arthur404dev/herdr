#!/usr/bin/env bash
set -euo pipefail
ROOT=/home/arthur/Workspace/worktrees/personal/axis/axis-link
cd "$ROOT"
EVIDENCE=${AXIS_LIVE_EVIDENCE:-$ROOT/.tui-live-checkpoint/task9-live-clipboard-effects.log}
for tool in cargo script sha256sum; do
  command -v "$tool" >/dev/null || { echo "SKIP: missing $tool"; exit 77; }
done
mkdir -p "$(dirname "$EVIDENCE")"
ZIG_TMP=$(mktemp -d /tmp/axis-link-zig-clipboard.XXXXXX)
cleanup() {
  [[ -d $ZIG_TMP && -O $ZIG_TMP && $ZIG_TMP == /tmp/axis-link-zig-clipboard.* ]] && rm -rf "$ZIG_TMP"
}
trap cleanup EXIT INT TERM
export ZIG_GLOBAL_CACHE_DIR="$ZIG_TMP/global"
export ZIG_LOCAL_CACHE_DIR="$ZIG_TMP/local"
cargo build --manifest-path "$ROOT/Cargo.toml" --bin axis
: >"$EVIDENCE"
for run in 1 2; do
  AXIS_LIVE_BIN="$ROOT/target/debug/axis" AXIS_LIVE_EVIDENCE="$EVIDENCE" \
    cargo test --manifest-path "$ROOT/Cargo.toml" remote::bridge::tests::live_production_clipboard_effects -- --ignored --exact --nocapture || {
      echo "--- bounded task9 logs ---" >&2
      find /tmp -maxdepth 2 -type f -path '/tmp/axis-live-clipboard-*/*log' -print -exec tail -n 80 {} \; 2>/dev/null >&2 || true
      exit 1
    }
done
