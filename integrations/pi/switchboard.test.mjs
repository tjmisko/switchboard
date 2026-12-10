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

test("should raise attention when a prompt opens and clear it when the prompt closes", async () => {
  const { handlers, ctx } = load();
  handlers.session_start({}, ctx);
  await sent(1);
  handlers.ui_prompt_start({}, ctx);
  const [[raised, payload]] = await sent(1);
  assert.equal(raised, "AttentionRaise");
  assert.equal(payload.tool_use_id, "pi-dialog");
  handlers.ui_prompt_end({}, ctx);
  const [[cleared]] = await sent(1);
  assert.equal(cleared, "AttentionClear");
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

function at(time) {
  Date.now = () => time;
}

function children(events) {
  return events.filter(([event]) => event === "ChildObserved").map(([, payload]) => payload);
}

function ending(payloads, id) {
  return payloads.find((p) => p.agent_id === id && p.end !== undefined)?.end;
}

const prompt = { role: "user", content: [{ type: "text", text: "Task: go" }] };

function child(agent, status, extra = {}) {
  return { agent, status, exitCode: null, messages: [prompt], ...extra };
}

function progress(handlers, ctx, results) {
  handlers.tool_execution_update({ toolCallId: "call", partialResult: { details: { results } } }, ctx);
}

async function started(args) {
  const { handlers, ctx } = load();
  handlers.session_start({}, ctx);
  await sent(1);
  handlers.tool_execution_start({ toolName: "subagent", toolCallId: "call", args }, ctx);
  return { handlers, ctx };
}

test("should keep each parallel child open until its own status is final when children report status", async () => {
  const realNow = Date.now;
  try {
    at(1_000);
    const tasks = ["a", "b", "c"].map((task) => ({ agent: "implementer", task }));
    const { handlers, ctx } = await started({ tasks });
    const update = (results) =>
      handlers.tool_execution_update({ toolCallId: "call", partialResult: { details: { results } } }, ctx);
    update([child("implementer", "running"), child("implementer", "running"), child("implementer", "pending")]);
    const opened = children(await sent(2));
    assert.deepEqual(opened.map((p) => p.agent_id).sort(), ["call#0", "call#1"]);
    assert.ok(opened.every((p) => p.end === undefined && p.start === 1_000));
    at(2_000);
    update([child("implementer", "completed", { exitCode: 0 }), child("implementer", "running"), child("implementer", "running")]);
    const next = children(await sent(2));
    assert.equal(ending(next, "call#0"), 2_000);
    assert.equal(next.find((p) => p.agent_id === "call#2").start, 2_000);
    at(9_000);
    update([child("implementer", "completed", { exitCode: 0 }), child("implementer", "running"), child("implementer", "failed", { exitCode: 1 })]);
    assert.equal(ending(children(await sent(1)), "call#2"), 9_000);
    at(12_000);
    handlers.tool_execution_end({ toolCallId: "call" }, ctx);
    const last = children(await sent(1));
    assert.deepEqual([last.length, ending(last, "call#1")], [1, 12_000]);
  } finally {
    Date.now = realNow;
  }
});

test("should close each chain step when the next step starts", async () => {
  const realNow = Date.now;
  try {
    at(1_000);
    const chain = [{ agent: "scout", task: "look" }, { agent: "planner", task: "plan {previous}" }];
    const { handlers, ctx } = await started({ chain });
    progress(handlers, ctx, [child("scout", "running")]);
    assert.equal(children(await sent(1))[0].agent_id, "call#0");
    at(4_000);
    handlers.tool_execution_update(
      { toolCallId: "call", partialResult: { details: { results: [child("scout", "completed", { exitCode: 0 }), child("planner", "running")] } } },
      ctx,
    );
    const step = children(await sent(2));
    assert.equal(ending(step, "call#0"), 4_000);
    assert.equal(step.find((p) => p.agent_id === "call#1").start, 4_000);
  } finally {
    Date.now = realNow;
  }
});

test("should close a parallel child when an older extension sets only exitCode", async () => {
  const realNow = Date.now;
  try {
    at(1_000);
    const tasks = [{ agent: "a", task: "x" }, { agent: "b", task: "y" }];
    const { handlers, ctx } = await started({ tasks });
    const old = (code) => ({ agent: "a", exitCode: code, messages: [prompt] });
    handlers.tool_execution_update({ toolCallId: "call", partialResult: { details: { results: [old(-1), old(-1)] } } }, ctx);
    assert.equal(children(await sent(2)).length, 2);
    at(3_000);
    handlers.tool_execution_update({ toolCallId: "call", partialResult: { details: { results: [old(0), old(-1)] } } }, ctx);
    const closed = children(await sent(1));
    assert.deepEqual([closed.length, ending(closed, "call#0")], [1, 3_000]);
  } finally {
    Date.now = realNow;
  }
});

test("should give parallel children of one agent type different labels when they run together", async () => {
  const tasks = [
    { agent: "implementer", task: "Implement the parser" },
    { agent: "implementer", task: "Implement   the\nwriter" },
    { agent: "implementer", task: "Implement the parser" },
  ];
  const { handlers, ctx } = await started({ tasks });
  handlers.tool_execution_update(
    { toolCallId: "call", partialResult: { details: { results: tasks.map((t) => child(t.agent, "running")) } } },
    ctx,
  );
  const labels = children(await sent(3))
    .sort((a, b) => a.agent_id.localeCompare(b.agent_id))
    .map((p) => p.label);
  assert.deepEqual(labels, [
    "implementer: Implement the parser #1",
    "implementer: Implement the writer",
    "implementer: Implement the parser #3",
  ]);
});

test("should keep labels within 128 characters when the agent name and task are long", async () => {
  const tasks = [0, 1].map(() => ({ agent: "a".repeat(300), task: "t".repeat(300) }));
  const { handlers, ctx } = await started({ tasks });
  handlers.tool_execution_update(
    { toolCallId: "call", partialResult: { details: { results: tasks.map((t) => child(t.agent, "running")) } } },
    ctx,
  );
  const labels = children(await sent(2)).map((p) => p.label);
  assert.equal(new Set(labels).size, 2);
  assert.ok(labels.every((l) => l.length <= 128), labels.join("\n"));
});

test("should label a single subagent call with its agent name only", async () => {
  const { handlers, ctx } = await started({ agent: "reviewer", task: "Review the diff" });
  progress(handlers, ctx, [child("reviewer", "running")]);
  const [opened] = children(await sent(1));
  assert.equal(opened.label, "reviewer");
});

function assistant(id, cost) {
  return {
    role: "assistant",
    responseId: id,
    model: "child-model",
    provider: "child-provider",
    usage: { input: 10, output: 5, cacheRead: 0, cacheWrite: 0, cost: { total: cost } },
  };
}

function settle() {
  return new Promise((resolve) => setTimeout(resolve, 300));
}

function logged() {
  return fs.existsSync(log) ? fs.readFileSync(log, "utf8").trim().split("\n").map((l) => l.slice(0, l.indexOf(" "))) : [];
}

test("should send usage for each new child assistant message keyed by the child when a child adds messages", async () => {
  const realNow = Date.now;
  try {
    at(1_000);
    const { handlers, ctx } = await started({ agent: "worker", task: "go" });
    progress(handlers, ctx, [child("worker", "running")]);
    await sent(1);
    const messages = [prompt, assistant("r1", 0.25)];
    const update = () =>
      handlers.tool_execution_update(
        { toolCallId: "call", partialResult: { details: { results: [child("worker", "running", { messages: [...messages] })] } } },
        ctx,
      );
    at(10_000);
    update();
    const first = await sent(2);
    const usage = first.filter(([event]) => event === "Usage").map(([, p]) => p);
    assert.equal(usage.length, 1);
    assert.equal(usage[0].message_id, "call#0:r1");
    assert.equal(usage[0].agent_id, "call#0");
    assert.equal(usage[0].session_id, "s1");
    assert.equal(usage[0].cost_total, 0.25);
    assert.equal(children(first)[0].last_activity, 10_000);
    messages.push({ role: "toolResult", content: [] }, { role: "assistant", timestamp: 77, usage: { input: 1 } });
    at(20_000);
    update();
    update();
    const second = await sent(2);
    await settle();
    assert.deepEqual(logged(), []);
    assert.deepEqual(
      second.filter(([event]) => event === "Usage").map(([, p]) => p.message_id),
      ["call#0:pi-77"],
    );
  } finally {
    Date.now = realNow;
  }
});

test("should throttle activity reports when a child adds messages in quick succession", async () => {
  const realNow = Date.now;
  try {
    at(1_000);
    const { handlers, ctx } = await started({ agent: "worker", task: "go" });
    progress(handlers, ctx, [child("worker", "running")]);
    await sent(1);
    const messages = [prompt];
    const update = () =>
      handlers.tool_execution_update(
        { toolCallId: "call", partialResult: { details: { results: [child("worker", "running", { messages: [...messages] })] } } },
        ctx,
      );
    at(2_500);
    messages.push({ role: "assistant", content: [] });
    update();
    await settle();
    assert.deepEqual(logged(), []);
    at(3_000);
    messages.push({ role: "toolResult", content: [] });
    update();
    const [[event, payload]] = await sent(1);
    assert.equal(event, "ChildObserved");
    assert.equal(payload.last_activity, 3_000);
    assert.equal(payload.end, undefined);
  } finally {
    Date.now = realNow;
  }
});

test("should name a child by its saved session id when the extension reports one", async () => {
  const realNow = Date.now;
  try {
    at(1_000);
    const tasks = [{ agent: "implementer", task: "a" }, { agent: "implementer", task: "b" }];
    const { handlers, ctx } = await started({ tasks });
    const fresh = (extra) => child("implementer", "running", { messages: [], ...extra });
    progress(handlers, ctx, [fresh(), fresh()]);
    await settle();
    assert.deepEqual(logged(), []);
    at(1_200);
    const session = "019aaaaa-0000-7000-8000-00000000000c";
    progress(handlers, ctx, [fresh({ sessionId: session }), fresh()]);
    const [opened] = children(await sent(1));
    assert.deepEqual([opened.agent_id, opened.start], [session, 1_000]);
    at(9_000);
    progress(handlers, ctx, [fresh({ sessionId: session, messages: [prompt, assistant("r1", 0.1)] }), fresh()]);
    const usage = (await sent(2)).filter(([event]) => event === "Usage").map(([, p]) => p.message_id);
    assert.deepEqual(usage, [`${session}:r1`]);
    at(10_000);
    handlers.tool_execution_end({ toolCallId: "call" }, ctx);
    const closed = children(await sent(3)).filter((p) => p.end !== undefined);
    assert.deepEqual(closed.map((p) => p.agent_id).sort(), [session, "call#1"].sort());
    assert.ok(closed.every((p) => p.end === 10_000));
  } finally {
    Date.now = realNow;
  }
});

test("should not show a child when it fails before it starts", async () => {
  const tasks = [{ agent: "missing", task: "a" }, { agent: "missing", task: "b" }];
  const { handlers, ctx } = await started({ tasks });
  const failed = child("missing", "failed", { messages: [] });
  progress(handlers, ctx, [failed, child("missing", "pending", { messages: [] })]);
  handlers.tool_execution_end({ toolCallId: "call", result: { details: { results: [failed, failed] } } }, ctx);
  await settle();
  assert.deepEqual(logged(), []);
});

test("should open a child at the call start and close it when its first result is already completed", async () => {
  const realNow = Date.now;
  try {
    at(1_000);
    const tasks = [{ agent: "implementer", task: "a" }, { agent: "implementer", task: "b" }];
    const { handlers, ctx } = await started({ tasks });
    at(4_000);
    const fast = child("implementer", "completed", { exitCode: 0, messages: [prompt, assistant("r1", 0.1)] });
    progress(handlers, ctx, [fast, child("implementer", "pending")]);
    const events = await sent(3);
    const shown = children(events);
    assert.deepEqual(
      shown.map((p) => [p.agent_id, p.start, p.end ?? 0]).sort(),
      [["call#0", 1_000, 0], ["call#0", 1_000, 4_000]],
    );
    assert.deepEqual(events.filter(([e]) => e === "Usage").map(([, p]) => p.message_id), ["call#0:r1"]);
  } finally {
    Date.now = realNow;
  }
});

test("should show a single call from its start to its end when the extension sends no updates", async () => {
  const realNow = Date.now;
  try {
    at(1_000);
    const { handlers, ctx } = await started({ agent: "reviewer", task: "Review" });
    at(7_000);
    handlers.tool_execution_end({ toolCallId: "call", result: { content: [] } }, ctx);
    const shown = children(await sent(2));
    assert.deepEqual(
      shown.map((p) => [p.agent_id, p.label, p.start, p.end ?? 0]).sort(),
      [["call#0", "reviewer", 1_000, 0], ["call#0", "reviewer", 1_000, 7_000]],
    );
  } finally {
    Date.now = realNow;
  }
});

test("should show a single call and send its usage when only the final result carries it", async () => {
  const realNow = Date.now;
  try {
    at(1_000);
    const { handlers, ctx } = await started({ agent: "reviewer", task: "Review" });
    at(7_000);
    const done = child("reviewer", "completed", { exitCode: 0, messages: [prompt, assistant("r9", 0.2)] });
    handlers.tool_execution_end({ toolCallId: "call", result: { details: { results: [done] } } }, ctx);
    const events = await sent(3);
    assert.equal(ending(children(events), "call#0"), 7_000);
    assert.deepEqual(events.filter(([e]) => e === "Usage").map(([, p]) => p.message_id), ["call#0:r9"]);
  } finally {
    Date.now = realNow;
  }
});

test("should start a chain step at the previous step's end when it is first seen finished", async () => {
  const realNow = Date.now;
  try {
    at(1_000);
    const chain = [{ agent: "scout", task: "look" }, { agent: "planner", task: "plan" }, { agent: "writer", task: "write" }];
    const { handlers, ctx } = await started({ chain });
    progress(handlers, ctx, [child("scout", "running")]);
    await sent(1);
    at(5_000);
    const done = (agent) => child(agent, "completed", { exitCode: 0 });
    progress(handlers, ctx, [done("scout"), done("planner"), child("writer", "running")]);
    const shown = children(await sent(4));
    assert.equal(ending(shown, "call#0"), 5_000);
    assert.deepEqual(
      shown.filter((p) => p.agent_id === "call#1").map((p) => [p.start, p.end ?? 0]).sort(),
      [[5_000, 0], [5_000, 5_000]],
    );
    assert.equal(shown.find((p) => p.agent_id === "call#2").start, 5_000);
  } finally {
    Date.now = realNow;
  }
});

test("should keep the call id for a child's line and usage when its session id arrives after its first message", async () => {
  const realNow = Date.now;
  try {
    at(1_000);
    const { handlers, ctx } = await started({ agent: "worker", task: "go" });
    progress(handlers, ctx, [child("worker", "running")]);
    assert.equal(children(await sent(1))[0].agent_id, "call#0");
    at(9_000);
    const session = "019aaaaa-0000-7000-8000-00000000000d";
    progress(handlers, ctx, [child("worker", "running", { sessionId: session, messages: [prompt, assistant("r1", 0.1)] })]);
    const events = await sent(2);
    assert.deepEqual(events.filter(([e]) => e === "Usage").map(([, p]) => p.message_id), ["call#0:r1"]);
    at(10_000);
    handlers.tool_execution_end({ toolCallId: "call" }, ctx);
    assert.deepEqual(children(await sent(1)).map((p) => [p.agent_id, p.end]), [["call#0", 10_000]]);
  } finally {
    Date.now = realNow;
  }
});

test("should send a lead usage id unchanged and without an agent id when the response id contains a colon", async () => {
  const { handlers, ctx } = load();
  handlers.session_start({}, ctx);
  await sent(1);
  handlers.message_end({ message: { role: "assistant", responseId: "chatcmpl:1", model: "m", usage: {} } }, ctx);
  const [[event, payload]] = await sent(1);
  assert.deepEqual([event, payload.message_id, "agent_id" in payload], ["Usage", "chatcmpl:1", false]);
});
