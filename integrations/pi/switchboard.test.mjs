import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

const dir = fs.mkdtempSync(path.join(os.homedir(), ".cache", "switchboard-pi-test-"));
const log = path.join(dir, "payloads.log");
const fake = path.join(dir, "hook");
fs.writeFileSync(
  fake,
  `#!/usr/bin/env node\nlet s = "";\nprocess.stdin.on("data", (d) => (s += d));\nprocess.stdin.on("end", () => require("node:fs").appendFileSync(${JSON.stringify(log)}, process.argv[3] + " " + s + "\\n"));\n`,
  { mode: 0o755 },
);
process.env.SWITCHBOARD_HOOK = fake;
const { default: extension } = await import("./switchboard.ts");

test.after(() => fs.rmSync(dir, { recursive: true, force: true }));

function load() {
  const handlers = {};
  extension({ on: (name, fn) => (handlers[name] = fn) });
  const ctx = {
    mode: "tui",
    model: { id: "m-start", provider: "p-start" },
    isIdle: () => true,
    sessionManager: { getSessionId: () => "s1" },
  };
  return { handlers, ctx };
}

async function sent(count) {
  for (let i = 0; i < 100; i++) {
    const lines = fs.existsSync(log) ? fs.readFileSync(log, "utf8").trim().split("\n") : [];
    if (lines.length >= count) {
      fs.rmSync(log);
      return lines.map((l) => [l.slice(0, l.indexOf(" ")), JSON.parse(l.slice(l.indexOf(" ") + 1))]);
    }
    await new Promise((r) => setTimeout(r, 50));
  }
  throw new Error("hook not called");
}

test("should carry provider and model on every pi usage event", async () => {
  const { handlers, ctx } = load();
  handlers.session_start({}, ctx);
  await sent(1);
  for (const [i, provider] of ["openrouter", "anthropic"].entries()) {
    handlers.message_end(
      { message: { role: "assistant", responseId: `r${i}`, model: `m${i}`, provider, usage: { input: 1 } } },
      ctx,
    );
    const [[event, payload]] = await sent(1);
    assert.equal(event, "Usage");
    assert.equal(payload.provider, provider);
    assert.equal(payload.model, `m${i}`);
  }
});

test("should carry provider and model on session start", async () => {
  const { handlers, ctx } = load();
  handlers.session_start({}, ctx);
  const [[event, payload]] = await sent(1);
  assert.equal(event, "SessionStart");
  assert.equal(payload.model, "m-start");
  assert.equal(payload.provider, "p-start");
});

test("should carry provider and model on model select", async () => {
  const { handlers, ctx } = load();
  handlers.session_start({}, ctx);
  await sent(1);
  handlers.model_select({ model: { id: "m2", provider: "p2" } }, ctx);
  const [[event, payload]] = await sent(1);
  assert.equal(event, "SessionStart");
  assert.equal(payload.model, "m2");
  assert.equal(payload.provider, "p2");
});
