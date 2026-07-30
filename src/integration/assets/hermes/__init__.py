"""Hermes plugin installed by Axis to report agent lifecycle state."""

# AXIS_INTEGRATION_ID=hermes
# AXIS_INTEGRATION_VERSION=3

from __future__ import annotations

import os
import subprocess
import time

_SOURCE = "axis:hermes"
_AGENT = "hermes"


def _base_params() -> tuple[str, str] | None:
    if os.environ.get("AXIS_ENV") != "1":
        return None
    pane_id = os.environ.get("AXIS_PANE_ID", "").strip()
    axis_bin = os.environ.get("AXIS_BIN_PATH", "").strip()
    return (pane_id, axis_bin) if pane_id and axis_bin else None


def _send(operation: str, params: dict) -> None:
    base = _base_params()
    if base is None:
        return
    pane_id, axis_bin = base
    args = [axis_bin, "pane", operation, pane_id, "--source", _SOURCE,
            "--agent", _AGENT, "--seq", str(time.time_ns())]
    if state := params.get("state"):
        args += ["--state", state]
    if session_id := params.get("agent_session_id"):
        args += ["--agent-session-id", session_id]
    try:
        subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, timeout=2, check=False)
    except Exception:
        pass


def _session_id(kwargs: dict) -> str | None:
    value = kwargs.get("session_id")
    if isinstance(value, str) and value:
        return value
    return None


def _report(state: str, **kwargs) -> None:
    params = {"state": state}
    session_id = _session_id(kwargs)
    if session_id:
        params["agent_session_id"] = session_id
    _send("report-agent", params)


def _working(**kwargs) -> None:
    _report("working", **kwargs)


def _blocked(**kwargs) -> None:
    _report("blocked", **kwargs)


def _idle(**kwargs) -> None:
    _report("idle", **kwargs)


def register(ctx):
    ctx.register_hook("on_session_start", _idle)
    ctx.register_hook("pre_llm_call", _working)
    ctx.register_hook("pre_api_request", _working)
    ctx.register_hook("pre_tool_call", _working)
    ctx.register_hook("post_tool_call", _working)
    ctx.register_hook("pre_approval_request", _blocked)
    ctx.register_hook("post_approval_response", _working)
    ctx.register_hook("post_llm_call", _idle)
    ctx.register_hook("on_session_end", _idle)
