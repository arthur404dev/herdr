#!/bin/sh
# installed by axis
# managed by axis; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# AXIS_INTEGRATION_ID=qodercli
# AXIS_INTEGRATION_VERSION=2
#
# Reports qodercli session identity to axis. Registered as a Command hook
# in ~/.qoder/settings.json by `axis integration install qodercli` and
# invoked by qodercli's hook system on session start.
#
# qodercli (per https://docs.qoder.com/zh/cli/hooks) sends a JSON payload on
# stdin describing the hook event. This hook reads the session id from that
# payload.

set -eu

action="${1:-}"
hook_input_file="$(mktemp "${TMPDIR:-/tmp}/axis-qodercli-hook.XXXXXX")" || exit 0
trap 'rm -f "$hook_input_file"' EXIT HUP INT TERM
cat >"$hook_input_file" 2>/dev/null || true

case "$action" in
  session) ;;
  *) exit 0 ;;
esac

[ "${AXIS_ENV:-}" = "1" ] || exit 0
[ -n "${AXIS_BIN_PATH:-}" ] || exit 0
[ -n "${AXIS_PANE_ID:-}" ] || exit 0
command -v python3 >/dev/null 2>&1 || exit 0

AXIS_ACTION="$action" AXIS_HOOK_INPUT_FILE="$hook_input_file" python3 - <<'PY'
import json
import os
import random
import subprocess
import time

source = "axis:qodercli"
pane_id = os.environ.get("AXIS_PANE_ID")
axis_bin = os.environ.get("AXIS_BIN_PATH")
hook_input_file = os.environ.get("AXIS_HOOK_INPUT_FILE")

if not pane_id or not axis_bin:
    raise SystemExit(0)

hook_input = {}
if hook_input_file:
    try:
        with open(hook_input_file, encoding="utf-8") as handle:
            content = handle.read()
        if content.strip():
            hook_input = json.loads(content)
    except Exception:
        hook_input = {}

session_id = hook_input.get("session_id")
if not isinstance(session_id, str) or not session_id:
    raise SystemExit(0)

request_id = f"{source}:{int(time.time() * 1000)}:{random.randrange(1_000_000):06d}"
report_seq = time.time_ns()
request = {
    "id": request_id,
    "method": "pane.report_agent_session",
    "params": {
        "pane_id": pane_id,
        "source": source,
        "agent": "qodercli",
        "agent_session_id": session_id,
        "seq": report_seq,
    },
}

try:
    subprocess.run([axis_bin, "pane", "report-agent-session", pane_id,
                    "--source", source, "--agent", "qodercli", "--seq", str(report_seq),
                    "--agent-session-id", session_id], stdin=subprocess.DEVNULL,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                   timeout=2, check=False)
except Exception:
    pass
PY
