# Axis Link Task 9: Host Effects and Clipboard Cutover

Task 9 moves ordinary client-local effects onto canonical Axis Link requests, responses, and streams. No generic local-command effect exists.

## Authority matrix

| Operation/effect | Capability | Initiator | Executing attachment |
| --- | --- | --- | --- |
| Clipboard read/content text | `CLIPBOARD_READ_TEXT` | FullApp | Exact foreground owning FullApp |
| Clipboard read/content media | `CLIPBOARD_READ_MEDIA` | FullApp | Exact foreground owning FullApp |
| Clipboard write text | `CLIPBOARD_WRITE_TEXT` | FullApp | Exact foreground owning FullApp |
| Clipboard write media | `CLIPBOARD_WRITE_MEDIA` | FullApp | Exact foreground owning FullApp |
| Browser open | `BROWSER_OPEN` | FullApp or Automation | Exact foreground owning FullApp |
| Window title, mouse, input source, sound | `RUNTIME_MUTATE` | Server-owned state/effect | Exact foreground owning FullApp |
| Notification | `RUNTIME_MUTATE` | Server-owned effect | Exact foreground owning FullApp |
| File object receive | `ARTIFACT_RECEIVE` | Server stream | Exact FullApp stream receiver |

Automation may initiate `BrowserOpen`, but never claims FullApp ownership and is not granted clipboard or `PORT_MAP_LOOPBACK` capabilities.

Every effect freezes the verified initiating principal, target attachment, workspace, pane, ownership generation, capability, request ID, and deadline. The owner is revalidated before accepting the exact result. Enqueueing a non-replaceable client effect is its cancellation commit fence. Replaceable state coalesces; ordered effects retain request/response ordering.

## Data boundaries

- Clipboard text is inline UTF-8 and limited to 4,096 bytes.
- Referenced text is accepted only when its object ID, declared length, and SHA-256 match the current bounded text.
- Clipboard media uses `CLIPBOARD_BLOB`, opaque receiver-generated 64-hex object IDs, allowed image MIME values, declared length, SHA-256, and image signatures.
- `FILE_OBJECT` is bounded to 256 MiB aggregate and 256 retained/pending objects. It becomes visible only through `take_file_object()`; no path, paste, write, execution, or terminal side effect is automatic.
- Clipboard caches are bounded to 32 MiB and 256 retained/pending objects.
- Sender-controlled IDs, MIME values, extensions, text, URLs, and paths never become shell, command, filesystem, terminal, or Kitty authority.

Linux stages media through retained anonymous descriptors and no-replace finalization. macOS uses private `0700` directories, create-new `0600` files, retained descriptor/inode checks, and fixed AppleScript with the generated path passed as an argument. Windows implements bounded `CF_UNICODETEXT` reads/writes but does not advertise clipboard-media capability. Other fallback targets omit unsupported clipboard and browser capabilities.

## Removed reachable paths

- JSON API listener, HostControl, newline dispatch, and derived API sockets.
- One-off `ClientClipboardImage` server event and clipboard-image module.
- Pending browser-open registry, fabricated request IDs/principals/context, and latest-client routing.
- Browser callback execution, the public callback-port request field (wire tag 1 is reserved), and the reachable `--callback-port` CLI option.
- Downstream `xdg-open` compatibility fallback when Link is unavailable.
- Direct server-host URL opening and modal clipboard reads for client input; these now produce exact-owner Link effects.
- Task 8 TCP gateway, gateway framing/leases, SSH/NetBird `-L`, and private pane listener projection remain absent.

Task 11-only compatibility transports remain isolated and have no production caller.

## Verification evidence

- Live acceptance: `.tui-live-checkpoint/task9-live-clipboard-effects.log`
  - two PASS runs
  - SHA-256: `f02d1f81aa7aa01cbcb9b014659297008b6eaee9a793be515e78dc37203da3bf`
  - correlated text, verified `CLIPBOARD_BLOB`, opaque `0600` receiver path, exact owner, browser result correlation, and disconnect cleanup
- Full gate: `.tui-live-checkpoint/task9-just-check-final.log`
  - 3,441/3,441 Nextest tests, 116 maintenance tests, Clippy/format, Windows lint, four-target schema smoke, Bun 2/2, marketplace 12/12
  - Nextest ran with one test thread to stay within the host's bounded tmpfs; the `just check` recipe was unchanged.
  - SHA-256: `9c60590ce10bb12270207ecce4e7cb9a378c8f2b400c5704b4f287620cef4044`
- Communication inventory: 726 records, 263 exact source sites, zero unclassified.
- Generated artifacts: 13 files, byte-for-byte clean.

Final wire hashes:

- `proto/axis_link_v1.proto`: `8cd01a394cd96888b60e710272d49b63bed340c860f21c170ad04c30c86516a6`
- `proto/axis_link_v1_api.proto`: `d991e8e8b64f2ae169c7a70650e21f6e0066a4b250fd386e8ef60b60adea9f9c`
- descriptor: `763ed30d7bd707085363ab64b11e30e8a06c2f050a5f412ee3553e6df756d1a6`
- contract: `b4a1993027cfd51a165656fad848b22a856c25e0050932add0307e0379672706`
