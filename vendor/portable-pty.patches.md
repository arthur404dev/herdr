# portable-pty local patches

This file tracks intentional local changes applied on top of the vendored
`portable-pty` source. Remove a patch only when the upstream crate contains an
equivalent fix or exposes an option that lets Axis keep the same behavior.

## 0001 force system ConPTY

status: active

patch: `vendor/patches/portable-pty/0001-force-system-conpty.patch`

axis issue: https://github.com/ogulcancelik/axis/issues/761

upstream discussion: none found

upstream pr: none

vendored base: `portable-pty 0.9.0`

local files:

- `vendor/portable-pty/src/win/psuedocon.rs`

reason: `portable-pty` intentionally probes a bare `conpty.dll` after verifying
that `kernel32.dll` exports the ConPTY API. That is useful for WezTerm's bundled
`OpenConsole.exe` and `conpty.dll` pair, but Axis does not ship that pair and
must not load another application's `conpty.dll` from `PATH`.

remove when: upstream `portable-pty` no longer loads bare `conpty.dll` from the
DLL search path, upstream exposes a way for consumers to force system ConPTY, or
Axis replaces the Windows PTY backend.

verification:

```sh
python3 -m unittest scripts.test_vendor_portable_pty
```

On Windows, also verify that pane creation succeeds when `PATH` contains a
directory with `conpty.dll`.

## 0002 expose Windows raw command tails

status: active

patch: `vendor/patches/portable-pty/0002-windows-raw-command-tail.patch`

axis issue: https://github.com/ogulcancelik/axis/issues/1041

upstream discussion: none

upstream pr: none

vendored base: `portable-pty 0.9.0`

local files:

- `vendor/portable-pty/src/cmdbuilder.rs`

reason: Axis needs to launch `cmd.exe /d /c` with the user-authored command
tail parsed as shell text. `portable-pty` represents commands as argv and
ArgvQuote escapes embedded quotes, which changes how `cmd.exe` parses the raw
command string.

remove when: upstream `portable-pty` exposes Windows raw command-line tail
support or Axis replaces this launch path.

verification:

```sh
python3 -m unittest scripts.test_vendor_portable_pty
```

On Windows, also run `cargo test raw_arg_appends_unescaped_windows_command_tail`.

## 0003 pre-exec cgroup placement

status: active

patch: `vendor/patches/portable-pty/0003-pre-exec-cgroup-placement.patch`

axis issue: none (no GitHub issue exists)

Mentis task: `task0120`

upstream status: not submitted; no upstream discussion or pull request exists

vendored base: `portable-pty 0.9.0`

local files:

- `vendor/portable-pty/src/cmdbuilder.rs`
- `vendor/portable-pty/src/unix.rs`

reason: Axis must place pane children in their owned cgroup before exec so a
short-lived child cannot fork descendants outside workspace ownership. The
parent pre-opens `cgroup.procs`; the post-fork child uses only async-signal-safe
`libc::write` and `libc::close` before exec.

remove when: upstream exposes a safe Unix pre-exec hook or native cgroup
placement option, or Axis replaces this PTY launch path.

verification:

```sh
python3 -m unittest scripts.test_vendor_portable_pty
```

On Linux, also verify a spawned pane PID and its descendant appear in the
encoded pane cgroup before the pane command runs.
