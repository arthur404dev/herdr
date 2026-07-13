#!/bin/sh
set -eu

repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
repo=$repo python3 - <<'PY'
import os
import socket
import subprocess
import tempfile
from pathlib import Path

repo = Path(os.environ["repo"])
with tempfile.TemporaryDirectory(prefix="axis-installed-sentinel.") as outer:
    outer = Path(outer)
    real_home = outer / "real-home"
    sentinel = real_home / ".config/axis-dev/axis.sock"
    sentinel.parent.mkdir(parents=True)
    (real_home / ".ssh").mkdir()
    (real_home / ".ssh/id_secret").write_text("must stay private")
    server = socket.socket(socket.AF_UNIX)
    server.bind(str(sentinel))
    server.listen()
    server.settimeout(0.2)

    child = r'''
import os, socket
from pathlib import Path

assert os.environ["HOME"] != os.environ["REAL_HOME"]
assert Path(os.environ["HOME"]).parent == Path(os.environ["XDG_RUNTIME_DIR"]).parent
assert os.environ["CARGO_HOME"] == os.environ["EXPECTED_CARGO_HOME"]
assert os.environ["RUSTUP_HOME"] == os.environ["EXPECTED_RUSTUP_HOME"]
assert os.environ["GIT_CONFIG_GLOBAL"] == "/dev/null"
assert os.environ["GIT_CONFIG_NOSYSTEM"] == "1"
assert os.environ["GIT_SSH_COMMAND"] == "ssh -F /dev/null"
assert "AXIS_ENV" not in os.environ
assert "AXIS_CONFIG_PATH" not in os.environ
assert "AXIS_LIVE_SYSTEMD_TEST" not in os.environ
os.environ.pop("AXIS_SOCKET_PATH", None)
os.environ.pop("AXIS_CLIENT_SOCKET_PATH", None)
fallback = Path(os.environ["XDG_CONFIG_HOME"]) / "axis-dev/axis.sock"
assert not fallback.exists()
os.environ.pop("AXIS_CONFIG_PATH", None)
assert not (Path.home() / ".ssh/id_secret").exists()
assert not (Path(os.environ["HOME"]) / ".ssh/id_secret").exists()
sock = socket.socket(socket.AF_UNIX)
try:
    sock.connect(str(fallback))
except OSError:
    pass
else:
    sock.sendall(b"stop\n")
    raise AssertionError("contacted a socket outside the hermetic sandbox")
'''
    env = os.environ.copy()
    env.update({
        "HOME": str(real_home),
        "REAL_HOME": str(real_home),
        "CARGO_HOME": str(outer / "toolchains/cargo"),
        "RUSTUP_HOME": str(outer / "toolchains/rustup"),
        "EXPECTED_CARGO_HOME": str(outer / "toolchains/cargo"),
        "EXPECTED_RUSTUP_HOME": str(outer / "toolchains/rustup"),
        "AXIS_ENV": "1",
        "AXIS_CONFIG_PATH": str(outer / "installed-config.toml"),
        "AXIS_SOCKET_PATH": str(sentinel),
        "AXIS_CLIENT_SOCKET_PATH": str(outer / "installed-client.sock"),
        "AXIS_LIVE_SYSTEMD_TEST": "1",
    })
    subprocess.run(
        [str(repo / "scripts/hermetic-test-runner.sh"), "python3", "-c", child],
        check=True,
        env=env,
    )
    try:
        server.accept()
    except TimeoutError:
        pass
    else:
        raise AssertionError("sentinel installed/default Axis socket was contacted")
    finally:
        server.close()
PY
