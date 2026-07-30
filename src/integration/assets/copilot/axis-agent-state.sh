#!/bin/sh
# installed by axis
# managed by axis; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# AXIS_INTEGRATION_ID=copilot
# AXIS_INTEGRATION_VERSION=2

set -eu

hook_input_file="$(mktemp "${TMPDIR:-/tmp}/axis-copilot-hook.XXXXXX")" || exit 0
trap 'rm -f "$hook_input_file"' EXIT HUP INT TERM
cat >"$hook_input_file" 2>/dev/null || true

[ "${AXIS_ENV:-}" = "1" ] || exit 0
[ -n "${AXIS_BIN_PATH:-}" ] || exit 0
[ -n "${AXIS_PANE_ID:-}" ] || exit 0
command -v python3 >/dev/null 2>&1 || exit 0

AXIS_HOOK_INPUT_FILE="$hook_input_file" python3 - <<'PY'
import json
import os
import random
import subprocess
import time

source = "axis:copilot"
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
            parsed = json.loads(content)
            if isinstance(parsed, dict):
                hook_input = parsed
    except Exception:
        hook_input = {}

def first_text(*keys):
    for key in keys:
        value = hook_input.get(key)
        if isinstance(value, str) and value:
            return value
    return None

def normalize_event(event):
    return event.replace("_", "").replace("-", "").lower()

event = first_text("hook_event_name", "hookEventName")
if event:
    if normalize_event(event) != "sessionstart":
        raise SystemExit(0)
elif "prompt" in hook_input or first_text("tool_name", "toolName", "notification_type", "notificationType", "stop_reason", "stopReason", "reason"):
    raise SystemExit(0)

session_id = hook_input.get("session_id")
if not isinstance(session_id, str) or not session_id:
    session_id = hook_input.get("sessionId")
if not isinstance(session_id, str) or not session_id:
    raise SystemExit(0)

request = {
    "id": f"{source}:{int(time.time() * 1000)}:{random.randrange(1_000_000):06d}",
    "method": "pane.report_agent_session",
    "params": {
        "pane_id": pane_id,
        "source": source,
        "agent": "copilot",
        "agent_session_id": session_id,
        "seq": time.time_ns(),
    },
}

try:
    subprocess.run([axis_bin, "pane", "report-agent-session", pane_id,
                    "--source", source, "--agent", "copilot", "--seq", str(request["params"]["seq"]),
                    "--agent-session-id", session_id], stdin=subprocess.DEVNULL,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                   timeout=2, check=False)
except Exception:
    pass
PY
