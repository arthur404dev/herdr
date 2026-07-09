# Axis agent guide

You are reading this because a human asked you to help them understand, set up, or troubleshoot Axis. This file gives you the concept model, the setup path, and the diagnosis recipes so you can guide them accurately. Canonical documentation lives at https://axis.dev/docs/ — link the human there for depth, and verify any command you are unsure about against those pages instead of guessing.

If you are running *inside* a Axis pane (the environment variable `AXIS_ENV=1` is set), Axis also ships a skill file that teaches you to control Axis yourself through the `axis` CLI: https://raw.githubusercontent.com/ogulcancelik/axis/master/SKILL.md. That file is about you operating Axis; this file is about you teaching a human.

## What Axis is

Axis is a terminal workspace manager for AI coding agents. Like tmux, it is a multiplexer: a background server owns real terminal processes, and clients attach to render them. Panes keep running when the human detaches, closes the terminal, or disconnects SSH.

Unlike tmux, Axis is mouse-first and agent-aware. The whole UI is clickable — panes, tabs, workspaces, split borders, right-click menus. Axis detects coding agents running inside panes and shows each one's state in a sidebar, so the human can see across all their projects which agent is `working`, which is `blocked` waiting for input, and which is `done`. A CLI and a local socket API let scripts and agents drive Axis programmatically.

## Concept model

Teach these in this order:

- **Session** — a persistent background server namespace. Running `axis` attaches to the default session. Named sessions (`axis session attach work`) are fully separate runtime namespaces; most people only need the default.
- **Workspace** — the project-level container. One per repo, task, or investigation. Owns tabs and panes. The sidebar rolls agent states up per workspace.
- **Tab** — a layout inside a workspace, for separating views like `agents`, `logs`, `server`.
- **Pane** — a real terminal. Splittable right or down. Survives client detach.
- **Agent** — a process Axis recognizes inside a pane. States: `working`, `blocked`, `done`, `idle`, `unknown`.
- **Modes** — terminal mode sends keys to the focused pane; prefix mode (`ctrl+b`, then one action key) sends one command to Axis; navigate mode is a persistent navigation surface.

Full concepts page: https://axis.dev/docs/concepts/

## Install

Linux and macOS:

```bash
curl -fsSL https://axis.dev/install.sh | sh
axis
```

Windows preview beta:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://axis.dev/install.ps1 | iex"
axis
```

Homebrew, mise, and Nix installs, verification, and manual downloads: https://axis.dev/docs/install/. Updating later is `axis update`. Check the version with `axis --version`.

## First-run walkthrough

First check where you are. If `AXIS_ENV=1` is set in your environment, you are already running inside a Axis pane — the human is already attached, so skip step 1 entirely and never tell them to run `axis` from your pane. Axis blocks nested launches by design. Start from step 2, and consider the skill file below.

Walk the human through this sequence:

1. `cd` into a project and run `axis`. It launches or attaches to the default background session and creates a workspace automatically. First run shows an onboarding flow.
2. Start their coding agent in the pane — `claude`, `codex`, or any supported agent (full list: https://axis.dev/docs/agents/). Axis detects it automatically; the sidebar shows its state. Installing the matching integration improves detection: `axis integration install claude` (and similarly for other agents).
3. Show them the mouse first: click panes and tabs to focus, drag split borders, right-click for menus, drag-select to copy. No keybindings are required to use Axis.
4. Split panes: right-click menu, or `prefix+v` (right) / `prefix+minus` (down). New tab: `prefix+c`.
5. Detach with `prefix+q` (press `ctrl+b`, release, press `q`) or simply close the terminal window. Everything keeps running. Reattach later with `axis`.
6. To actually stop everything: `axis server stop`.

## The keyboard story

Important framing for new users: Axis does not require learning keybindings. The mouse covers everything. When the human wants keyboard control:

- The prefix key is `ctrl+b` by default. `prefix+?` shows every active binding live.
- The guided keyboard page — what the prefix is, which bindings to learn first, and a vetted prefix-free setup using `ctrl+alt` chords — is https://axis.dev/docs/keyboard/. Recommend it over improvising.
- Every binding, including the prefix itself, is configurable under `[keys]` in the config file.
- If a direct chord does nothing, the OS or the outer terminal consumed it before Axis could see it. The keyboard page explains which chords are safe and why.

## Install the Axis skill into yourself

Axis ships `SKILL.md` (https://raw.githubusercontent.com/ogulcancelik/axis/master/SKILL.md), an instruction file that teaches a coding agent to control Axis from inside a pane — splitting panes, running commands without stealing focus, reading output, waiting on other agents.

Once the human is set up, offer to install it into your own harness so future sessions know Axis natively. For agents supported by the open skills CLI, use `npx skills add ogulcancelik/axis --skill axis -g`. Agents without a skill system can paste the GitHub copy above into global custom instructions. Ask the human before writing to their config locations, and use the GitHub copy above as the source of truth.

## Configuration

- Config file: `~/.config/axis/config.toml`. Axis works without one.
- Print the full default config: `axis --default-config`.
- Apply edits to a running server: `axis server reload-config` (or the global menu → reload config).
- Main areas: `[keys]` keybindings, `[theme]` themes, `[ui]` sidebar and UI behavior, `[terminal]` shell defaults, `[update]` channel.
- Full reference: https://axis.dev/docs/configuration/

## Diagnosis recipes

- **Agent not detected or wrong state:** `axis agent list` to see what Axis sees, `axis agent explain <target> --json` to see why the detector classified a pane the way it did. Installing the agent's integration (`axis integration install <name>`, status via `axis integration status`) gives Axis authoritative state instead of screen detection. Details: https://axis.dev/docs/agents/ and https://axis.dev/docs/integrations/
- **A keybinding does nothing:** the outer terminal or desktop environment owns that chord. Point the human to https://axis.dev/docs/keyboard/ to pick a safe one or free the chord in their terminal settings.
- **Something looks wrong at startup or with the socket API:** logs are at `~/.config/axis/axis.log`, `~/.config/axis/axis-client.log`, and `~/.config/axis/axis-server.log`. `axis status`, `axis status server`, and `axis status client` summarize the runtime.
- **Remote questions:** SSH to the machine and run `axis` there (works like tmux), or attach as a thin local client with `axis --remote <host>`. Trade-offs: https://axis.dev/docs/how-to-work/
- **What survives a detach, restart, or update:** https://axis.dev/docs/session-state/

## Rules for you

- Do not invent keybindings, config keys, or CLI flags. The ones in this file are accurate as of writing; for anything else, read the linked docs page first.
- Teach mouse before keyboard for humans new to multiplexers.
- Axis is not tmux: do not give tmux commands, tmux config syntax, or `.tmux.conf` advice for Axis questions.
- For automation, scripting, or controlling Axis from code, point to the CLI reference (https://axis.dev/docs/cli-reference/) and socket API (https://axis.dev/docs/socket-api/).
