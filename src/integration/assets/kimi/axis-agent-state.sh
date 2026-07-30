#!/bin/sh
# installed by axis
# managed by axis; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# AXIS_INTEGRATION_ID=kimi
# AXIS_INTEGRATION_VERSION=6

set -eu

action="${1:-}"
hook_input_file="$(mktemp "${TMPDIR:-/tmp}/axis-kimi-hook.XXXXXX")" || exit 0
trap 'rm -f "$hook_input_file"' EXIT HUP INT TERM
cat >"$hook_input_file" 2>/dev/null || true

case "$action" in
  session|working|blocked|idle) ;;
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

source = "axis:kimi"
agent = "kimi"
action = os.environ.get("AXIS_ACTION", "")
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
agent_session_id = session_id if isinstance(session_id, str) and session_id else None
request_id = f"{source}:{int(time.time() * 1000)}:{random.randrange(1_000_000):06d}"
report_seq = time.time_ns()

if action == "session":
    if not agent_session_id:
        raise SystemExit(0)
    request = {
        "id": request_id,
        "method": "pane.report_agent_session",
        "params": {
            "pane_id": pane_id,
            "source": source,
            "agent": agent,
            "agent_session_id": agent_session_id,
            "seq": report_seq,
        },
    }
else:
    params = {
        "pane_id": pane_id,
        "source": source,
        "agent": agent,
        "state": action,
        "seq": report_seq,
    }
    if agent_session_id:
        params["agent_session_id"] = agent_session_id
    request = {
        "id": request_id,
        "method": "pane.report_agent",
        "params": params,
    }

try:
    operation = "report-agent-session" if action == "session" else "report-agent"
    args = [axis_bin, "pane", operation, pane_id, "--source", source,
            "--agent", "kimi", "--seq", str(report_seq)]
    if action != "session":
        args += ["--state", action]
    if agent_session_id:
        args += ["--agent-session-id", agent_session_id]
    subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, timeout=2, check=False)
except Exception:
    pass
PY
