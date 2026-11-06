"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const { adaptSwitchboardTimeline, switchboardSessionSummary, switchboardTokenTotals, reportedCost } = require("./backend.js");
const { buildBars, workIntervalsMs, concurrencyProfile } = require("./model.js");

function fixture() {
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
  assert.equal(data.summary.attention_union, 3000 * 1e6);
  assert.equal(data.summary.attention_fanout, 3500 * 1e6);
  assert.equal(buildBars(data.lanes)[0].segments[0].label, "Port dashboard");
  assert.equal(concurrencyProfile(workIntervalsMs(data.lanes)).integralMs, 3500);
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
  assert.equal(tokens.output, 20);
  assert.equal(tokens.billedInput, 80);
  assert.equal(tokens.responses, undefined);
  assert.equal(tokens.peakContext, undefined);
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
