#!/bin/sh
set -eu

repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo"

if [ "${1:-}" != "--inner" ]; then
  if [ "${AXIS_LIVE_SYSTEMD_TEST:-}" != 1 ]; then
    echo "skipped: set AXIS_LIVE_SYSTEMD_TEST=1 to run isolated systemd governance tests" >&2
    exit 0
  fi
  exec scripts/hermetic-test-runner.sh env AXIS_LIVE_SYSTEMD_TEST=1 "$0" --inner
fi

session="governance-test-$(id -u)-$$-$(date +%s%N)"
export AXIS_SESSION="$session"
export AXIS_FORCE_SYSTEMD_CGROUP=1
zig=${ZIG:-$HOME/.local/share/mise/installs/zig/0.15.2/zig}
if [ ! -x "$zig" ]; then
  echo "error: Zig 0.15.2 not found; set ZIG to its absolute path" >&2
  exit 1
fi
export ZIG="$zig"

hash=$(printf %s "$session" | sha256sum | cut -c1-8)
unit="axis-session-$(id -u)-$hash.service"
cleanup() {
  systemctl --user stop "$unit" >/dev/null 2>&1 || true
}
trap cleanup EXIT HUP INT TERM

# Runs only the repository test binary; no installed Axis executable is used.
cargo nextest run --locked -E \
  'test(two_panes_and_descendant_aggregate_and_stop_is_isolated) | test(live_lifecycle_tick_collects_only_clean_owned_workspace)' \
  --test-threads 1 --status-level fail --final-status-level fail --failure-output immediate-final
