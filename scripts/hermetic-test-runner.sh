#!/bin/sh
set -eu

if [ "$#" -eq 0 ]; then
  echo "usage: $0 command [args...]" >&2
  exit 2
fi

original_home=${HOME:-/nonexistent}
export CARGO_HOME=${CARGO_HOME:-${original_home:+$original_home/.cargo}}
export RUSTUP_HOME=${RUSTUP_HOME:-${original_home:+$original_home/.rustup}}
repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
# Keep Zig's dependency cache across hermetic invocations. It contains build output only,
# lives under ignored target/, and avoids repeated downloads/rebuilds without exposing HOME.
export ZIG_GLOBAL_CACHE_DIR=${AXIS_TEST_ZIG_GLOBAL_CACHE_DIR:-$repo_root/target/zig-global-cache}
mkdir -p "$ZIG_GLOBAL_CACHE_DIR"

sandbox=$(mktemp -d "${TMPDIR:-/tmp}/axis-test.XXXXXX")
cleanup() {
  trap - EXIT HUP INT TERM
  rm -rf -- "$sandbox"
}
trap cleanup EXIT HUP INT TERM

mkdir -m 700 "$sandbox/home" "$sandbox/config" "$sandbox/cache" "$sandbox/data" "$sandbox/state" "$sandbox/runtime" "$sandbox/gnupg"
export HOME="$sandbox/home"
export XDG_CONFIG_HOME="$sandbox/config"
export XDG_CACHE_HOME="$sandbox/cache"
export XDG_DATA_HOME="$sandbox/data"
export XDG_STATE_HOME="$sandbox/state"
export XDG_RUNTIME_DIR="$sandbox/runtime"
export GNUPGHOME="$sandbox/gnupg"
export GIT_CONFIG_GLOBAL=/dev/null
export GIT_CONFIG_NOSYSTEM=1
export SSH_AUTH_SOCK="$sandbox/runtime/no-agent.sock"
export GIT_SSH_COMMAND="ssh -F /dev/null"
for name in $(env | sed -n 's/^\(AXIS_[A-Za-z0-9_]*\)=.*/\1/p'); do
  unset "$name"
done
unset DBUS_SESSION_BUS_ADDRESS
export AXIS_SOCKET_PATH="$sandbox/runtime/axis.sock"
export AXIS_CLIENT_SOCKET_PATH="$sandbox/runtime/axis-client.sock"

"$@"
