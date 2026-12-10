import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

const dir = fs.mkdtempSync(path.join(os.homedir(), ".cache", "switchboard-opencode-test-"));
const log = path.join(dir, "payloads.log");
const fake = path.join(dir, "hook");
fs.writeFileSync(
  fake,
  `#!/usr/bin/env node\nlet s = "";\nprocess.stdin.on("data", (d) => (s += d));\nprocess.stdin.on("end", () => require("node:fs").appendFileSync(${JSON.stringify(log)}, process.argv[2] + " " + process.argv[3] + " " + s + "\\n"));\n`,
  { mode: 0o755 },
);
process.env.SWITCHBOARD_HOOK = fake;
const { default: plugin } = await import("./tui.js");

test.after(() => fs.rmSync(dir, { recursive: true, force: true }));

function load(sessions, route) {
  let listener;
  const api = {
    data: {
      session: {
        get: (id) => sessions[id],
        status: (id) => sessions[id]?.status,
      },
      listen: (fn) => {
        listener = fn;
        return () => (listener = undefined);
      },
    },
    ui: { router: { current: () => route } },
  };
  const dispose = plugin.setup(api);
  return { dispose, emit: (type, data) => listener?.({ details: { type, data } }) };
}

async function sent(count) {
  for (let i = 0; i < 100; i++) {
    const lines = fs.existsSync(log) ? fs.readFileSync(log, "utf8").trim().split("\n") : [];
    if (lines.length >= count) {
      await new Promise((r) => setTimeout(r, 100));
      const all = fs.readFileSync(log, "utf8").trim().split("\n");
      fs.rmSync(log);
      return all
        .map((l) => l.split(" "))
        .map(([harness, event, ...rest]) => [harness, event, JSON.parse(rest.join(" "))]);
    }
    await new Promise((r) => setTimeout(r, 50));
  }
  throw new Error("hook not called");
}

function events(lines) {
  return lines.map(([, event]) => event).sort();
}

test("should start the session with its title when a session is on screen", async () => {
  const { dispose } = load({ s1: { title: "fix parser" } }, { type: "session", sessionID: "s1" });
  const [[harness, event, payload]] = await sent(1);
  assert.equal(harness, "opencode");
  assert.equal(event, "SessionStart");
  assert.deepEqual(payload, { cwd: process.cwd(), session_id: "s1", session_name: "fix parser" });
  dispose();
  assert.deepEqual(events(await sent(1)), ["SessionEnd"]);
});

test("should send nothing when no session is on screen", async () => {
  const { dispose, emit } = load({ s1: {} }, { type: "home" });
  emit("session.execution.started", { sessionID: "s1" });
  dispose();
  await new Promise((r) => setTimeout(r, 300));
  assert.equal(fs.existsSync(log), false);
});

test("should report the run when the selected session starts, ends, is interrupted and fails", async () => {
  const { dispose, emit } = load({ s1: { status: "running" } }, { type: "session", sessionID: "s1" });
  assert.deepEqual(events(await sent(2)), ["RunStart", "SessionStart"]);
  emit("session.execution.succeeded", { sessionID: "s1" });
  assert.deepEqual(events(await sent(1)), ["RunEnd"]);
  emit("session.execution.started", { sessionID: "s1" });
  assert.deepEqual(events(await sent(1)), ["RunStart"]);
  emit("session.execution.interrupted", { sessionID: "s1", reason: "user" });
  assert.deepEqual(events(await sent(1)), ["RunInterrupted"]);
  emit("session.execution.failed", { sessionID: "s1", error: { message: "rate limit" } });
  const [[, event, payload]] = await sent(1);
  assert.equal(event, "RunFailed");
  assert.equal(payload.error_message, "rate limit");
  emit("session.execution.failed", { sessionID: "s1", error: { code: 1 } });
  const [[, , bare]] = await sent(1);
  assert.equal("error_message" in bare, false);
  dispose();
  await sent(1);
});

test("should report a child session's dialog on the root and ignore the child's run", async () => {
  const sessions = { s1: {}, c1: { parentID: "s1" } };
  const { dispose, emit } = load(sessions, { type: "session", sessionID: "c1" });
  const [[, , start]] = await sent(1);
  assert.equal(start.session_id, "s1");
  emit("session.execution.started", { sessionID: "c1" });
  emit("permission.asked", { sessionID: "c1", id: "p1" });
  emit("form.created", { form: { sessionID: "s1", id: "f1" } });
  const raised = await sent(1);
  assert.deepEqual(events(raised), ["AttentionRaise"]);
  assert.equal(raised[0][2].session_id, "s1");
  assert.equal(raised[0][2].tool_use_id, "opencode-dialog");
  emit("permission.replied", { sessionID: "c1", requestID: "p1" });
  emit("form.cancelled", { sessionID: "s1", id: "f1" });
  assert.deepEqual(events(await sent(1)), ["AttentionClear"]);
  dispose();
  await sent(1);
});

test("should ignore events when they belong to a session that is not on screen", async () => {
  const { dispose, emit } = load({ s1: {}, s2: {} }, { type: "session", sessionID: "s1" });
  await sent(1);
  emit("session.execution.started", { sessionID: "s2" });
  emit("permission.asked", { sessionID: "s2", id: "p1" });
  emit("session.execution.started", { sessionID: "unknown" });
  dispose();
  assert.deepEqual(events(await sent(1)), ["SessionEnd"]);
});

test("should end the old session and start the new one when the route changes", async () => {
  const route = { type: "session", sessionID: "s1" };
  const { dispose, emit } = load({ s1: {}, s2: { title: "two" } }, route);
  await sent(1);
  route.sessionID = "s2";
  emit("session.created", { sessionID: "s3" });
  const lines = await sent(2);
  assert.deepEqual(
    lines.map(([, event, payload]) => `${event} ${payload.session_id}`).sort(),
    ["SessionEnd s1", "SessionStart s2"],
  );
  dispose();
  await sent(1);
});
