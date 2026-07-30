#!/bin/sh
# installed by axis
# managed by axis; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# AXIS_INTEGRATION_ID=claude
# AXIS_INTEGRATION_VERSION=7

set -eu

action="${1:-}"
hook_input_file="$(mktemp "${TMPDIR:-/tmp}/axis-claude-hook.XXXXXX")" || exit 0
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

source = "axis:claude"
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

hook_event_name = str(hook_input.get("hook_event_name") or "")
is_subagent = bool(hook_input.get("agent_id"))
if is_subagent:
    raise SystemExit(0)
if hook_event_name == "SubagentStop":
    # SubagentStop is a completion event. Older Axis integrations mapped it
    # to durable working, but Claude recap/away-summary can emit it after the
    # main turn has already stopped. Never let it revive an idle pane.
    raise SystemExit(0)
request_id = f"{source}:{int(time.time() * 1000)}:{random.randrange(1_000_000):06d}"
report_seq = time.time_ns()
session_id = hook_input.get("session_id")
agent_session_id = session_id if isinstance(session_id, str) and session_id else None
transcript_path = hook_input.get("transcript_path")
agent_session_path = transcript_path if isinstance(transcript_path, str) and transcript_path else None
session_start_source = hook_input.get("source") if hook_event_name == "SessionStart" else None
if not isinstance(session_start_source, str) or not session_start_source:
    session_start_source = None
if agent_session_id:
    params = {
        "pane_id": pane_id,
        "source": source,
        "agent": "claude",
        "seq": report_seq,
        "agent_session_id": agent_session_id,
    }
    if agent_session_path:
        params["agent_session_path"] = agent_session_path
    if session_start_source:
        params["session_start_source"] = session_start_source
    request = {
        "id": request_id,
        "method": "pane.report_agent_session",
        "params": params,
    }
else:
    raise SystemExit(0)

try:
    args = [axis_bin, "pane", "report-agent-session", pane_id, "--source", source,
            "--agent", "claude", "--seq", str(report_seq),
            "--agent-session-id", agent_session_id]
    if agent_session_path:
        args += ["--agent-session-path", agent_session_path]
    if session_start_source:
        args += ["--session-start-source", session_start_source]
    subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, timeout=2, check=False)
except Exception:
    pass
PY
