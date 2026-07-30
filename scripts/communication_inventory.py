#!/usr/bin/env python3
"""Check the reviewed Axis Link communication inventory (stdlib only)."""
from __future__ import annotations

import argparse, hashlib, json, re
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "docs/next/communication-inventory.json"
DOC = ROOT / "docs/next/COMMUNICATION_INVENTORY.md"
CLASSES = {"LINK_CONTROL", "LINK_REQUEST", "LINK_STATE", "LINK_STREAM", "LINK_PRESENTATION", "TRANSPORT_ONLY", "BOOTSTRAP_EXCEPTION", "SERVER_HANDOFF_EXCEPTION", "IN_PROCESS_NO_BOUNDARY", "DELETE"}
ENUMS = {
    "api_method": ("src/api/schema.rs", "Method", "client_to_server"),
    "api_result": ("src/api/schema/response.rs", "ResponseResult", "server_to_client"),
    "api_event": ("src/api/schema/events.rs", "EventKind", "server_to_client"),
    "api_subscription": ("src/api/schema/events.rs", "Subscription", "client_to_server"),
    "subscription_event_kind": ("src/api/schema/events.rs", "SubscriptionEventKind", "server_to_client"),
    "attachment_state": ("src/connection.rs", "AttachmentState", "server_to_client"),
}
# Explicit source boundaries. Tests and PTY internals are reviewed by exact path, never guessed from substrings.
EXCLUDED_SOURCE_FILES: set[str] = set()
TEST_ONLY_FILES = {"src/workspace/git/test_support.rs"}
PTY_INTERNAL_FILES = {"src/pty/fd.rs", "src/pty/backend/unix.rs", "src/pty/backend/windows.rs"}
SCHEMA_ROOT_FILES = ("src/connection.rs", "src/api/schema.rs")
LEGACY_FILES = {
    "src/api/server.rs",
    "src/api/subscriptions.rs",
    "src/api/wait.rs",
    "src/client/input.rs",
    "src/client/input/windows_vti.rs",
    "src/client/legacy.rs",
    "src/server/legacy_client_transport.rs",
    "src/server/link_operations/compat.rs",
    "src/server/link_operations/pane.rs",
    "src/server/socket_paths.rs",
    "src/server/clipboard_image.rs",
    "src/protocol/wire.rs",
    "src/remote/port_forward.rs",
    "src/server/tcp_gateway.rs",
    "src/host_control.rs",
    "scripts/smoke_live_handoff_sessions.sh",
}
# Exceptions are reviewed facts, not directory classifications.
BOOTSTRAP_SITES = {
    ("src/bootstrap.rs", "read_block", "framing_read"),
    ("src/bootstrap.rs", "read_len", "framing_read"),
    ("src/remote/host.rs", "base_command", "process_spawn"),
    ("src/remote/host.rs", "command", "process_spawn"),
    ("src/remote/host.rs", "run_bootstrap_command", "child_stdio"),
    ("src/update.rs", "write_framed", "framing_write"),
}
HANDOFF_SITES = {
    ("src/server/handoff.rs", symbol, primitive)
    for symbol, primitive in {
        ("accept_and_validate_on", "framing_write"),
        ("accept_with_timeout", "listener_accept"),
        ("bind_listener", "unix_socket"),
        ("receive", "framing_write"),
        ("receive", "unix_socket"),
        ("report_committed", "framing_write"),
        ("report_owned", "framing_write"),
        ("report_ready", "framing_write"),
        ("report_restored", "framing_write"),
        ("spawn_handoff_import", "process_spawn"),
        ("spawn_handoff_import_from_verified_path", "process_spawn"),
    }
}

# Closed reviewed fingerprints for the Linux anonymous staging implementation.
# A new raw FD/socket/filesystem primitive in this security-sensitive module is
# unclassified until this exact list is consciously reviewed and updated.
STAGING_SAFETY_SITES = {
    "source:src/protocol/axis_link_v1/staging.rs:link_anonymous_payload:filesystem_linkat:bd256f29cd72:1": "filesystem_linkat",
    "source:src/protocol/axis_link_v1/staging.rs:open_anonymous_payload:filesystem_openat:4107bcf9e98c:1": "filesystem_openat",
    "source:src/protocol/axis_link_v1/staging.rs:open_anonymous_payload:inherited_fd:13dd9b917e21:1": "inherited_fd",
    "source:src/protocol/axis_link_v1/staging.rs:open_root:filesystem_mkdirat:93925077fdba:1": "filesystem_mkdirat",
    "source:src/protocol/axis_link_v1/staging.rs:open_root:filesystem_openat:0cc607758353:1": "filesystem_openat",
    "source:src/protocol/axis_link_v1/staging.rs:open_root:inherited_fd:13dd9b917e21:1": "inherited_fd",
    "source:src/protocol/axis_link_v1/staging.rs:openat_directory:filesystem_openat:41b3528a17ae:1": "filesystem_openat",
    "source:src/protocol/axis_link_v1/staging.rs:openat_directory:inherited_fd:13dd9b917e21:1": "inherited_fd",
    "source:src/protocol/axis_link_v1/staging.rs:openat_file:filesystem_openat:65f883efedf3:1": "filesystem_openat",
    "source:src/protocol/axis_link_v1/staging.rs:openat_file:inherited_fd:13dd9b917e21:1": "inherited_fd",
    "source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_dirfd:388be43bbc9d:1": "filesystem_dirfd",
    "source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_dirfd:7a26aa7c0d36:1": "filesystem_dirfd",
    "source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_dirfd:c4778682cfd7:1": "filesystem_dirfd",
    "source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_openat:51761cb77ad1:1": "filesystem_openat",
    "source:src/protocol/axis_link_v1/staging.rs:delete_finalized:filesystem_unlinkat:878f27027742:1": "filesystem_unlinkat",
    "source:src/protocol/axis_link_v1/staging.rs:mac_create_file:filesystem_openat:6a11196b1436:1": "filesystem_openat",
    "source:src/protocol/axis_link_v1/staging.rs:mac_create_file:inherited_fd:13dd9b917e21:1": "inherited_fd",
    "source:src/protocol/axis_link_v1/staging.rs:mac_link:filesystem_linkat:8a6947c2cf50:1": "filesystem_linkat",
    "source:src/protocol/axis_link_v1/staging.rs:mac_open_directory:filesystem_openat:41b3528a17ae:1": "filesystem_openat",
    "source:src/protocol/axis_link_v1/staging.rs:mac_open_directory:inherited_fd:13dd9b917e21:1": "inherited_fd",
    "source:src/protocol/axis_link_v1/staging.rs:mac_open_file:filesystem_openat:7b9d4dbf668a:1": "filesystem_openat",
    "source:src/protocol/axis_link_v1/staging.rs:mac_open_file:inherited_fd:13dd9b917e21:1": "inherited_fd",
    "source:src/protocol/axis_link_v1/staging.rs:mac_open_root:filesystem_mkdirat:8008e122d5de:1": "filesystem_mkdirat",
    "source:src/protocol/axis_link_v1/staging.rs:mac_open_root:inherited_fd:13dd9b917e21:1": "inherited_fd",
    "source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_dirfd:388be43bbc9d:1": "filesystem_dirfd",
    "source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_dirfd:7a26aa7c0d36:1": "filesystem_dirfd",
    "source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_dirfd:c4778682cfd7:1": "filesystem_dirfd",
    "source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_openat:65223e581624:1": "filesystem_openat",
    "source:src/protocol/axis_link_v1/staging.rs:mac_unlink_exact:filesystem_unlinkat:2ae797097bea:1": "filesystem_unlinkat",
    "source:src/protocol/axis_link_v1/staging.rs:write:framing_write:de87b7a25d56:1": "framing_write",
}

# Patterns run over comment/string-masked Rust and across bounded statements, so formatting cannot hide a site.
PATH = r"\s*(?::\s*:|\.\s*)\s*"
PRIMITIVES = {
    "unix_socket": re.compile(rf"\b(?:UnixListener|UnixStream){PATH}(?:bind|connect|from_std|from_raw_fd)\b"),
    "tcp_socket": re.compile(rf"\b(?:TcpListener|TcpStream){PATH}(?:bind|connect|from_std)\b"),
    "udp_socket": re.compile(rf"\bUdpSocket{PATH}(?:bind|connect|from_std)\b"),
    "socketpair": re.compile(rf"\b(?:UnixStream{PATH}pair|socketpair\s*\(|libc{PATH}socketpair\s*\()"),
    "raw_socket": re.compile(rf"\b(?:libc{PATH}(?:socket|bind|connect|listen|accept|accept4)|socket2{PATH}Socket{PATH}new)\s*(?:::\s*<[^;{{}}]*>)?\s*\("),
    "named_pipe": re.compile(rf"\b(?:NamedPipeServer|NamedPipeClient|ServerOptions|ClientOptions){PATH}(?:new|create|open)\b"),
    "interprocess_socket": re.compile(rf"\b(?:ConnectOptions|ListenerOptions){PATH}new\s*(?:::\s*<[^;{{}}]*>)?\s*\(|\.\s*(?:connect_sync|create_sync)\s*\("),
    "listener_accept": re.compile(r"\b(?:listener|server|pipe|incoming|acceptor)[A-Za-z0-9_]*\s*\.\s*accept\s*\("),
    "framing_read": re.compile(r"\b(?:read_message|read_json_line|read_line_limited|read_exact|read_until)\s*(?:::\s*<[^;{}]*>)?\s*\("),
    "framing_write": re.compile(r"\b(?:write_message|write_json_line|write_all|write_frame)\s*(?:::\s*<[^;{}]*>)?\s*\("),
    "child_stdio": re.compile(rf"\b(?:Stdio{PATH}piped|stdin\s*\(\s*Stdio{PATH}piped|stdout\s*\(\s*Stdio{PATH}piped|stdin\s*\.\s*take\s*\(|stdout\s*\.\s*take\s*\(|serve_stdio\s*\()"),
    "process_spawn": re.compile(rf"\b(?:std|tokio){PATH}process{PATH}Command{PATH}new\s*(?:::\s*<[^;{{}}]*>)?\s*\("),
    "inherited_fd": re.compile(r"\b(?:from_raw_fd|into_raw_fd|LISTEN_FDS|AXIS_HANDOFF_FD)\b"),
    "filesystem_openat": re.compile(rf"\blibc{PATH}openat\s*\("),
    "filesystem_mkdirat": re.compile(rf"\blibc{PATH}mkdirat\s*\("),
    "filesystem_fstatat": re.compile(rf"\blibc{PATH}fstatat\s*\("),
    "filesystem_renameat": re.compile(rf"\blibc{PATH}(?:renameat|renameatx_np)\s*\(|\blibc{PATH}syscall\s*\(\s*libc{PATH}SYS_renameat2\b"),
    "filesystem_linkat": re.compile(rf"\blibc{PATH}linkat\s*\("),
    "filesystem_unlinkat": re.compile(rf"\blibc{PATH}unlinkat\s*\("),
    "filesystem_dirfd": re.compile(rf"\blibc{PATH}(?:fdopendir|readdir|closedir)\s*\("),
    "endpoint_env": re.compile(r"\b(?:AXIS_SOCKET_PATH|AXIS_CLIENT_SOCKET_PATH|SOCKET_PATH_ENV_VAR|CLIENT_SOCKET_PATH_ENV_VAR)\b"),
    "helper_template": re.compile(r"\b(?:ssh|netbird|powershell|osascript|open|xdg-open)\b[^{;}]*?(?:-L|Command\s*::\s*new|arg\s*\()"),
    "shared_memory": re.compile(r"\b(?:mmap|shm_open|CreateFileMapping|MapViewOfFile)\b"),
    "file_polling": re.compile(r"\b(?:RecommendedWatcher|notify\s*::|poll_interval|read_to_string)\b[^{;}]*?\b(?:socket|pid|ready|handoff|lock)\b"),
}

# Logical surfaces are explicit and separate from physical source sites.
SURFACES = {
    "full_tui": ("src/client/mod.rs", "LINK_PRESENTATION", "runtime", "full TUI attachment and presentation"),
    "terminal_attach": ("src/server/terminal_attach.rs", "LINK_CONTROL", "runtime", "attach/observe/control/takeover lifecycle"),
    "terminal_input_scroll_resize": ("src/server/terminal_attach.rs", "LINK_STREAM", "runtime", "input, scroll, and resize streams"),
    "semantic_ansi_kitty": ("src/server/render_stream.rs", "LINK_PRESENTATION", "runtime", "semantic, ANSI, and Kitty presentation"),
    "effects": ("src/protocol/axis_link_v1/client_runtime.rs", "LINK_STATE", "runtime", "mouse, input source, config, sound, title, notification, clipboard, browser effects"),
    "reconnect": ("src/connection.rs", "LINK_CONTROL", "runtime", "attachment reconnect lifecycle"),
    "control_plane": ("src/app/control_plane.rs", "LINK_REQUEST", "runtime", "client-owned Sessions operations"),
    "pane_listener_projection": ("src/client/port_loopback.rs", "LINK_STREAM", "runtime", "Axis Link Port relay stream"),
    "runtime_api_client": ("src/connection.rs", "LINK_REQUEST", "api", "in-process facade to typed operations"),
    "plugin_integration": ("src/app/api/plugins/env.rs", "LINK_REQUEST", "extension", "plugin/integration endpoint and capability injection"),
    "remote_carriers": ("src/remote/transport.rs", "TRANSPORT_ONLY", "remote", "OpenSSH, NetBird, bridge, and remote shell/stdin carry transparent Link bytes"),
    "bootstrap_installer": ("src/bootstrap.rs", "BOOTSTRAP_EXCEPTION", "bootstrap", "finite signed AXIS_BOOTSTRAP/1 incompatible-host installer"),
    "platform_effect_helpers": ("src/platform/mod.rs", "IN_PROCESS_NO_BOUNDARY", "platform", "local clipboard/browser/notification helpers"),
}


RAW_STRING = re.compile(r'(?:b|c)?r(#+)?"')
MAX_SITE_BYTES = 16 * 1024
MAX_SITE_DEPTH = 64


def masked_rust(text: str, keep_literals: bool = False) -> str:
    """Mask comments and literals without changing offsets or line numbers."""
    out=list(text); i=0; n=len(text)
    while i<n:
        if text.startswith("//",i):
            j=text.find("\n",i); j=n if j<0 else j
        elif text.startswith("/*",i):
            depth=1; j=i+2
            while j<n and depth:
                if text.startswith("/*",j): depth+=1; j+=2
                elif text.startswith("*/",j): depth-=1; j+=2
                else: j+=1
        else:
            raw=RAW_STRING.match(text,i)
            if raw:
                hashes=raw.group(1) or ""; j=text.find('"'+hashes,raw.end())
                j=n if j<0 else j+1+len(hashes)
            elif text[i]=='"' or (text[i] in "bc" and i+1<n and text[i+1]=='"'):
                j=i+2 if text[i] in "bc" else i+1
                while j<n:
                    if text[j]=="\\": j+=2; continue
                    if text[j]=='"': j+=1; break
                    j+=1
            elif (text[i]=="'" or (text[i]=="b" and i+1<n and text[i+1]=="'")) and (char:=re.match(r"(?:b)?'(?:\\.|[^\\'\n])'",text[i:])):
                j=i+char.end()
            else: i+=1; continue
        if not keep_literals or text.startswith(("//","/*"),i):
            for k in range(i,j):
                if out[k]!="\n": out[k]=" "
        i=j
    return "".join(out)


def _balanced(text: str, start: int, opening: str, closing: str) -> int:
    depth=0
    for i in range(start,len(text)):
        if text[i]==opening: depth+=1
        elif text[i]==closing:
            depth-=1
            if depth==0: return i+1
    return len(text)


def _cfg_tokens(expr: str) -> list[str]:
    return re.findall(r"[A-Za-z_][A-Za-z0-9_]*|[(),]",expr)


def _cfg_ast(expr: str):
    tokens=_cfg_tokens(expr); pos=0
    def parse():
        nonlocal pos
        name=tokens[pos]; pos+=1
        if pos<len(tokens) and tokens[pos]=="(":
            pos+=1; args=[]
            while pos<len(tokens) and tokens[pos]!=")":
                args.append(parse())
                if pos<len(tokens) and tokens[pos]==",": pos+=1
            pos+=pos<len(tokens)
            return (name,args)
        return ("atom",name)
    return parse() if tokens else ("atom","true")


def _cfg_requires_test(expr: str) -> bool:
    ast=_cfg_ast(expr); atoms=set()
    def collect(node):
        if node[0]=="atom" and node[1] not in {"test","true","false"}: atoms.add(node[1])
        for child in node[1] if node[0]!="atom" else (): collect(child)
    def evaluate(node, values):
        op,args=node
        if op=="atom": return {"test":False,"true":True,"false":False}[args] if args in {"test","true","false"} else values[args]
        vals=[evaluate(x,values) for x in args]
        return all(vals) if op=="all" else any(vals) if op=="any" else not vals[0] if op=="not" else True
    collect(ast); names=sorted(atoms)
    # Large platform predicates cannot safely be proven test-only by this bounded checker.
    if len(names)>12: return False
    return not any(evaluate(ast,{name: bool(mask & (1<<i)) for i,name in enumerate(names)}) for mask in range(1<<len(names)))


def _test_required_attributes(attrs: list[str]) -> bool:
    requirements=[]
    for attr in attrs:
        inner=attr[attr.find("[")+1:attr.rfind("]")].strip()
        if inner.startswith("cfg("):
            requirements.append(inner[4:-1])
        elif inner.startswith("cfg_attr("):
            body=inner[9:-1]; depth=0; split=None
            for i,ch in enumerate(body):
                depth += (ch=="(")-(ch==")")
                if ch=="," and depth==0: split=i; break
            if split is not None:
                condition, applied=body[:split],body[split+1:].strip()
                if applied.startswith("cfg("):
                    requirements.append(f"any(not({condition}),{applied[4:-1]})")
    return bool(requirements) and _cfg_requires_test("all("+",".join(requirements)+")")


def rust_without_tests(text: str) -> str:
    """Remove items unavailable from every non-test build, preserving exact offsets."""
    code=masked_rust(text); out=list(text); i=0
    while i<len(code):
        m=re.search(r"#\s*\[",code[i:])
        if not m: break
        start=i+m.start(); attrs=[]; j=start
        while True:
            attr_start=re.match(r"#\s*\[",code[j:])
            if not attr_start: break
            end=_balanced(code,j+attr_start.end()-1,"[","]")
            attrs.append(code[j:end]); j=end
            ws=re.match(r"\s*",code[j:]); j+=ws.end()
        if _test_required_attributes(attrs):
            item=j; braces=parens=brackets=0; end=len(code)
            for k in range(item,len(code)):
                ch=code[k]
                if ch=="{" and parens==brackets==0:
                    end=_balanced(code,k,"{","}"); break
                if ch in ";," and braces==parens==brackets==0:
                    end=k+1; break
                parens+=(ch=="(")-(ch==")"); brackets+=(ch=="[")-(ch=="]")
            for k in range(start,end):
                if out[k]!="\n": out[k]=" "
            i=end
        else: i=max(j,start+1)
    return "".join(out)


def enclosing_symbols(text: str) -> list[str]:
    current = "module"; result = []
    for line in text.splitlines():
        m = re.search(r"\b(?:pub\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)|\bimpl(?:<[^>]+>)?\s+([A-Za-z_][A-Za-z0-9_:<>]*)", line)
        if m: current = m.group(1) or f"impl_{m.group(2)}"
        result.append(current)
    return result


def normalized_anchor(text: str) -> str:
    """Normalize layout/comments while retaining original literal contents."""
    text=masked_rust(text,keep_literals=True); out=[]; i=0
    while i<len(text):
        raw=RAW_STRING.match(text,i)
        if raw:
            hashes=raw.group(1) or ""; end=text.find('"'+hashes,raw.end())
            end=len(text) if end<0 else end+1+len(hashes)
            out.append(text[i:end]); i=end; continue
        quote=i+1 if text[i:i+2] in {'b"','c"'} else i if text[i]=='"' else -1
        if quote>=0:
            end=quote+1
            while end<len(text):
                if text[end]=='\\': end+=2; continue
                if text[end]=='"': end+=1; break
                end+=1
            out.append(text[i:end]); i=end; continue
        char=re.match(r"(?:b)?'(?:\\.|[^\\'\n])'",text[i:])
        if char:
            out.append(char.group()); i+=char.end(); continue
        if not text[i].isspace(): out.append(text[i])
        i+=1
    return "".join(out)


def site_anchor(text: str, code: str, start: int, match_end: int, path: str, line: int) -> str:
    """Return one bounded balanced call, or the containing statement for token sites."""
    limit=min(len(code),start+MAX_SITE_BYTES)
    opening=code.find("(",start,min(limit,match_end+512))
    boundary=min((i for i in (code.find(";",start,limit),code.find("{",start,limit),code.find("}",start,limit)) if i >= 0),default=limit)
    if opening >= 0 and opening < boundary:
        stack=[]; pairs={"(":")","[":"]","{":"}"}
        for i in range(opening,limit):
            ch=code[i]
            if ch in pairs:
                stack.append(ch)
                if len(stack)>MAX_SITE_DEPTH:
                    raise ValueError(f"{path}:{line}: communication site exceeds delimiter depth {MAX_SITE_DEPTH}")
            elif ch in ")]}":
                if not stack or pairs[stack.pop()] != ch:
                    raise ValueError(f"{path}:{line}: malformed communication site delimiters")
                if not stack:
                    return normalized_anchor(text[start:i+1])
        raise ValueError(f"{path}:{line}: unterminated or oversized communication call")
    end=code.find(";",start,limit)
    if end >= 0:
        return normalized_anchor(text[start:end+1])
    end=code.find("\n",start,limit)
    if end < 0:
        if limit < len(code):
            raise ValueError(f"{path}:{line}: oversized communication statement")
        end=limit
    return normalized_anchor(text[start:end])


def source_sites(root: Path = ROOT) -> dict[str, dict]:
    found: dict[str, dict] = {}
    for path in sorted((root / "src").rglob("*.rs")):
        rel = path.relative_to(root).as_posix()
        if rel in EXCLUDED_SOURCE_FILES: continue
        raw = path.read_text(errors="ignore"); text = rust_without_tests(raw); code=masked_rust(text); literals=masked_rust(text,keep_literals=True); symbols = enclosing_symbols(code)
        process_command = bool(re.search(r"use\s+(?:std|tokio)\s*::\s*process(?:\s*::\s*\{[^}]*\bCommand\b|\s*::\s*Command)", code))
        patterns = dict(PRIMITIVES)
        if process_command:
            patterns["process_spawn"] = re.compile(rf"\b(?:(?:std|tokio){PATH}process{PATH}Command|Command|TokioCommand){PATH}new\s*(?:::\s*<[^;{{}}]*>)?\s*\(")
        occurrences: Counter[tuple[str,str,str]] = Counter()
        for primitive,pattern in patterns.items():
            scan=code
            # These two contracts intentionally include exact endpoint/pipe literals.
            if primitive in {"endpoint_env","named_pipe"}:
                scan=literals
                if primitive=="named_pipe": pattern=re.compile(pattern.pattern+r"|\\\\\.\\pipe\\")
            for match in pattern.finditer(scan):
                lineno=text.count("\n",0,match.start())+1
                anchor=site_anchor(text,code,match.start(),match.end(),rel,lineno)
                symbol = symbols[min(lineno - 1,len(symbols)-1)]
                fingerprint = hashlib.sha1(anchor.encode()).hexdigest()[:12]
                occurrence_key = (symbol, primitive, fingerprint)
                occurrences[occurrence_key] += 1
                site_id = f"source:{rel}:{symbol}:{primitive}:{fingerprint}:{occurrences[occurrence_key]}"
                found[site_id] = {"kind":"source_site", "path":rel, "symbol":symbol, "line":lineno, "anchor":anchor, "primitive":primitive}
    return found


def enum_body(path: Path, name: str) -> str:
    text = path.read_text(); m = re.search(rf"\b(?:pub\s+)?enum\s+{re.escape(name)}\s*\{{", text)
    if not m: raise ValueError(f"missing enum {name} in {path}")
    start=m.end(); depth=1; i=start
    while depth and i < len(text): depth += (text[i]=="{")-(text[i]=="}"); i += 1
    return text[start:i-1]


def enum_variants(path: str, name: str, root: Path = ROOT) -> list[str]:
    body=enum_body(root/path, name); variants=[]; depth=0
    for line in body.splitlines():
        if depth == 0 and (m:=re.match(r"\s*([A-Z][A-Za-z0-9_]*)\s*(?:\{|\(|,|=)", line)): variants.append(m.group(1))
        depth += line.count("{")+line.count("(")-line.count("}")-line.count(")")
    return variants


def semantic_types(root: Path = ROOT) -> dict[str, dict]:
    """Capture current public wire/API declarations and payload text; this is schema input, not schema design."""
    result={}
    schema_files = list(SCHEMA_ROOT_FILES) + [p.relative_to(root).as_posix() for p in sorted((root/"src/api/schema").glob("*.rs")) if p.name != "tests.rs"]
    for rel in schema_files:
        path=root/rel
        text=rust_without_tests(path.read_text()); decl=re.compile(r"(?m)^\s*pub\s+(?:struct|enum|type)\s+([A-Za-z_][A-Za-z0-9_]*)")
        matches=list(decl.finditer(text))
        for n,m in enumerate(matches):
            end=matches[n+1].start() if n+1<len(matches) else len(text)
            block=text[m.start():end].strip()
            # Keep exact declaration payload/default/serde/limit clues, excluding function implementations.
            fn= re.search(r"(?m)^\s*(?:pub\s+)?(?:async\s+)?fn\s+", block)
            if fn: block=block[:fn.start()].rstrip()
            key=f"semantic:{rel}:{m.group(1)}"
            result[key]={"kind":"semantic_type", "path":rel, "item":m.group(1), "declaration":block}
    return result


def classify_message(kind: str, item: str) -> tuple[str,str]:
    if kind in {"api_event","api_subscription","subscription_event_kind"}: return "LINK_STREAM","typed subscription event/data"
    if kind=="api_method" and item=="ServerLiveHandoff": return "LINK_CONTROL","Link request that triggers handoff; carrier exception is separate"
    if kind=="api_method": return ("LINK_STREAM" if item in {"EventsSubscribe","EventsWait","PaneWaitForOutput"} else "LINK_REQUEST", "typed operation")
    if kind=="api_result": return ("LINK_STREAM" if item in {"SubscriptionStarted","WaitMatched","OutputMatched"} else "LINK_REQUEST", "typed correlated result/status/error")
    if kind=="attachment_state": return "LINK_CONTROL","attachment lifecycle state"
    return "LINK_REQUEST","typed control-plane operation"


def validate_staging_safety_sites(discovered: dict[str, dict]) -> None:
    actual={key:site["primitive"] for key,site in discovered.items() if site["path"] == "src/protocol/axis_link_v1/staging.rs"}
    missing=set(actual)-set(STAGING_SAFETY_SITES); stale=set(STAGING_SAFETY_SITES)-set(actual)
    mismatched={key for key in set(actual)&set(STAGING_SAFETY_SITES) if actual[key] != STAGING_SAFETY_SITES[key]}
    if missing or stale or mismatched:
        details=[]
        if missing: details.append("unclassified staging safety sites:\n  "+"\n  ".join(sorted(missing)))
        if stale: details.append("stale staging safety sites:\n  "+"\n  ".join(sorted(stale)))
        if mismatched: details.append("mismatched staging safety categories:\n  "+"\n  ".join(sorted(mismatched)))
        raise ValueError("\n".join(details))


def initial_source_classification(site_id: str, site: dict) -> tuple[str,str,str]:
    """Used only by --write after review; committed records are authoritative during checks."""
    p=site["path"]
    if (p,site["symbol"],site["primitive"]) == ("src/server/client_transport.rs","fill","framing_read"):
        return "IN_PROCESS_NO_BOUNDARY","local_process","OS entropy read for typed reconnect nonce; not client-server IPC"
    if p == "src/protocol/axis_link_v1/staging.rs":
        if STAGING_SAFETY_SITES.get(site_id) != site["primitive"]:
            raise ValueError(f"unclassified staging safety site: {site_id}")
        return "IN_PROCESS_NO_BOUNDARY","platform_filesystem_safety","private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC"
    if p in TEST_ONLY_FILES: return "IN_PROCESS_NO_BOUNDARY","test_only","explicit test-only helper allowlist"
    if p in PTY_INTERNAL_FILES: return "IN_PROCESS_NO_BOUNDARY","pty_internal","explicit PTY-internal allowlist"
    key=(p,site["symbol"],site["primitive"])
    if key in BOOTSTRAP_SITES: return "BOOTSTRAP_EXCEPTION","bootstrap","finite reviewed bootstrap operation"
    if key in HANDOFF_SITES: return "SERVER_HANDOFF_EXCEPTION","server_handoff","finite reviewed live-server handoff operation"
    raise ValueError(f"unreviewed communication site cannot be auto-classified by --write: {site_id}")


def build_from_reviewed(actual: dict, root: Path = ROOT) -> dict:
    entries={}
    for name,(path,classification,surface,reason) in SURFACES.items():
        entries[f"surface:{name}"]={"kind":"logical_surface","path":path,"item":name,"primitive":"logical","classification":classification,"surface":surface,"owner":"runtime","reason":reason,"disposition":reason}
    for kind,(path,name,direction) in ENUMS.items():
        for item in enum_variants(path,name,root):
            classification,reason=classify_message(kind,item); key=f"message:{kind}:{item}"
            entries[key]={"kind":kind,"path":path,"item":item,"primitive":"typed_message","direction":direction,"classification":classification,"surface":"api" if kind.startswith("api_") or kind.startswith("subscription_") else "runtime","owner":"server" if direction=="server_to_client" else "client","reason":reason,"disposition":reason}
    entries.update(semantic_types(root))
    discovered=source_sites(root); validate_staging_safety_sites(discovered)
    reviewed={k:v for k,v in actual.get("entries",{}).items() if v.get("kind")=="source_site"}
    missing=set(discovered)-set(reviewed); stale=set(reviewed)-set(discovered)
    if missing or stale:
        details=[]
        if missing: details.append("unclassified production sites:\n  "+"\n  ".join(sorted(missing)))
        if stale: details.append("stale reviewed sites:\n  "+"\n  ".join(sorted(stale)))
        raise ValueError("\n".join(details))
    for key,site in discovered.items():
        record=reviewed[key]
        for field in ("classification","surface","owner","reason","disposition","category"):
            if field not in record: raise ValueError(f"{key}: missing reviewed {field}")
        if record["classification"] not in CLASSES: raise ValueError(f"{key}: invalid classification")
        entries[key]={**site, **{field:record[field] for field in ("classification","surface","owner","reason","disposition","category")}}
    return {"version":2,"classification_enum":sorted(CLASSES),"exception_grammar":actual.get("exception_grammar",{}),"entries":dict(sorted(entries.items()))}


def seed(root: Path = ROOT) -> dict:
    """Refresh an already reviewed manifest; never infer trust from a directory."""
    if not MANIFEST.exists():
        raise ValueError("--write requires a reviewed communication inventory")
    return build_from_reviewed(json.loads(MANIFEST.read_text()), root)


def validate(data: dict, root: Path = ROOT) -> dict:
    for legacy in LEGACY_FILES:
        if (root/legacy).exists(): raise ValueError(f"legacy communication file remains: {legacy}")
    cargo_toml = (root / "Cargo.toml").read_text(errors="ignore")
    cargo_lock = (root / "Cargo.lock").read_text(errors="ignore")
    if re.search(r"(?m)^\s*bincode\s*=", cargo_toml) or 'name = "bincode"' in cargo_lock:
        raise ValueError("legacy bincode dependency remains")
    path_alias=re.compile(r'#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]')
    root_resolved = root.resolve()
    for path in (root/"src").rglob("*.rs"):
        for alias in path_alias.findall(path.read_text(errors="ignore")):
            candidate = (path.parent / alias).resolve()
            try:
                relative = candidate.relative_to(root_resolved).as_posix()
            except ValueError:
                continue
            if relative in LEGACY_FILES:
                raise ValueError(f"legacy #[path] alias remains: {path.relative_to(root)} -> {alias}")
    expected=build_from_reviewed(data,root)
    if data != expected: raise ValueError("communication inventory is stale; review source/schema drift and run --write only after classification")
    entries=data["entries"]
    if any(e.get("classification") not in CLASSES for e in entries.values() if e["kind"] not in {"semantic_type"}): raise ValueError("unclassified entry")
    source=[(k,e) for k,e in entries.items() if e["kind"]=="source_site"]
    if len({k for k,_ in source}) != len(source): raise ValueError("duplicate source ownership")
    grammar=data.get("exception_grammar",{})
    for category in ("bootstrap","server_handoff","pty_internal","test_only"):
        if category not in grammar or not isinstance(grammar[category].get("site_ids"),list): raise ValueError(f"missing finite {category} allowlist")
    allowed=set(k for g in grammar.values() for k in g.get("site_ids",[]))
    actual_exceptions={k for k,e in source if e["classification"] in {"BOOTSTRAP_EXCEPTION","SERVER_HANDOFF_EXCEPTION"} or e["category"] in {"pty_internal","test_only"}}
    if allowed != actual_exceptions: raise ValueError(f"finite exception allowlist mismatch: missing={sorted(actual_exceptions-allowed)}, stale={sorted(allowed-actual_exceptions)}")
    for category, classification, reviewed in (("bootstrap","BOOTSTRAP_EXCEPTION",BOOTSTRAP_SITES),("server_handoff","SERVER_HANDOFF_EXCEPTION",HANDOFF_SITES)):
        actual_ids={k for k,e in source if e["classification"]==classification}
        grammar_ids=set(grammar[category]["site_ids"])
        if grammar_ids != actual_ids: raise ValueError(f"exact {category} grammar sites mismatch: missing={sorted(actual_ids-grammar_ids)}, stale={sorted(grammar_ids-actual_ids)}")
        actual={(e["path"],e["symbol"],e["primitive"]) for _,e in source if e["classification"]==classification}
        if actual != reviewed: raise ValueError(f"exact {classification.lower()} set mismatch: missing={sorted(reviewed-actual)}, stale={sorted(actual-reviewed)}")
    if grammar["bootstrap"].get("operations") != ["probe","install"] or grammar["bootstrap"].get("messages") != ["AXIS_BOOTSTRAP/1","STATE","READY","ERROR","signed_manifest","artifact"]:
        raise ValueError("signed bootstrap exception grammar mismatch")
    return expected


def render_doc(data: dict) -> str:
    entries=data["entries"]; source=[(k,e) for k,e in entries.items() if e["kind"]=="source_site"]
    typed=[(k,e) for k,e in entries.items() if e["kind"] not in {"source_site","semantic_type"}]
    semantic=[(k,e) for k,e in entries.items() if e["kind"]=="semantic_type"]
    lines=["# Current communication inventory","","This reviewed inventory enforces the Axis Link-only runtime architecture and its finite bootstrap/handoff exceptions.","","The JSON manifest is authoritative. Every physical site has a stable path + enclosing-symbol + primitive + line-anchor fingerprint ID and exactly one reviewed category/classification/disposition. Logical application surfaces are separate records, so a Unix carrier cannot conflict with its request or presentation payload.","","## Logical messages, methods, and surfaces","","| Stable ID | Site/item | Classification | Final disposition |","|---|---|---|---|"]
    for key,e in typed: lines.append(f"| `{key}` | `{e['path']}::{e['item']}` | `{e['classification']}` | {e['disposition']} |")
    lines += ["","## Reviewed physical sites","","| Stable ID | Line | Primitive | Category | Classification | Final disposition |","|---|---:|---|---|---|---|"]
    for key,e in source: lines.append(f"| `{key}` | {e['line']} | `{e['primitive']}` | `{e['category']}` | `{e['classification']}` | {e['disposition']} |")
    lines += ["","## Semantic schema input","",f"**{len(semantic)} public declarations** are captured verbatim in the machine manifest, including payload fields/types, serde defaults/renames, status/error/correlation envelopes, subscription event kind/data, attachment state, and presentation/input supporting declarations.","","## Closed exception grammar",""]
    for name,g in data["exception_grammar"].items(): lines += [f"### `{name}`",f"Sites: {', '.join(f'`{x}`' for x in g.get('site_ids',[])) or 'none'}.",f"Operations: {', '.join(f'`{x}`' for x in g.get('operations',[])) or 'none'}.",f"Messages/files: {', '.join(f'`{x}`' for x in g.get('messages',g.get('files',[]))) or 'none'}.",""]
    counts=Counter(e.get("classification","SCHEMA_INPUT") for e in entries.values())
    primitives=Counter(e["primitive"] for _,e in source)
    lines += ["## Coverage", "", f"Total records: **{len(entries)}**; physical sites: **{len(source)}**; logical/typed records: **{len(typed)}**; semantic declarations: **{len(semantic)}**.","", "Classifications: "+", ".join(f"`{k}`={v}" for k,v in sorted(counts.items()))+".","", "Physical primitives: "+", ".join(f"`{k}`={v}" for k,v in sorted(primitives.items()))+".","", "The guard rejects new, removed, moved, or edited production sites; arbitrary `.accept()` and clap `Command` are not communication primitives. Test-only and PTY-internal boundaries are finite exact-path/site allowlists.",""]
    return "\n".join(lines)


def check(root: Path = ROOT) -> None:
    data=json.loads(MANIFEST.read_text()); validate(data,root)
    if DOC.read_text()!=render_doc(data): raise ValueError("human inventory is stale")
    source=sum(e["kind"]=="source_site" for e in data["entries"].values())
    print(f"communication inventory ok: {len(data['entries'])} records, {source} exact source sites, zero unclassified")


def main() -> None:
    p=argparse.ArgumentParser(); p.add_argument("--write",action="store_true"); p.add_argument("--check",action="store_true"); a=p.parse_args()
    if a.write:
        data=seed(); MANIFEST.write_text(json.dumps(data,indent=2)+"\n"); DOC.write_text(render_doc(data)); print(f"wrote {len(data['entries'])} reviewed records")
    if a.check or not a.write: check()

if __name__=="__main__": main()
