import test from "node:test";
import assert from "node:assert/strict";
import { adaptSwitchboardTimeline, serviceChip, intersect, subtract, switchboardSessionSummary, switchboardTokenTotals, reportedCost, estimatedCost, costCaption, planLimitLines, planShareLines, pricingShown } from "./backend.ts";
import { buildBars, workIntervalsMs, concurrencyProfile } from "./model.ts";

function fixture(): any {
  return { v: 1, t0: Date.parse("2026-11-05T00:00:00Z"), window_end: Date.parse("2026-11-06T00:00:00Z"),
    detail: { sessions: { root: { name: "Port dashboard", usage: [{ model: "test", tokens: { input: 10, output: 20, cache_read: 30, cache_create: 40 }, cost_usd: null }] } }, agents: {} },
    lanes: [{ id: "root", pid: 42, agent: "claude", project: "switchboard", start: 0, end: null,
      segments: [[1000, 0], [1000, 1], [null, 2]], children: [{ id: "child", type: "Explore", activity: [[1500, null], [2000, 500]], attention: [[2200, null, 1]] }] }], totals: { tok_in: 10, tok_out: 20, cost_usd: null } };
}

test("compact spans reach the original render model with correct units and child accounting", () => {
  const raw = fixture(), original = JSON.stringify(raw);
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.equal(JSON.stringify(raw), original);
  assert.equal(data.lanes[0].end, "2026-11-05T00:00:04.000Z");
  assert.deepEqual(data.lanes[0].intervals.map((iv) => iv.status), ["", "working", "idle"]);
  assert.equal(data.lanes[0].subagents.length, 1);
  assert.equal(data.lanes[0].subagents[0].attention[0].reason, "user_input");
  assert.equal(data.summary.by_status.working, 1000 * 1e6);
  assert.equal(data.summary.attention_union, 1200 * 1e6);
  assert.equal(data.summary.attention_fanout, 1700 * 1e6);
  assert.equal(buildBars(data.lanes)[0].segments[0].label, "Port dashboard");
  assert.equal(concurrencyProfile(workIntervalsMs(data.lanes)).integralMs, 1700);
});

test("open tails grow at the reader and stop at the requested window", () => {
  const raw = fixture();
  const early = adaptSwitchboardTimeline(raw, raw.t0 + 3000);
  const later = adaptSwitchboardTimeline(raw, raw.t0 + 5000);
  assert.notEqual(early.lanes[0].end, later.lanes[0].end);
  assert.equal(adaptSwitchboardTimeline(raw, raw.window_end + 5000).lanes[0].end, new Date(raw.window_end).toISOString());
});

test("reported tokens and zero cost survive without invented pricing or turn counts", () => {
  const raw = fixture();
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  const tokens = switchboardTokenTotals(switchboardSessionSummary(data, data.lanes[0]));
  assert.ok(tokens);
  assert.equal(tokens.output, 20);
  assert.equal(tokens.billedInput, 80);
  assert.equal((tokens as { responses?: number }).responses, undefined);
  assert.equal((tokens as { peakContext?: number }).peakContext, undefined);
  assert.equal(reportedCost([]), null);
  assert.equal(reportedCost([{ cost_usd: null }]), null);
  assert.equal(reportedCost([{ cost_usd: 0 }]), 0);
});

test("legacy fixtures pass through and empty compact days remain renderable", () => {
  const legacy = { lanes: [], summary: {} };
  assert.equal(adaptSwitchboardTimeline(legacy), legacy);
  const raw = fixture(); raw.lanes = [];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.deepEqual(data.lanes, []);
  assert.equal(data.summary.attention_fanout, 0);
  assert.ok(Date.parse(data.summary.to) > Date.parse(data.summary.from));
});

test("attention-only children stay visible without becoming work", () => {
  const raw = fixture();
  raw.lanes[0].children[0].activity = [];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  const child = data.lanes[0].subagents[0];
  assert.equal(child.attention_only, true);
  assert.equal(child.attention[0].reason, "user_input");
  assert.equal(data.summary.attention_fanout, 1000 * 1e6);
  assert.equal(concurrencyProfile(workIntervalsMs(data.lanes)).integralMs, 1000);
});

test("suspect children carry their reason and stay out of work totals", () => {
  const raw = fixture();
  Object.assign(raw.lanes[0].children[0], { suspect: true, suspect_reason: "End time estimated from incomplete history" });
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  const child = data.lanes[0].subagents[0];
  assert.equal(child.suspect, true);
  assert.equal(child.suspect_reason, "End time estimated from incomplete history");
  assert.equal(concurrencyProfile(workIntervalsMs(data.lanes)).integralMs, 1000);
});

test("confirmed children report no suspect reason", () => {
  const data = adaptSwitchboardTimeline(fixture(), Date.parse("2026-11-05T00:00:04Z"));
  assert.equal(data.lanes[0].subagents[0].suspect, false);
  assert.equal(data.lanes[0].subagents[0].suspect_reason, "");
});

test("workflows group workers without adding work and parents retain their own work", () => {
  const raw = fixture(), lane = raw.lanes[0];
  lane.end = 10000;
  lane.segments = [[2000, 4], [2000, 1], [6000, 4]];
  lane.workflows = [{ id: "wf_x", name: "build-and-review", status: "running", start: 0, end: null }];
  lane.children = [
    { id: "wf_x", type: "workflow", activity: [[0, 10000]], attention: [] },
    { id: "impl", type: "workflow-subagent", description: "impl:task", phase: "Implement", workflow_id: "wf_x", activity: [[1000, 4000]], attention: [] },
    { id: "review", type: "workflow-subagent", description: "verify:task", phase: "Verify", workflow_id: "wf_x", activity: [[3000, 3000]], attention: [] },
  ];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 10000);
  assert.equal(data.lanes[0].subagents.length, 2);
  assert.equal(data.lanes[0].subagents[0].workflow_name, "build-and-review");
  assert.equal(data.lanes[0].subagents[1].workflow_phase, "Verify");
  assert.equal(data.summary.by_status.working, 2000 * 1e6);
  assert.equal(data.summary.attention_fanout, 9000 * 1e6);
  const profile = concurrencyProfile(workIntervalsMs(data.lanes));
  assert.equal(profile.integralMs, 9000);
  assert.equal(profile.maxN, 3);
});

test("should skip a child when its id names a workflow run whatever the id looks like", () => {
  const raw = fixture(), lane = raw.lanes[0];
  lane.end = 10000;
  lane.workflows = [{ id: "run-7", name: "build", status: "running", start: 0, end: null }];
  lane.children = [
    { id: "run-7", type: "workflow", activity: [[0, 10000]], attention: [] },
    { id: "impl", type: "workflow-subagent", workflow_id: "run-7", activity: [[1000, 4000]], attention: [] },
  ];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 10000);
  assert.deepEqual(data.lanes[0].subagents.map((s) => s.tool_use_id), ["impl"]);
  assert.equal(data.lanes[0].subagents[0].workflow_name, "build");
});

test("a running workflow alone leaves the parent delegating without inventing work", () => {
  const raw = fixture(), lane = raw.lanes[0];
  lane.end = 10000;
  lane.segments = [[10000, 4]];
  lane.children = [];
  lane.workflows = [{ id: "wf_x", name: "build-and-review", status: "running", start: 0, end: null }];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 10000);
  assert.equal(data.lanes[0].intervals[0].status, "dormant");
  assert.equal(data.lanes[0].workflows.length, 1);
  assert.equal(data.summary.attention_fanout, 0);
  assert.equal(concurrencyProfile(workIntervalsMs(data.lanes)).maxN, 0);
});

function delegation(focus: unknown, activity: unknown, work: unknown[][] = [[0, 1000, 1]], remote?: unknown) {
  const raw = fixture();
  raw.lanes[0].segments = work.map(([, length, code]) => [length, code]);
  raw.lanes[0].children = [];
  raw.lanes[0].focus = focus;
  raw.activity = activity;
  if (remote) raw.focus_remote = remote;
  return raw;
}

test("should extend open focus tails to the reader clock when the window is live", () => {
  const raw = delegation([[0, null]], [[0, null, 1]], [[0, null, 1]], [[0, null, "r"]]);
  const s = adaptSwitchboardTimeline(raw, raw.t0 + 3000);
  assert.equal(s.lanes[0].focus[0].end, new Date(raw.t0 + 3000).toISOString());
  assert.equal(s.focus_remote[0].end, new Date(raw.t0 + 3000).toISOString());
});

test("should adapt focus_remote into ISO spans with the selector when remote focus exists", () => {
  const raw = delegation([], [], [[0, 1000, 2]], [[1000, 500, "host:h:boot:b:pid:1:start:2"]]);
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 5000);
  assert.deepEqual(data.focus_remote, [{ start: "2026-11-05T00:00:01.000Z", end: "2026-11-05T00:00:01.500Z", selector: "host:h:boot:b:pid:1:start:2" }]);
});

test("should intersect and subtract spans when inputs overlap, touch, nest, are empty or unsorted", () => {
  assert.deepEqual(intersect([[0, 10]], [[5, 15]]), [[5, 10]]);
  assert.deepEqual(intersect([[0, 5]], [[5, 10]]), []);
  assert.deepEqual(intersect([[0, 10]], [[2, 3], [4, 5]]), [[2, 3], [4, 5]]);
  assert.deepEqual(intersect([], [[0, 1]]), []);
  assert.deepEqual(intersect([[8, 12], [0, 4]], [[3, 9]]), [[3, 4], [8, 9]]);
  assert.deepEqual(subtract([[0, 10]], [[5, 15]]), [[0, 5]]);
  assert.deepEqual(subtract([[0, 5]], [[5, 10]]), [[0, 5]]);
  assert.deepEqual(subtract([[0, 10]], [[2, 3], [4, 5]]), [[0, 2], [3, 4], [5, 10]]);
  assert.deepEqual(subtract([[2, 3]], [[0, 10]]), []);
  assert.deepEqual(subtract([[0, 1]], []), [[0, 1]]);
  assert.deepEqual(subtract([[8, 12], [0, 4]], [[3, 9]]), [[0, 3], [9, 12]]);
});

function suspendedFixture(segments: unknown, before?: unknown) {
  const raw = fixture();
  raw.lanes[0].segments = segments;
  raw.lanes[0].children = [];
  if (before !== undefined) raw.lanes[0].before = before;
  return raw;
}
const adaptedIntervals = (raw: any) => adaptSwitchboardTimeline(raw, raw.t0 + 10000).lanes[0].intervals;

test("should set underlying to the previous status when a suspended segment follows working", () => {
  const intervals = adaptedIntervals(suspendedFixture([[1000, 1], [1000, 5], [null, 2]]));
  assert.equal(intervals[1].underlying, "working");
  assert.equal("underlying" in intervals[0], false);
  assert.equal("underlying" in intervals[2], false);
});

test("should take underlying from before when the lane opens suspended", () => {
  const intervals = adaptedIntervals(suspendedFixture([[1000, 5], [null, 1]], 3));
  assert.equal(intervals[0].underlying, "permission");
});

test("should leave underlying unset when a suspended segment follows unknown or opens the lane", () => {
  assert.equal("underlying" in adaptedIntervals(suspendedFixture([[1000, 0], [1000, 5]]))[1], false);
  assert.equal("underlying" in adaptedIntervals(suspendedFixture([[1000, 5]]))[0], false);
});

test("should ignore before when it is not a known non-suspended status", () => {
  for (const before of ["x", 99, 5, null, -1, "length", 1.5]) {
    const intervals = adaptedIntervals(suspendedFixture([[1000, 5], [null, 1]], before));
    assert.equal("underlying" in intervals[0], false, String(before));
  }
});

test("should not count a suspended-over-working stretch as work", () => {
  const data = adaptSwitchboardTimeline(suspendedFixture([[1000, 1], [1000, 5]]), suspendedFixture([]).t0 + 2000);
  assert.equal(data.summary.by_status.working, 1000 * 1e6);
  assert.equal(data.summary.by_status.suspended, 1000 * 1e6);
  assert.equal(concurrencyProfile(workIntervalsMs(data.lanes)).integralMs, 1000);
});

test("should give the open suspended tail an underlying status when the lane is live", () => {
  const intervals = adaptedIntervals(suspendedFixture([[1000, 2], [null, 5]]));
  assert.equal(intervals[1].underlying, "idle");
});

test("a stored summary record joins the session by id and never replaces the provider's title", () => {
  const raw = fixture();
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  const record = { name: "Model title", description: "Ported the dashboard.", tasks: ["port", 7], summary: "Done." };
  const joined = switchboardSessionSummary(data, data.lanes[0], record);
  assert.ok(joined);
  assert.equal(joined.name, "Port dashboard");
  assert.equal(joined.description, "Ported the dashboard.");
  assert.deepEqual(joined.tasks, ["port", 7]);
  assert.equal(joined.summary, "Done.");
  const bare = switchboardSessionSummary(data, data.lanes[0]);
  assert.ok(bare);
  assert.deepEqual([bare.description, bare.tasks, bare.summary], ["", [], ""]);
  assert.equal(switchboardSessionSummary(data, data.lanes[0], { tasks: "not a list" })?.tasks.length, 0);
});

test("tool waits reach lanes and subagents and stay out of work totals", () => {
  const raw = fixture();
  raw.lanes[0].tool_waits = [[1200, 500]];
  raw.lanes[0].children[0].tool_waits = [[2000, 300]];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  const lane = data.lanes[0];
  assert.deepEqual(lane.tool_waits, [{ start: "2026-11-05T00:00:01.200Z", end: "2026-11-05T00:00:01.700Z" }]);
  const waited = lane.subagents.find((sa) => sa.tool_waits.length);
  assert.deepEqual(waited!.tool_waits, [{ start: "2026-11-05T00:00:02.000Z", end: "2026-11-05T00:00:02.300Z" }]);
  assert.equal(data.summary.attention_fanout, 1000 * 1e6);
  assert.equal(concurrencyProfile(workIntervalsMs(data.lanes)).integralMs, 1000);
});

test("an open tool wait runs to the reader's now", () => {
  const raw = fixture();
  raw.lanes[0].tool_waits = [[3000, null]];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.deepEqual(data.lanes[0].tool_waits, [{ start: "2026-11-05T00:00:03.000Z", end: "2026-11-05T00:00:04.000Z" }]);
});

test("lanes without tool waits carry an empty list", () => {
  const data = adaptSwitchboardTimeline(fixture(), Date.parse("2026-11-05T00:00:04Z"));
  assert.deepEqual(data.lanes[0].tool_waits, []);
  assert.ok(data.lanes[0].subagents.every((sa) => Array.isArray(sa.tool_waits) && sa.tool_waits.length === 0));
});

test("tool calls reach lanes and subagents with ISO times and their labels", () => {
  const raw = fixture();
  raw.lanes[0].tool_calls = [[1200, 500, "test", "cargo test", "run suite"]];
  raw.lanes[0].children[0].tool_calls = [[2000, 300, "build", "make", ""]];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.deepEqual(data.lanes[0].tool_calls, [{ start: "2026-11-05T00:00:01.200Z", end: "2026-11-05T00:00:01.700Z",
    category: "test", command: "cargo test", description: "run suite" }]);
  const child = data.lanes[0].subagents.find((sa) => sa.tool_calls.length);
  assert.equal(child!.tool_calls[0].category, "build");
  assert.equal(child!.tool_calls[0].description, "");
});

test("an open tool call runs to the reader's now and malformed calls are dropped", () => {
  const raw = fixture();
  raw.lanes[0].tool_calls = [[3000, null, "wait", "sleep 9", null], [3500, 0, "x", "y", "z"]];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.equal(data.lanes[0].tool_calls.length, 1);
  assert.equal(data.lanes[0].tool_calls[0].end, "2026-11-05T00:00:04.000Z");
  assert.equal(data.lanes[0].tool_calls[0].description, "");
});

test("lanes without tool calls carry an empty list", () => {
  const data = adaptSwitchboardTimeline(fixture(), Date.parse("2026-11-05T00:00:04Z"));
  assert.deepEqual(data.lanes[0].tool_calls, []);
});

test("cost estimates sum one route and say when a model in it was left out", () => {
  const plan = (usd: number | null) => ({ route: "plan" as const, estimated_usd: usd });
  const metered = (usd: number | null) => ({ route: "metered" as const, estimated_usd: usd });
  assert.equal(estimatedCost([], "plan"), null);
  assert.equal(estimatedCost([plan(null)], "plan"), null);
  assert.equal(estimatedCost([plan(5)], "metered"), null);
  assert.deepEqual(estimatedCost([plan(1.5), plan(0.5), metered(0.01)], "plan"), { usd: 2, partial: false });
  assert.deepEqual(estimatedCost([plan(1.5), plan(null), metered(null)], "plan"), { usd: 1.5, partial: true });
  assert.deepEqual(estimatedCost([metered(0)], "metered"), { usd: 0, partial: false });
  const raw = fixture();
  Object.assign(raw.detail.sessions.root.usage[0], metered(0.25));
  const lane = adaptSwitchboardTimeline(raw, raw.t0 + 4000).lanes[0];
  assert.deepEqual(lane.billed_cost, { usd: 0.25, partial: false });
  assert.equal(lane.plan_cost, null);
});

test("the cost caption names the route and any unpriced models in it", () => {
  const totals = { prices_fetched_at: 5, unpriced_models: { plan: ["mystery", ""], metered: [] } };
  assert.equal(costCaption(totals, "metered"), "billed per token");
  assert.equal(costCaption(totals, "plan"), "plan usage at API prices · excludes mystery, unknown model");
  assert.equal(costCaption({}, "plan"), "plan usage at API prices · no price list yet");
  assert.equal(costCaption({}, "metered"), "billed per token");
});

test("should show cost only when the totals carry a spend or plan figure", () => {
  assert.equal(pricingShown({ spend_usd: null, plan_usd: null }), true);
  assert.equal(pricingShown({ spend_usd: 1.5 }), true);
  assert.equal(pricingShown({ tok_in: 1, plan: { limits: [] } }), false);
  assert.equal(pricingShown({}), false);
  assert.equal(pricingShown(null), false);
});

test("should leave a lane with no cost when pricing is off and usage has no route", () => {
  const usage = [{ model: "m", tokens: { input: 1, output: 2, cache_read: 0, cache_create: 0 } }];
  assert.equal(reportedCost(usage), null);
  assert.equal(estimatedCost(usage, "plan"), null);
  assert.equal(estimatedCost(usage, "metered"), null);
});

test("plan limits read as provider, label, percent and time to reset", () => {
  const now = Date.parse("2026-11-19T00:00:00Z");
  const totals = { plan: { limits: [
    { id: "claude:weekly_all", provider: "claude", label: "Weekly", percent: 57, resets_at: now + (6 * 24 + 4) * 3600e3 },
    { id: "claude:weekly_scoped:fable", provider: "claude", label: "Weekly · Fable", percent: 86.4, resets_at: now + 90 * 60e3 },
    { id: "codex:window_300m", provider: "codex", label: "5-hour", percent: 12, resets_at: null },
    { id: "x:y", provider: "other", label: "Odd", percent: 80, resets_at: now - 5 }] } };
  assert.deepEqual(planLimitLines(totals, now), [
    { text: "Claude Weekly 57% · resets in 6d 4h", high: false },
    { text: "Claude Weekly · Fable 86% · resets in 1h 30m", high: true },
    { text: "Codex 5-hour 12%", high: false },
    { text: "other Odd 80% · resets in 0m", high: true }]);
  assert.deepEqual(planLimitLines({}, now), []);
});

test("a session's plan share is labelled from the day's limits and drops specks", () => {
  const totals = { plan: { limits: [{ id: "claude:weekly_all", label: "Weekly" }] } };
  assert.deepEqual(planShareLines({ "claude:weekly_all": 3.25, "claude:gone": 1, "claude:tiny": 0.01 }, totals),
    ["Weekly 3.3 pts", "claude:gone 1.0 pts"]);
  assert.deepEqual(planShareLines(null, totals), []);
  assert.deepEqual(planShareLines({ "claude:weekly_all": 2 }, undefined), ["claude:weekly_all 2.0 pts"]);
});

test("should split agent session time into tool, permission and useful time when a child waits on both", () => {
  const raw = fixture();
  raw.lanes[0].tool_waits = [[1200, 500]];
  raw.lanes[0].children[0].tool_waits = [[2000, 300]];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.equal(data.summary.agent_session, (1000 + 2500) * 1e6);
  assert.equal(data.summary.tool_wait, (500 + 200) * 1e6);
  assert.equal(data.summary.permission_wait, 1800 * 1e6);
  assert.equal(data.summary.attention_fanout, 1000 * 1e6);
  const s = data.summary;
  assert.equal(s.agent_session - s.tool_wait - s.permission_wait, s.attention_fanout);
});

test("should count root permission intervals as session time and permission wait", () => {
  const raw = fixture();
  raw.lanes[0].segments = [[1000, 0], [1000, 1], [500, 3], [null, 2]];
  raw.lanes[0].children = [];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.equal(data.summary.agent_session, 1500 * 1e6);
  assert.equal(data.summary.permission_wait, 500 * 1e6);
  assert.equal(data.summary.tool_wait, 0);
});

test("should not count suspect children in session, tool or permission time", () => {
  const raw = fixture();
  raw.lanes[0].children[0].suspect = true;
  raw.lanes[0].children[0].tool_waits = [[2000, 300]];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.equal(data.summary.agent_session, 1000 * 1e6);
  assert.equal(data.summary.tool_wait, 0);
  assert.equal(data.summary.permission_wait, 0);
});

function withOperator(operator: unknown) {
  const raw = fixture();
  raw.lanes[0].starttime = 7;
  raw.operator = operator;
  return raw;
}

test("should adapt operator rows into ISO spans and map a local who to its lane when operator exists", () => {
  const raw = withOperator({
    contexts: [[1000, 2000, ["session", "42:7"]], [3000, 500, ["project", "/work/a"]]],
    switches: [[3000, ["session", "42:7"], ["project", "/work/a"], "project"]],
    recovery: [[3000, 1000]],
    away: [[3500, 400]],
  });
  const original = JSON.stringify(raw);
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 5000);
  assert.equal(JSON.stringify(raw), original);
  assert.deepEqual(data.operator!.contexts[0], { start: "2026-11-05T00:00:01.000Z", end: "2026-11-05T00:00:03.000Z", ctx: { kind: "session", who: "42:7", session_id: "root" } });
  assert.deepEqual(data.operator!.contexts[1].ctx, { kind: "project", project: "/work/a" });
  assert.deepEqual(data.operator!.switches, [{ at: "2026-11-05T00:00:03.000Z", from: { kind: "session", who: "42:7", session_id: "root" }, to: { kind: "project", project: "/work/a" }, reason: "project" }]);
  assert.deepEqual(data.operator!.recovery, [{ start: "2026-11-05T00:00:03.000Z", end: "2026-11-05T00:00:04.000Z" }]);
  assert.deepEqual(data.operator!.away, [{ start: "2026-11-05T00:00:03.500Z", end: "2026-11-05T00:00:03.900Z" }]);
  assert.equal(data.operator!.since, null);
});

test("should adapt since to an ISO time when the timeline sends it", () => {
  const data = adaptSwitchboardTimeline(withOperator({ contexts: [], switches: [], recovery: [], away: [], since: -2000 }), Date.parse("2026-11-05T00:00:04Z"));
  assert.equal(data.operator!.since, "2026-11-04T23:59:58.000Z");
});

test("should adapt reader spans into ISO times and close an open one at the live edge", () => {
  const raw = fixture();
  raw.readers = [
    { start: 1000, end: 2500, pid: 9, window: 2, resource: "/c/a.md", title: "A", session_id: "root" },
    { start: 3000, end: null, pid: 9, window: 1, resource: "/c/b.md", title: "", session_id: "root" },
  ];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.deepEqual(data.readers, [
    { start: "2026-11-05T00:00:01.000Z", end: "2026-11-05T00:00:02.500Z", pid: 9, window: 2, resource: "/c/a.md", title: "A", session_id: "root" },
    { start: "2026-11-05T00:00:03.000Z", end: "2026-11-05T00:00:04.000Z", pid: 9, window: 1, resource: "/c/b.md", title: "", session_id: "root" },
  ]);
});

test("should leave the readers key out when the timeline has none", () => {
  const data = adaptSwitchboardTimeline(fixture(), Date.parse("2026-11-05T00:00:04Z"));
  assert.equal("readers" in data, false);
});

test("should leave the operator key out when the timeline has none", () => {
  const raw = fixture();
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.equal("operator" in data, false);
});

test("should give empty lists when operator has no rows", () => {
  const data = adaptSwitchboardTimeline(withOperator({ contexts: [], switches: [], recovery: [], away: [] }), Date.parse("2026-11-05T00:00:04Z"));
  assert.deepEqual(data.operator, { contexts: [], switches: [], recovery: [], away: [], since: null });
});

test("should keep a remote who without a lane and an unknown local who without a session_id", () => {
  const selector = "host:h:boot:0123456789abcdef0123456789abcdef:pid:1:start:2";
  const raw = withOperator({ contexts: [[0, 1000, ["session", selector]], [1000, 1000, ["session", "99:1"]]], switches: [], recovery: [], away: [] });
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.deepEqual(data.operator!.contexts.map((row) => row.ctx), [
    { kind: "session", who: selector, session_id: null },
    { kind: "session", who: "99:1", session_id: null },
  ]);
});

test("should treat an unknown or malformed context as elsewhere without throwing", () => {
  const raw = withOperator({ contexts: [[0, 1000, ["elsewhere"]], [1000, 1000, null], [2000, 500, ["bogus", "x"]]], switches: [[0, null, undefined, "session"]], recovery: [], away: [] });
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.deepEqual(data.operator!.contexts.map((row) => row.ctx.kind), ["elsewhere", "elsewhere", "elsewhere"]);
  assert.deepEqual(data.operator!.switches[0].from, { kind: "elsewhere" });
});

test("should end an open operator span at the reader clock when its length is null", () => {
  const raw = withOperator({ contexts: [[1000, null, ["project", "/p"]]], switches: [], recovery: [[2000, null]], away: [] });
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 3000);
  assert.equal(data.operator!.contexts[0].end, "2026-11-05T00:00:03.000Z");
  assert.equal(data.operator!.recovery[0].end, "2026-11-05T00:00:03.000Z");
});

test("should tolerate an operator value that is not an object", () => {
  for (const bad of [null, 5, "x"]) {
    const data = adaptSwitchboardTimeline(withOperator(bad), Date.parse("2026-11-05T00:00:04Z"));
    assert.equal(data.lanes.length, 1);
  }
});

test("should tolerate operator lists that are missing", () => {
  const data = adaptSwitchboardTimeline(withOperator({}), Date.parse("2026-11-05T00:00:04Z"));
  assert.deepEqual(data.operator, { contexts: [], switches: [], recovery: [], away: [], since: null });
});

test("status code 7 reads as waiting and counts its own time", () => {
  const raw = fixture();
  raw.lanes[0].segments = [[1000, 1], [1000, 7], [null, 2]];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.deepEqual(data.lanes[0].intervals.map((iv) => iv.status), ["working", "waiting", "idle"]);
  assert.equal(data.summary.by_status.waiting, 1000 * 1e6);
  assert.equal(data.summary.by_status.working, 1000 * 1e6);
  assert.equal(concurrencyProfile(workIntervalsMs(data.lanes)).integralMs, 1700);
});

test("status code 8 reads as scheduled and stays out of session and tool time", () => {
  const raw = fixture();
  raw.lanes[0].children = [];
  raw.lanes[0].segments = [[1000, 1], [1000, 8], [null, 2]];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.deepEqual(data.lanes[0].intervals.map((iv) => iv.status), ["working", "scheduled", "idle"]);
  assert.equal(data.summary.by_status.scheduled, 1000 * 1e6);
  assert.equal(data.summary.agent_session, 1000 * 1e6);
  assert.equal(data.summary.tool_wait, 0);
});

test("waiting time counts toward session and tool time but not useful time", () => {
  const raw = fixture();
  raw.lanes[0].children = [];
  raw.lanes[0].segments = [[1000, 1], [1000, 7], [null, 2]];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  assert.equal(data.summary.agent_session, 2000 * 1e6);
  assert.equal(data.summary.tool_wait, 1000 * 1e6);
  assert.equal(concurrencyProfile(workIntervalsMs(data.lanes)).integralMs, 1000);
});

test("task spans become dated task rows with a role and an open end at the reader", () => {
  const raw = fixture();
  raw.lanes[0].tasks = [[1000, 1000, "process", "cargo test", "work", true], [2000, null, "timer", null, "work", true], [500, 100, "agent", null, "work", false]];
  const data = adaptSwitchboardTimeline(raw, raw.t0 + 4000);
  const tasks = data.lanes[0].tasks;
  assert.equal(tasks.length, 3);
  assert.deepEqual(tasks[0], { start: "2026-11-05T00:00:01.000Z", end: "2026-11-05T00:00:02.000Z", kind: "process", command: "cargo test", role: "work", counts: true });
  assert.equal(tasks[1].end, "2026-11-05T00:00:04.000Z");
  assert.equal(tasks[1].command, "");
  assert.equal(tasks[2].counts, false);
});

test("a lane without task spans carries an empty task list", () => {
  const raw = fixture();
  assert.deepEqual(adaptSwitchboardTimeline(raw, raw.t0 + 4000).lanes[0].tasks, []);
});

test("the service chip says serving with the port when the service is ready", () => {
  assert.equal(serviceChip([{ name: "dev", port: 5173, state: "ready" }]), "serving dev :5173");
});

test("the service chip drops the port when the service has none", () => {
  assert.equal(serviceChip([{ name: "watch", port: null, state: "ready" }]), "serving watch");
});

test("the service chip says starting or stopping before the service is ready", () => {
  assert.equal(serviceChip([{ name: "dev", port: 5173, state: "starting" }]), "starting dev :5173");
  assert.equal(serviceChip([{ name: "dev", port: 5173, state: "stopping" }]), "stopping dev :5173");
});

test("the service chip counts the other services and is empty without any", () => {
  assert.equal(serviceChip([{ name: "dev", port: 1, state: "ready" }, { name: "db", port: 2, state: "ready" }]), "serving dev :1 +1");
  assert.equal(serviceChip([]), "");
  assert.equal(serviceChip(undefined), "");
  assert.equal(serviceChip([{ port: 1 }, null]), "");
});

test("a lane keeps the services the server sent", () => {
  const raw = fixture();
  raw.lanes[0].services = [{ name: "dev", port: 5173, state: "ready" }];
  assert.deepEqual(adaptSwitchboardTimeline(raw, raw.t0 + 4000).lanes[0].services, raw.lanes[0].services);
});
