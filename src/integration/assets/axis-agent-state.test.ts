import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const assets = [
  "pi/axis-agent-state.ts",
  "omp/axis-agent-state.ts",
  "opencode/axis-agent-state.js",
  "kilo/axis-agent-state.js",
  "hermes/__init__.py",
  "claude/axis-agent-state.sh",
  "codex/axis-agent-state.sh",
  "copilot/axis-agent-state.sh",
  "cursor/axis-agent-state.sh",
  "devin/axis-agent-state.sh",
  "droid/axis-agent-state.sh",
  "kimi/axis-agent-state.sh",
  "mastracode/axis-agent-state.sh",
  "qodercli/axis-agent-state.sh",
];

const windowsAssets = [
  "claude/axis-agent-state.ps1",
  "codex/axis-agent-state.ps1",
  "copilot/axis-agent-state.ps1",
  "droid/axis-agent-state.ps1",
  "kimi/axis-agent-state.ps1",
  "qodercli/axis-agent-state.ps1",
];

test("integrations invoke fixed CLI operations without raw socket framing", async () => {
  for (const asset of assets) {
    const source = await readFile(join(root, asset), "utf8");
    expect(source).toContain("AXIS_BIN_PATH");
    expect(source).toContain("report-agent");
    expect(source).not.toContain("createConnection");
    expect(source).not.toContain("AF_UNIX");
    expect(source).not.toContain("sendall");
    expect(source).not.toContain("axis api");
  }
});

test("Windows integrations prefer AXIS_BIN_PATH without probing named pipes", async () => {
  for (const asset of windowsAssets) {
    const source = await readFile(join(root, asset), "utf8");
    expect(source).toContain("AXIS_BIN_PATH");
    expect(source).not.toContain("Test-Path");
    expect(source).not.toContain("& axis");
  }
});
