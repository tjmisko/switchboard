import test from "node:test";
import assert from "node:assert/strict";
import {
  laneIdentity, laneFlagKey, rawSessionId, laneProvider, providerLabel, billingProviderLabel, providerLegend, adaptProviderTimeline,
  normalizedCost, apiEquivalentCost, costCoveragePercent, routeCosts, billingMismatches,
  collapsedStatus, leadLabel, nameSegments, buildBars, spanInefficiency, switchArrivals, contextSwitches, switchArrows, rulerSegments, lastFocusSpanBefore, focusSpanAt, laneInstanceKey, incomingFocus, outgoingFocus, laneUnblocks, switchRecoveries,
  deflickerIntervals, deflickerLanes, shownStatus, FLICKER_MS,
  operatorTime, splitLabelMode, operatorSwitchList, switchReasonCounts, switchReasonsLabel,
  readerLabel, readersDuring, laneReadingMs,
  presenceSplitMs, awayIdleMs, packLanes,
  workingSpans, aloftFlightSpans, agentUptimeMs, workIntervalsMs, concurrencyProfile, graphAwareAttention, alignLiveTail,
  projectHoursMs, suspectSinceMs, clipSpanMs, laneActiveMs,
  freeBlockStats, FREE_BLOCK_DEEP_MS, FREE_BLOCK_FRAG_MS,
  freeBucketStats, FREE_BUCKETS,
  suspectTailMs, normalizeView, VIEW_ORDER, stepView, scaleGeometry, visiblePlotCenter, fitAloftSpan, dayViewAction,
  parseISODate, stepISODate, stepISOMonth, clampISODate, monthGrid,
  localDayBoundsMs, dayWindowMs, formulaRowsHTML, liveBoardHTML,
  fmtBytes, spawnedBytes, laneMemory, memoryWindow, pressureWindow,
  summaryTasks, summaryBodyHTML, summaryHintText,
  fmtTokens, shortModel, tokenBilled, tokenTotals, tokenRowsHTML,
  callsOverlappingMs, rankWaitCategories, truncateText, toplineTermShown, fmtToplineDuration, resolveGuideTab, resolveEvidenceTab, stepGuideTab, restoreToggle, guideKeyAction,
} from "./model.ts";

import type {
  ArrowContext, Bar, FlightSpan, FreeBucketStat, OperatorTime, Pair, ProjectHours, SummaryLike, Switch,
} from "./model.ts";
import type { CostedRecord, Interval, Lane, Operator, OperatorCtx, Reader, Subagent, TimelineData } from "./types.ts";

const BASE = "2026-06-26T17:00:00-07:00";
const baseMs = Date.parse(BASE);
function at(min: number): string {
  return new Date(baseMs + min * 60000).toISOString();
}
function span(label: string, fromMin: number, toMin: number) {
  return { label, start: at(fromMin), end: at(toMin) };
}

test("laneIdentity keys by session_id when present", () => {
  assert.equal(laneIdentity({ session_id: "abc", pid: 42 }), "abc");
});

test("laneIdentity falls back to pid when session_id is absent", () => {
  assert.equal(laneIdentity({ pid: 42 }), "pid:42");
  assert.equal(laneIdentity({ session_id: "", pid: 42 }), "pid:42");
});

test("a session renamed mid-life renders one bar with multiple name segments", () => {
  const lane = {
    session_id: "s1",
    pid: 100,
    project: "sb",
    start: at(-5),
    end: at(60),
    names: [span("first-name", 0, 30), span("second-name", 30, 60)],
  };
  const bars = buildBars([lane]);
  assert.equal(bars.length, 1, "one session -> one bar");

  const segs = bars[0].segments;
  const nameSegs = segs.filter((s) => s.kind === "name");
  assert.equal(nameSegs.length, 2, "two /name spans -> two name segments");
  assert.deepEqual(
    nameSegs.map((s) => s.label),
    ["first-name", "second-name"],
    "segments labeled by each slug in order",
  );

  const lead = segs.find((s) => s.kind === "lead");
  assert.ok(lead, "a lead segment covers the pre-/name stretch");
  assert.equal(lead.label, "sb");
  assert.equal(lead.start, Date.parse(at(-5)));
  assert.equal(lead.end, Date.parse(at(0)), "lead ends where the first /name begins");

  for (let i = 1; i < segs.length; i++) assert.equal(segs[i].start, segs[i - 1].end);
  assert.equal(segs[segs.length - 1].end, Date.parse(at(60)));
});

test("renaming never splits a session into multiple bars (identity is stable)", () => {
  const lane = {
    session_id: "s1",
    pid: 100,
    start: at(0),
    end: at(60),
    names: [span("old", 0, 30), span("new", 30, 60)],
  };
  const bars = buildBars([lane]);
  assert.equal(bars.length, 1);
  assert.equal(bars[0].key, "s1", "the single bar is keyed by session identity");
});

test("two concurrent sessions render as two separate bars, each independently named", () => {
  const a = {
    session_id: "A",
    pid: 1,
    project: "sb",
    start: at(0),
    end: at(50),
    names: [span("alpha", 5, 50)],
  };
  const b = {
    session_id: "B",
    pid: 2,
    project: "acme",
    start: at(10),
    end: at(60),
    names: [span("beta", 12, 60)],
  };
  const bars = buildBars([a, b]);
  assert.equal(bars.length, 2, "two overlapping sessions -> two bars (never merged)");
  assert.deepEqual(bars.map((x) => x.key), ["A", "B"]);

  const labelsOf = (bar: Bar) => bar.segments.filter((s) => s.kind === "name").map((s) => s.label);
  assert.deepEqual(labelsOf(bars[0]), ["alpha"]);
  assert.deepEqual(labelsOf(bars[1]), ["beta"]);
});

test("two concurrent sessions that share a name stay separate bars", () => {
  const a = { session_id: "A", pid: 1, start: at(0), end: at(30), names: [span("same", 0, 30)] };
  const b = { session_id: "B", pid: 2, start: at(0), end: at(30), names: [span("same", 0, 30)] };
  const bars = buildBars([a, b]);
  assert.equal(bars.length, 2);
  assert.notEqual(bars[0].key, bars[1].key);
});

test("a session with no /name yet is one lead segment over its whole life", () => {
  const lane = { session_id: "s1", pid: 9, project: "dots", start: at(0), end: at(40), names: null };
  const segs = nameSegments(lane);
  assert.equal(segs.length, 1);
  assert.equal(segs[0].kind, "lead");
  assert.equal(segs[0].label, "dots");
  assert.equal(segs[0].start, Date.parse(at(0)));
  assert.equal(segs[0].end, Date.parse(at(40)));
});

test("lead label prefers project_full, then project, then first raw label", () => {
  assert.equal(leadLabel({ project_full: "Switchboard", project: "sb" }), "Switchboard");
  assert.equal(leadLabel({ project: "sb" }), "sb");
  assert.equal(leadLabel({ labels: [{ label: "Claude Code" }] }), "Claude Code");
  assert.equal(leadLabel({}), "");
});

test("no leading lead segment when the first /name starts at lane.start", () => {
  const lane = { session_id: "s1", pid: 1, project: "sb", start: at(0), end: at(30), names: [span("n", 0, 30)] };
  const segs = nameSegments(lane);
  assert.equal(segs.length, 1);
  assert.equal(segs[0].kind, "name");
  assert.equal(segs[0].label, "n");
});

function interval(status: string, fromMs: number, toMs: number): Interval {
  return { status, start: new Date(fromMs).toISOString(), end: new Date(toMs).toISOString() };
}

test("spanInefficiency returns 0.5 when the span is exactly half idle/waiting", () => {
  const segStart = baseMs;
  const segEnd = baseMs + 60000;
  const lane = {
    intervals: [
      interval("active", segStart, segStart + 30000),
      interval("idle", segStart + 30000, segEnd),
    ],
  };
  assert.equal(spanInefficiency(lane, segStart, segEnd), 0.5);
});

test("spanInefficiency returns 0 when the span is fully working with no waiting status", () => {
  const segStart = baseMs;
  const segEnd = baseMs + 60000;
  const lane = {
    intervals: [
      interval("active", segStart, segStart + 30000),
      interval("active", segStart + 30000, segEnd),
    ],
  };
  assert.equal(spanInefficiency(lane, segStart, segEnd), 0);
});

test("spanInefficiency returns null when the span has zero length", () => {
  const at0 = baseMs;
  const lane = { intervals: [interval("idle", at0 - 1000, at0 + 1000)] };
  assert.equal(spanInefficiency(lane, at0, at0), null);
});

test("spanInefficiency does not count delegating/dormant (waiting on a subagent) as inefficient", () => {
  const segStart = baseMs;
  const segEnd = baseMs + 100000;
  const lane = {
    intervals: [
      interval("working", segStart, segStart + 20000),
      interval("dormant", segStart + 20000, segStart + 60000),
      interval("delegating", segStart + 60000, segStart + 90000),
      interval("idle", segStart + 90000, segEnd),
    ],
  };
  assert.equal(spanInefficiency(lane, segStart, segEnd), 0.1);
});

test("spanInefficiency should count scheduled as idle and not count waiting when both appear", () => {
  const segStart = baseMs;
  const segEnd = baseMs + 100000;
  const lane = {
    intervals: [
      interval("waiting", segStart, segStart + 50000),
      interval("scheduled", segStart + 50000, segStart + 80000),
      interval("working", segStart + 80000, segEnd),
    ],
  };
  assert.equal(spanInefficiency(lane, segStart, segEnd), 0.3);
});

function focusSpan(fromMs: number, dwellMs: number) {
  return { start: new Date(fromMs).toISOString(), end: new Date(fromMs + dwellMs).toISOString() };
}

test("switchArrivals keeps a focus arrival whose dwell meets the flicker floor", () => {
  assert.deepEqual(switchArrivals([focusSpan(baseMs, 500)], 500), [baseMs]);
});

test("switchArrivals drops sub-flicker focus events (notification / focus-follows-mouse)", () => {
  assert.deepEqual(switchArrivals([focusSpan(baseMs, 300)], 500), []);
});

test("switchArrivals keeps brief-but-real switches above the floor — thrash still counts", () => {
  const spans = [
    focusSpan(baseMs + 0, 1200),
    focusSpan(baseMs + 5000, 800),
    focusSpan(baseMs + 9000, 200),
    focusSpan(baseMs + 12000, 60000),
  ];
  assert.deepEqual(switchArrivals(spans, 500), [baseMs + 0, baseMs + 5000, baseMs + 12000]);
});

test("switchArrivals returns arrival starts sorted ascending", () => {
  const spans = [focusSpan(baseMs + 10000, 1000), focusSpan(baseMs, 1000)];
  assert.deepEqual(switchArrivals(spans, 500), [baseMs, baseMs + 10000]);
});

test("switchArrivals ignores unparseable spans and empty/absent input", () => {
  assert.deepEqual(switchArrivals([], 500), []);
  assert.deepEqual(switchArrivals(null, 500), []);
  assert.deepEqual(switchArrivals([{ start: "nope", end: "nope" }], 500), []);
});

test("should mark a submit when a lane goes to working from idle, permission or nothing", () => {
  const ivs = [
    interval("working", baseMs, baseMs + 1000),
    interval("idle", baseMs + 1000, baseMs + 2000),
    interval("working", baseMs + 2000, baseMs + 3000),
    interval("permission", baseMs + 3000, baseMs + 4000),
    interval("working", baseMs + 4000, baseMs + 5000),
  ];
  assert.deepEqual(laneUnblocks(ivs), [baseMs, baseMs + 2000, baseMs + 4000]);
});

test("should not mark a submit when working follows another running status", () => {
  const ivs = [
    interval("idle", baseMs, baseMs + 1000),
    interval("working", baseMs + 1000, baseMs + 2000),
    interval("dormant", baseMs + 2000, baseMs + 3000),
    interval("working", baseMs + 3000, baseMs + 4000),
    interval("delegating", baseMs + 4000, baseMs + 5000),
    interval("working", baseMs + 5000, baseMs + 6000),
  ];
  assert.deepEqual(laneUnblocks(ivs), [baseMs + 1000]);
});

test("should mark a submit after scheduled but not after waiting when the lane goes to working", () => {
  const ivs = [
    interval("waiting", baseMs, baseMs + 1000),
    interval("working", baseMs + 1000, baseMs + 2000),
    interval("scheduled", baseMs + 2000, baseMs + 3000),
    interval("working", baseMs + 3000, baseMs + 4000),
  ];
  assert.deepEqual(laneUnblocks(ivs), [baseMs + 3000]);
});

test("should return no submits when intervals are empty, absent or unparseable", () => {
  assert.deepEqual(laneUnblocks([]), []);
  assert.deepEqual(laneUnblocks(null), []);
  assert.deepEqual(laneUnblocks([{ status: "working", start: "nope", end: "nope" }]), []);
});

test("should not charge recovery for the first arrival of the window", () => {
  assert.deepEqual(switchRecoveries([{ at: baseMs, until: baseMs + 600000, unblocks: [] }], 60000), []);
});

test("should charge the full recovery when no submit follows the switch", () => {
  const arrivals = [
    { at: baseMs, until: baseMs + 5000, unblocks: [] },
    { at: baseMs + 10000, until: baseMs + 600000, unblocks: [] },
  ];
  assert.deepEqual(switchRecoveries(arrivals, 60000), [[baseMs + 10000, baseMs + 70000]]);
});

test("should end recovery at the first submit when it comes before the recovery runs out", () => {
  const arrivals = [
    { at: baseMs, until: baseMs + 5000, unblocks: [] },
    { at: baseMs + 10000, until: baseMs + 600000, unblocks: [baseMs + 2000, baseMs + 25000, baseMs + 40000] },
  ];
  assert.deepEqual(switchRecoveries(arrivals, 60000), [[baseMs + 10000, baseMs + 25000]]);
});

test("should ignore a submit that lands after focus left the lane", () => {
  const arrivals = [
    { at: baseMs, until: baseMs + 5000, unblocks: [] },
    { at: baseMs + 10000, until: baseMs + 20000, unblocks: [baseMs + 30000] },
  ];
  assert.deepEqual(switchRecoveries(arrivals, 60000), [[baseMs + 10000, baseMs + 70000]]);
});

test("should charge nothing when the submit lands at the moment of arrival", () => {
  const arrivals = [
    { at: baseMs, until: baseMs + 5000, unblocks: [] },
    { at: baseMs + 10000, until: baseMs + 600000, unblocks: [baseMs + 10000] },
  ];
  assert.deepEqual(switchRecoveries(arrivals, 60000), []);
});

test("should order arrivals by time when they come from different lanes out of order", () => {
  const arrivals = [
    { at: baseMs + 10000, until: baseMs + 600000, unblocks: [] },
    { at: baseMs, until: baseMs + 5000, unblocks: [] },
  ];
  assert.deepEqual(switchRecoveries(arrivals, 60000), [[baseMs + 10000, baseMs + 70000]]);
});

test("should return no recoveries when arrivals are empty or absent", () => {
  assert.deepEqual(switchRecoveries([], 60000), []);
  assert.deepEqual(switchRecoveries(null, 60000), []);
});

test("presenceSplitMs marks the whole span away when the operator was never present", () => {
  assert.deepEqual(presenceSplitMs(baseMs, baseMs + 60000, []), [
    { s: baseMs, e: baseMs + 60000, away: true },
  ]);
});

test("presenceSplitMs yields one attended piece when presence covers the whole span", () => {
  assert.deepEqual(presenceSplitMs(baseMs, baseMs + 60000, [[baseMs - 1000, baseMs + 61000]]), [
    { s: baseMs, e: baseMs + 60000, away: false },
  ]);
});

test("presenceSplitMs tiles away/present/away around a mid-span presence window", () => {
  const present: Pair[] = [[baseMs + 20000, baseMs + 40000]];
  assert.deepEqual(presenceSplitMs(baseMs, baseMs + 60000, present), [
    { s: baseMs, e: baseMs + 20000, away: true },
    { s: baseMs + 20000, e: baseMs + 40000, away: false },
    { s: baseMs + 40000, e: baseMs + 60000, away: true },
  ]);
});

test("presenceSplitMs ignores presence outside the span and returns [] for an empty span", () => {
  assert.deepEqual(presenceSplitMs(baseMs, baseMs + 10000, [[baseMs - 5000, baseMs - 1000], [baseMs + 20000, baseMs + 30000]]), [
    { s: baseMs, e: baseMs + 10000, away: true },
  ]);
  assert.deepEqual(presenceSplitMs(baseMs, baseMs, [[baseMs - 1000, baseMs + 1000]]), []);
  assert.deepEqual(presenceSplitMs(NaN, baseMs, []), []);
});

test("awayIdleMs fails open to 0 without an activity stream (presentPairs null)", () => {
  const lane = { intervals: [interval("idle", baseMs, baseMs + 3600000)] };
  assert.equal(awayIdleMs(lane, null), 0);
  assert.equal(awayIdleMs(lane, undefined), 0);
});

test("awayIdleMs counts only the idle time the presence union does not cover", () => {
  const lane = {
    intervals: [
      interval("idle", baseMs, baseMs + 100000),
      interval("working", baseMs + 100000, baseMs + 160000),
    ],
  };
  const present: Pair[] = [[baseMs, baseMs + 10000], [baseMs + 90000, baseMs + 100000]];
  assert.equal(awayIdleMs(lane, present), 80000);
});

test("awayIdleMs writes off all idle time when the stream shows the operator never active", () => {
  const lane = { intervals: [interval("idle", baseMs, baseMs + 50000)] };
  assert.equal(awayIdleMs(lane, []), 50000);
});

test("awayIdleMs clips idle at the evidence bound so it subtracts cleanly from by_status", () => {
  const lane = {
    suspect: true,
    suspect_since: new Date(baseMs + 40000).toISOString(),
    intervals: [interval("idle", baseMs, baseMs + 100000)],
  };
  assert.equal(awayIdleMs(lane, []), 40000);
});

function laneSpan(id: string, fromMin: number, toMin: number): Lane {
  return { session_id: id, start: at(fromMin), end: at(toMin) };
}
const idsOf = (rows: Lane[][]) => rows.map((row) => row.map((l) => l.session_id));

test("packLanes packs two time-serializable sessions onto one row", () => {
  const rows = packLanes([laneSpan("A", 0, 10), laneSpan("B", 10, 20)]);
  assert.equal(rows.length, 1, "non-overlapping sessions share a row");
  assert.equal(rows[0].length, 2);
  assert.deepEqual(idsOf(rows), [["A", "B"]]);
});

test("packLanes splits two overlapping sessions onto separate rows", () => {
  const rows = packLanes([laneSpan("A", 0, 30), laneSpan("B", 10, 40)]);
  assert.equal(rows.length, 2, "overlap forces a second row");
});

test("packLanes packs a later session back onto row 1 (the Switchboard case)", () => {
  const rows = packLanes([laneSpan("A", 0, 20), laneSpan("B", 5, 60), laneSpan("C", 25, 45)]);
  assert.equal(rows.length, 2, "max simultaneous overlap is 2 -> 2 rows");
  assert.deepEqual(idsOf(rows), [["A", "C"], ["B"]]);
});

test("packLanes preserves start order within a row regardless of input order", () => {
  const rows = packLanes([laneSpan("C", 20, 30), laneSpan("A", 0, 5), laneSpan("B", 10, 15)]);
  assert.equal(rows.length, 1);
  assert.deepEqual(idsOf(rows), [["A", "B", "C"]], "row lanes sorted by start");
});

test("packLanes treats adjacency (nextStart === prevEnd) as packable", () => {
  const rows = packLanes([laneSpan("A", 0, 10), laneSpan("B", 10, 20), laneSpan("C", 20, 30)]);
  assert.deepEqual(idsOf(rows), [["A", "B", "C"]]);
});

test("packLanes puts each unparseable-bounds lane on its own row without crashing", () => {
  const rows = packLanes([{ session_id: "X", start: "nope", end: "nah" }, laneSpan("A", 0, 10)]);
  assert.equal(rows.length, 2);
  assert.deepEqual(idsOf(rows), [["A"], ["X"]]);
});

test("packLanes returns an empty list for no lanes", () => {
  assert.deepEqual(packLanes([]), []);
  assert.deepEqual(packLanes(null), []);
});

function ms(min: number): number { return baseMs + min * 60000; }

test("workIntervalsMs counts only 'working' intervals, not idle/permission/dormant", () => {
  const lanes = [{
    intervals: [
      interval("working", ms(0), ms(10)),
      interval("dormant", ms(10), ms(20)),
      interval("delegating", ms(20), ms(30)),
      interval("idle", ms(30), ms(40)),
      interval("permission", ms(40), ms(50)),
      interval("working", ms(50), ms(60)),
    ],
  }];
  const iv = workIntervalsMs(lanes);
  assert.deepEqual(iv, [[ms(0), ms(10)], [ms(50), ms(60)]], "only the two working runs survive");
});

test("workIntervalsMs adds each subagent span alongside the parent's working spans", () => {
  const lanes = [{
    intervals: [interval("working", ms(0), ms(10)), interval("dormant", ms(10), ms(30))],
    subagents: [
      { start: new Date(ms(10)).toISOString(), end: new Date(ms(25)).toISOString() },
      { start: new Date(ms(12)).toISOString(), end: new Date(ms(30)).toISOString() },
    ],
  }];
  const iv = workIntervalsMs(lanes);
  assert.equal(iv.length, 3, "one working span + two subagent spans");
  assert.deepEqual(iv[0], [ms(0), ms(10)]);
});

test("concurrencyProfile reports peak overlap and a step point per change", () => {
  const prof = concurrencyProfile([[ms(0), ms(30)], [ms(10), ms(40)], [ms(50), ms(60)]]);
  assert.equal(prof.maxN, 2, "A and B overlap -> peak 2");
  assert.deepEqual(
    prof.points.map((p) => [p.t, p.n]),
    [[ms(0), 1], [ms(10), 2], [ms(30), 1], [ms(40), 0], [ms(50), 1], [ms(60), 0]],
  );
});

test("concurrencyProfile: avgActive = ∫n dt ÷ active time (the force multiplier)", () => {
  const prof = concurrencyProfile([[ms(0), ms(10)], [ms(0), ms(10)]]);
  assert.equal(prof.activeMs, 10 * 60000);
  assert.equal(prof.integralMs, 20 * 60000);
  assert.equal(prof.avgActive, 2);
});

test("concurrencyProfile: avgActive counts only active time, ignoring the idle gap", () => {
  const prof = concurrencyProfile([[ms(0), ms(10)], [ms(30), ms(40)], [ms(30), ms(40)]]);
  assert.equal(prof.maxN, 2);
  assert.equal(prof.activeMs, 20 * 60000, "the 20-min gap is not active time");
  assert.equal(prof.avgActive, 1.5, "diluted only by active moments, not the gap");
});

test("concurrencyProfile handles no intervals: empty points, null average", () => {
  const prof = concurrencyProfile([]);
  assert.deepEqual(prof.points, []);
  assert.equal(prof.maxN, 0);
  assert.equal(prof.activeMs, 0);
  assert.equal(prof.avgActive, null);
});

test("workingSpans should mark a lane's last working interval open when nothing superseded it", () => {
  const lanes = [{ intervals: [interval("idle", ms(0), ms(5)), interval("working", ms(5), ms(20))] }];
  const spans = workingSpans(lanes);
  assert.equal(spans.length, 1);
  assert.equal(spans[0].open, true, "the lane has reported nothing after it");
});

test("workingSpans should mark a working interval closed once the lane reports a later status", () => {
  const lanes = [{ intervals: [interval("working", ms(0), ms(10)), interval("idle", ms(10), ms(20))] }];
  const spans = workingSpans(lanes);
  assert.equal(spans.length, 1);
  assert.equal(spans[0].open, false, "going idle is the agent landing, not a stale sample");
});

test("workingSpans should mark a subagent span open only when it runs to the lane's newest sample", () => {
  const lanes = [{
    intervals: [interval("delegating", ms(0), ms(20))],
    subagents: [
      { start: new Date(ms(0)).toISOString(), end: new Date(ms(12)).toISOString() },
      { start: new Date(ms(5)).toISOString(), end: new Date(ms(20)).toISOString() },
    ],
  }];
  const spans = workingSpans(lanes);
  assert.deepEqual(spans.map((x) => x.open), [false, true]);
});

test("alignLiveTail should extend every still-open span to the newest sample", () => {
  const now = ms(60);
  const spans = [
    { s: ms(0), e: now - 20000, open: true },
    { s: ms(10), e: now - 10000, open: true },
    { s: ms(20), e: now - 2000, open: true },
  ];
  const { intervals, tail } = alignLiveTail(spans, now, true);
  assert.deepEqual(tail, { t: now - 2000, n: 3 }, "all three are aloft at the newest sample");
  assert.deepEqual(intervals.map((iv) => iv[1]), [now - 2000, now - 2000, now - 2000]);
});

test("alignLiveTail should leave closed spans where they ended", () => {
  const now = ms(60);
  const spans = [
    { s: ms(0), e: ms(30), open: false },
    { s: ms(40), e: now - 3000, open: true },
  ];
  const { intervals, tail } = alignLiveTail(spans, now, true);
  assert.deepEqual(intervals[0], [ms(0), ms(30)], "a finished span is not resurrected");
  assert.equal(tail!.n, 1, "only the open stream counts as aloft");
});

test("alignLiveTail should return no tail for a historical window", () => {
  const now = ms(60);
  const spans = [{ s: ms(0), e: now - 3000, open: true }];
  const { intervals, tail } = alignLiveTail(spans, now, false);
  assert.equal(tail, null, "a closed day's drop to zero is real");
  assert.deepEqual(intervals, [[ms(0), now - 3000]], "spans pass through untouched");
});

test("alignLiveTail should return no tail when the feed has gone stale", () => {
  const now = ms(60);
  const spans = [{ s: ms(0), e: now - 10 * 60000, open: true }];
  assert.equal(alignLiveTail(spans, now, true).tail, null, "10-minute-old sample is not live");
});

test("alignLiveTail should return no tail when nothing is open", () => {
  const now = ms(60);
  const spans = [{ s: ms(0), e: now - 3000, open: false }];
  assert.equal(alignLiveTail(spans, now, true).tail, null);
  assert.equal(alignLiveTail([], now, true).tail, null);
});

test("alignLiveTail should count only the streams covering the newest sample", () => {
  const now = ms(60);
  const spans = [
    { s: ms(0), e: now - 5 * 60000, open: true },
    { s: ms(50), e: now - 1000, open: true },
  ];
  assert.deepEqual(alignLiveTail(spans, now, true).tail, { t: now - 1000, n: 1 });
});

test("concurrencyProfile merges simultaneous starts into one point at the shared instant", () => {
  const prof = concurrencyProfile([[ms(0), ms(10)], [ms(0), ms(20)], [ms(0), ms(30)]]);
  assert.equal(prof.maxN, 3);
  assert.equal(prof.points[0].t, ms(0));
  assert.equal(prof.points[0].n, 3, "coincident starts collapse to one +3 step");
});

function subagent(fromMs: number, toMs: number) {
  return { start: new Date(fromMs).toISOString(), end: new Date(toMs).toISOString() };
}
const MIN = 60000;

function totals(rows: ProjectHours[]) {
  return rows.map(({ project, ms, sessions }) => ({ project, ms, sessions }));
}

test("projectHoursMs groups by project_full, falling back to project then '(no project)'", () => {
  const lanes = [
    { project_full: "Switchboard", project: "sb", intervals: [interval("working", ms(0), ms(30))] },
    { project: "acme", intervals: [interval("working", ms(0), ms(20))] },
    { intervals: [interval("working", ms(0), ms(10))] },
  ];
  assert.deepEqual(totals(projectHoursMs(lanes)), [
    { project: "Switchboard", ms: 30 * MIN, sessions: 1 },
    { project: "acme", ms: 20 * MIN, sessions: 1 },
    { project: "(no project)", ms: 10 * MIN, sessions: 1 },
  ]);
});

test("projectHoursMs merges lanes that share a project and counts them as sessions", () => {
  const lanes = [
    { project_full: "Switchboard", intervals: [interval("working", ms(0), ms(30))] },
    { project_full: "Switchboard", intervals: [interval("working", ms(40), ms(50))] },
  ];
  assert.deepEqual(totals(projectHoursMs(lanes)), [
    { project: "Switchboard", ms: 40 * MIN, sessions: 2 },
  ]);
});

test("projectHoursMs adds subagent spans to the lane's project total", () => {
  const lanes = [{
    project: "sb",
    intervals: [interval("working", ms(0), ms(10)), interval("dormant", ms(10), ms(30))],
    subagents: [subagent(ms(10), ms(25)), subagent(ms(12), ms(20))],
  }];
  assert.deepEqual(totals(projectHoursMs(lanes)), [{ project: "sb", ms: 33 * MIN, sessions: 1 }]);
});

test("projectHoursMs counts only 'working' intervals, not idle/permission/dormant/suspended", () => {
  const lanes = [{
    project: "sb",
    intervals: [
      interval("working", ms(0), ms(10)),
      interval("idle", ms(10), ms(20)),
      interval("permission", ms(20), ms(30)),
      interval("dormant", ms(30), ms(40)),
      interval("suspended", ms(40), ms(50)),
      interval("working", ms(50), ms(55)),
    ],
  }];
  assert.deepEqual(totals(projectHoursMs(lanes)), [{ project: "sb", ms: 15 * MIN, sessions: 1 }]);
});

test("projectHoursMs sums overlapping work as agent-time rather than unioning it", () => {
  const lanes = [
    { project: "sb", intervals: [interval("working", ms(0), ms(10))] },
    { project: "sb", intervals: [interval("working", ms(0), ms(10))] },
  ];
  assert.deepEqual(totals(projectHoursMs(lanes)), [{ project: "sb", ms: 20 * MIN, sessions: 2 }]);
});

test("projectHoursMs sums overlapping spans within a single lane too", () => {
  const lanes = [{
    project: "sb",
    intervals: [interval("working", ms(0), ms(10)), interval("working", ms(5), ms(15))],
    subagents: [subagent(ms(0), ms(10))],
  }];
  assert.deepEqual(totals(projectHoursMs(lanes)), [{ project: "sb", ms: 30 * MIN, sessions: 1 }]);
});

test("projectHoursMs sorts by ms descending, breaking ties by project name ascending", () => {
  const lanes = [
    { project: "zeta", intervals: [interval("working", ms(0), ms(10))] },
    { project: "alpha", intervals: [interval("working", ms(0), ms(10))] },
    { project: "middle", intervals: [interval("working", ms(0), ms(50))] },
  ];
  assert.deepEqual(
    projectHoursMs(lanes).map((p) => p.project),
    ["middle", "alpha", "zeta"],
    "biggest first; the two equal totals fall back to name order",
  );
});

test("projectHoursMs drops projects whose lanes did no work at all", () => {
  const lanes = [
    { project: "sb", intervals: [interval("working", ms(0), ms(10))] },
    { project: "idle-only", intervals: [interval("idle", ms(0), ms(60))] },
    { project: "empty", intervals: [], subagents: [] },
  ];
  assert.deepEqual(totals(projectHoursMs(lanes)), [{ project: "sb", ms: 10 * MIN, sessions: 1 }]);
});

test("projectHoursMs counts only lanes that contributed time toward sessions", () => {
  const lanes = [
    { project: "sb", intervals: [interval("working", ms(0), ms(10))] },
    { project: "sb", intervals: [interval("idle", ms(0), ms(60))] },
    { project: "sb", intervals: [interval("working", ms(20), ms(25))] },
  ];
  assert.deepEqual(totals(projectHoursMs(lanes)), [{ project: "sb", ms: 15 * MIN, sessions: 2 }]);
});

test("projectHoursMs ignores unparseable timestamps and non-positive spans", () => {
  const lanes = [{
    project: "sb",
    intervals: [
      { status: "working", start: "nope", end: "nah" },
      interval("working", ms(10), ms(10)),
      interval("working", ms(30), ms(20)),
      interval("working", ms(0), ms(10)),
    ],
    subagents: [{ start: "nope", end: "nah" }, subagent(ms(40), ms(40))],
  }];
  assert.deepEqual(totals(projectHoursMs(lanes)), [{ project: "sb", ms: 10 * MIN, sessions: 1 }]);
});

test("projectHoursMs returns an empty list for no lanes", () => {
  assert.deepEqual(projectHoursMs([]), []);
  assert.deepEqual(projectHoursMs(null), []);
  assert.deepEqual(projectHoursMs(undefined), []);
});

test("projectHoursMs parts break the total down per session in lane-start order", () => {
  const lanes = [
    { project: "sb", start: at(20), names: [span("beta", 20, 30)], intervals: [interval("working", ms(20), ms(30))] },
    { project: "sb", start: at(0), names: [span("alpha", 0, 10)], intervals: [interval("working", ms(0), ms(10)), interval("working", ms(5), ms(10))] },
  ];
  assert.deepEqual(projectHoursMs(lanes), [{
    project: "sb", ms: 25 * MIN, sessions: 2, costUsd: null,
    parts: [
      { label: "alpha", ms: 15 * MIN, startMs: ms(0), costUsd: null, sessionId: null },
      { label: "beta", ms: 10 * MIN, startMs: ms(20), costUsd: null, sessionId: null },
    ],
  }]);
});

test("projectHoursMs part labels prefer the latest names[] slug, then the lead fallbacks", () => {
  const lanes = [
    { project: "sb", start: at(0), names: [span("old", 0, 5), span("new", 5, 10)], intervals: [interval("working", ms(0), ms(10))] },
    { project: "sb", start: at(20), intervals: [interval("working", ms(20), ms(30))] },
    { start: at(0), labels: [{ label: "Claude Code" }], intervals: [interval("working", ms(0), ms(10))] },
    { start: at(20), intervals: [interval("working", ms(20), ms(30))] },
  ];
  const rows = projectHoursMs(lanes);
  assert.deepEqual(
    rows.find((r) => r.project === "sb")!.parts.map((p) => p.label),
    ["new", "sb"],
    "renamed session shows its CURRENT slug; an unnamed one falls back to the lead label",
  );
  assert.deepEqual(
    rows.find((r) => r.project === "(no project)")!.parts.map((p) => p.label),
    ["Claude Code", "session"],
    "projectless lanes fall through to raw labels[], then the generic 'session'",
  );
});

test("projectHoursMs parts with unparseable lane starts sort last with null startMs", () => {
  const lanes = [
    { project: "sb", names: [span("undated", 0, 10)], intervals: [interval("working", ms(0), ms(10))] },
    { project: "sb", start: at(30), names: [span("dated", 30, 40)], intervals: [interval("working", ms(30), ms(40))] },
  ];
  assert.deepEqual(projectHoursMs(lanes)[0].parts, [
    { label: "dated", ms: 10 * MIN, startMs: ms(30), costUsd: null, sessionId: null },
    { label: "undated", ms: 10 * MIN, startMs: null, costUsd: null, sessionId: null },
  ]);
});

test("projectHoursMs sums cost over the lanes that contributed the time", () => {
  const lanes = [
    { project: "sb", start: at(0), cost: { api_equivalent_usd: 4.5, status: "estimated" }, intervals: [interval("working", ms(0), ms(10))] },
    { project: "sb", start: at(20), cost: { api_equivalent_usd: 1.25, status: "estimated" }, intervals: [interval("working", ms(20), ms(30))] },
  ];
  const row = projectHoursMs(lanes)[0];
  assert.equal(row.costUsd, 5.75);
  assert.deepEqual(row.parts.map((p) => p.costUsd), [4.5, 1.25]);
});

test("projectHoursMs uses canonical API-equivalent cost before the legacy alias", () => {
  const lanes = [{
    project: "sb", start: at(0), cost_usd: 99,
    cost: { api_equivalent_usd: 2.75, status: "estimated" },
    intervals: [interval("working", ms(0), ms(10))],
  }];
  assert.equal(projectHoursMs(lanes)[0].costUsd, 2.75);
});

test("projectHoursMs reports costUsd null when no contributing lane recorded a cost", () => {
  const lanes = [{ project: "sb", start: at(0), intervals: [interval("working", ms(0), ms(10))] }];
  assert.equal(projectHoursMs(lanes)[0].costUsd, null);
});

test("projectHoursMs cost counts only lanes that contributed work", () => {
  const lanes = [
    { project: "sb", start: at(0), cost: { api_equivalent_usd: 2, status: "estimated" }, intervals: [interval("working", ms(0), ms(10))] },
    { project: "sb", start: at(20), cost: { api_equivalent_usd: 99, status: "estimated" }, intervals: [interval("idle", ms(20), ms(30))] },
  ];
  const row = projectHoursMs(lanes)[0];
  assert.equal(row.costUsd, 2);
  assert.equal(row.parts.length, 1);
});

test("projectHoursMs keeps a suspect lane's full cost while clipping its time", () => {
  const lanes = [{
    project: "sb", start: at(0), cost: { api_equivalent_usd: 3, status: "estimated" },
    suspect: true, suspect_since: at(10),
    intervals: [interval("working", ms(0), ms(60))],
  }];
  const row = projectHoursMs(lanes)[0];
  assert.equal(row.ms, 10 * MIN, "time stops at the evidence bound");
  assert.equal(row.costUsd, 3, "spend does not");
});

test("projectHoursMs parts carry the bare session id for joining to summaries", () => {
  const lanes = [
    { project: "sb", start: at(0), provider: "claude", session_id: "claude:abc", intervals: [interval("working", ms(0), ms(10))] },
    { project: "sb", start: at(20), session_id: "plain-id", intervals: [interval("working", ms(20), ms(30))] },
  ];
  assert.deepEqual(projectHoursMs(lanes)[0].parts.map((p) => p.sessionId), ["abc", "plain-id"]);
});

let blockCursor = 0;
function block(minutes: number): Pair {
  const s = baseMs + blockCursor;
  blockCursor += minutes * MIN + 1;
  return [s, s + minutes * MIN];
}

test("freeBlockStats should return an empty distribution when there are no blocks", () => {
  const s = freeBlockStats([]);
  assert.equal(s.count, 0);
  assert.equal(s.totalMs, 0);
  assert.equal(s.medianMs, null);
  assert.equal(s.longestMs, null);
  assert.equal(s.deepFrac, null);
  assert.equal(s.maxBinCount, 0);
  assert.deepEqual(s.bins.map((b) => b.count), [0, 0, 0, 0, 0, 0], "the bins still exist, so a plot can draw an empty axis");
  assert.deepEqual(freeBlockStats(null).bins.length, 6);
});

test("freeBlockStats should tell identical free-time totals apart by their shape", () => {
  blockCursor = 0;
  const whole = freeBlockStats([block(60)]);
  blockCursor = 0;
  const shredded = freeBlockStats(Array.from({ length: 60 }, () => block(1)));
  assert.equal(whole.totalMs, shredded.totalMs, "same hour of free time");
  assert.equal(whole.deepFrac, 1);
  assert.equal(shredded.deepFrac, 0, "a minute at a time is an hour you could start nothing in");
  assert.equal(whole.count, 1);
  assert.equal(shredded.count, 60);
});

test("freeBlockStats should bucket each block by duration", () => {
  blockCursor = 0;
  const s = freeBlockStats([block(0.5), block(3), block(10), block(20), block(45), block(90)]);
  assert.deepEqual(s.bins.map((b) => b.count), [1, 1, 1, 1, 1, 1]);
  assert.deepEqual(s.bins.map((b) => b.label), ["<1m", "1–5m", "5–15m", "15–30m", "30–60m", "1h+"]);
  assert.equal(s.maxBinCount, 1);
});

test("freeBlockStats should place a block exactly on a bucket floor in the higher bucket", () => {
  blockCursor = 0;
  const s = freeBlockStats([block(1), block(5), block(15), block(30), block(60)]);
  assert.deepEqual(s.bins.map((b) => b.count), [0, 1, 1, 1, 1, 1], "each edge belongs to the bucket it opens");
});

test("freeBlockStats should return blocks longest-first, whatever order they arrived in", () => {
  blockCursor = 0;
  const s = freeBlockStats([block(3), block(45), block(0.5), block(20)]);
  assert.deepEqual(s.blocksMs.map((ms) => ms / MIN), [45, 20, 3, 0.5],
    "the rank plot draws left to right, so the model hands them over already ranked");
  assert.equal(s.blocksMs.length, s.count);
  assert.equal(s.blocksMs.reduce((a, b) => a + b, 0), s.totalMs, "the ranked list is the whole distribution, not a sample");
});

test("freeBlockStats should count blocks under 5m as fragments", () => {
  blockCursor = 0;
  const s = freeBlockStats([block(0.5), block(2), block(10), block(60)]);
  assert.equal(s.fragCount, 2, "the half-minute and the two-minute gaps");
  assert.equal(s.fragMs, 2.5 * MIN);
  assert.equal(FREE_BLOCK_FRAG_MS, 5 * MIN);
});

test("freeBlockStats should treat a block exactly on the 5m fragment ceiling as real free time", () => {
  blockCursor = 0;
  const s = freeBlockStats([block(5)]);
  assert.equal(s.fragCount, 0, "5m is the ceiling the fragments sit BELOW, matching the bucket edges");
  assert.equal(s.fragMs, 0);
});

test("freeBlockStats should report no fragments for a day that came back whole", () => {
  blockCursor = 0;
  const s = freeBlockStats([block(45), block(30)]);
  assert.equal(s.fragCount, 0);
  assert.equal(s.fragMs, 0);
  assert.equal(s.deepFrac, 1);
});

test("freeBlockStats should report the median rather than let one long block speak for the day", () => {
  blockCursor = 0;
  const s = freeBlockStats([block(1), block(1), block(1), block(1), block(180)]);
  assert.equal(s.medianMs, 1 * MIN, "the typical block is a minute");
  assert.equal(s.longestMs, 180 * MIN);
  assert.ok(s.meanMs! > 30 * MIN, "the mean is the figure that would have lied");
});

test("freeBlockStats should average the two middle blocks for an even count", () => {
  blockCursor = 0;
  const s = freeBlockStats([block(2), block(4), block(10), block(20)]);
  assert.equal(s.medianMs, 7 * MIN);
});

test("freeBlockStats should credit deep work only to blocks at or over the threshold", () => {
  blockCursor = 0;
  const s = freeBlockStats([block(14), block(15), block(60)]);
  assert.equal(FREE_BLOCK_DEEP_MS, 15 * MIN);
  assert.equal(s.deepCount, 2);
  assert.equal(s.deepMs, 75 * MIN);
  assert.equal(s.deepFrac, (75 * MIN) / (89 * MIN));
});

test("freeBlockStats should drop malformed and non-positive intervals", () => {
  const s = freeBlockStats([
    [baseMs, baseMs],
    [baseMs + 1000, baseMs],
    [NaN, baseMs + 1000],
    [baseMs, baseMs + 10 * MIN],
    null,
  ]);
  assert.equal(s.count, 1);
  assert.equal(s.totalMs, 10 * MIN);
});

function lens(...minutes: number[]) {
  const s = freeBucketStats(minutes.map((m) => m * MIN));
  const by: Record<string, FreeBucketStat> = {};
  for (const b of s.buckets) by[b.label] = b;
  return { s, by };
}

test("freeBucketStats should split the blocks into the four buckets, longest first", () => {
  const { s } = lens(90, 30, 10, 2);
  assert.deepEqual(s.buckets.map((b) => b.label), ["1h+", "15m–1h", "5–15m", "<5m"],
    "the legend reads left to right in the same order the ranked plot draws");
  assert.deepEqual(s.buckets.map((b) => b.count), [1, 1, 1, 1]);
  assert.equal(s.totalMs, 132 * MIN);
});

test("freeBucketStats should report each bucket's share of all block time", () => {
  const { by, s } = lens(60, 20, 10, 10);
  assert.equal(s.totalMs, 100 * MIN);
  assert.deepEqual(s.buckets.map((b) => b.frac), [0.6, 0.2, 0.2, 0]);
  assert.equal(by["5–15m"].ms, 20 * MIN, "two ten-minute blocks, not one twenty");
  assert.equal(by["5–15m"].count, 2);
});

test("freeBucketStats should place a block exactly on an edge in the longer bucket", () => {
  const { s } = lens(60, 15, 5);
  assert.deepEqual(s.buckets.map((b) => b.count), [1, 1, 1, 0],
    "each edge opens its bucket, matching freeBlockStats' bins");
});

test("freeBucketStats should agree with the deep and fragment lines the card brackets", () => {
  const mins = [90, 20, 16, 9, 3, 1];
  const { s } = lens(...mins);
  const blocks = freeBlockStats(mins.map((m) => [baseMs, baseMs + m * MIN]));
  const usableMs = s.buckets[0].ms + s.buckets[1].ms;
  assert.equal(usableMs, blocks.deepMs);
  assert.equal(s.buckets[0].count + s.buckets[1].count, blocks.deepCount);
  assert.equal(s.buckets[3].ms, blocks.fragMs);
  assert.equal(s.buckets[3].count, blocks.fragCount);
  assert.equal(FREE_BUCKETS[1].minMs, FREE_BLOCK_DEEP_MS);
  assert.equal(FREE_BUCKETS[2].minMs, FREE_BLOCK_FRAG_MS);
});

test("freeBucketStats should hand each bucket its own blocks, longest first", () => {
  const { by } = lens(7, 40, 6, 25, 12);
  assert.deepEqual(by["15m–1h"].blocksMs.map((ms) => ms / MIN), [40, 25]);
  assert.deepEqual(by["5–15m"].blocksMs.map((ms) => ms / MIN), [12, 7, 6],
    "the renderer draws a bucket's bars without re-sorting them");
  assert.equal(by["1h+"].blocksMs.length, 0);
});

test("freeBucketStats should return empty buckets rather than nothing for a day with no blocks", () => {
  const s = freeBucketStats([]);
  assert.equal(s.totalMs, 0);
  assert.deepEqual(s.buckets.map((b) => b.count), [0, 0, 0, 0], "the legend still has four cells to draw");
  assert.deepEqual(s.buckets.map((b) => b.frac), [null, null, null, null], "no share, rather than a fabricated 0%");
  assert.equal(freeBucketStats(null).buckets.length, 4);
});

test("freeBucketStats should drop non-positive and malformed lengths", () => {
  const s = freeBucketStats([0, -5 * MIN, NaN, null, undefined, 30 * MIN]);
  assert.equal(s.totalMs, 30 * MIN);
  assert.deepEqual(s.buckets.map((b) => b.count), [0, 1, 0, 0]);
});

test("rawSessionId should strip the lane's own provider namespace in the merged view", () => {
  const lane = { provider: "claude", session_id: "claude:abc-123" };
  assert.equal(rawSessionId(lane), "abc-123");
});

test("rawSessionId should pass a single-provider id through unchanged", () => {
  assert.equal(rawSessionId({ session_id: "abc-123" }), "abc-123");
});

test("rawSessionId should not strip a foreign or coincidental prefix", () => {
  assert.equal(rawSessionId({ provider: "harbor", session_id: "claude:abc" }), "claude:abc");
});

test("rawSessionId should return null when the lane has no session id", () => {
  assert.equal(rawSessionId({ pid: 42 }), null);
  assert.equal(rawSessionId(null), null);
});

test("laneProvider should distinguish Codex from Claude inside one switchboard source", () => {
  assert.equal(laneProvider({ agent: "claude" }), "claude");
  assert.equal(laneProvider({ agent: "codex" }), "codex");
  assert.equal(laneProvider({ provider: "claude", agent: "codex" }), "codex",
    "legacy merged configs called the whole switchboard source claude");
  assert.equal(laneProvider({ provider: "harbor", agent: "opus" }), "harbor");
});

test("providerLabel should identify the agent client without assuming its execution provider", () => {
  assert.equal(providerLabel("codex"), "Codex");
  assert.equal(providerLabel("claude"), "Claude");
  assert.equal(providerLabel("harbor"), "Harbor");
  assert.equal(providerLabel("pi"), "Pi");
});

test("billingProviderLabel should identify client and execution provider separately", () => {
  assert.equal(billingProviderLabel({ agent: "codex", execution_provider: "openai" }), "Codex via OpenAI");
  assert.equal(billingProviderLabel({ agent: "claude", execution_provider: "aws-bedrock" }), "Claude via Amazon Bedrock");
  assert.equal(billingProviderLabel({ agent: "codex" }), "Codex");
  assert.equal(billingProviderLabel({ agent: "pi", gateway: "openrouter", execution_provider: "" }), "Pi via OpenRouter");
  assert.equal(billingProviderLabel({ agent: "codex", pricing_groups: [
    { identity: { execution_provider: "openai" } },
  ] }), "Codex via OpenAI");
  assert.equal(billingProviderLabel({ agent: "codex", pricing_groups: [
    { identity: { execution_provider: "openai" } },
    { identity: { execution_provider: "azure-openai" } },
  ] }), "Codex via multiple providers");
});

test("routeCosts preserves mixed session routes and unknown amounts", () => {
  assert.deepEqual(routeCosts([{ agent: "claude", pricing_groups: [
    { identity: { billing_route: "subscription" }, cost: { api_equivalent_usd: 2, status: "included" } },
    { identity: { billing_route: "api" }, cost: { api_equivalent_usd: 3, estimated_billed_usd: 3, status: "estimated" } },
  ] }, { agent: "pi", billing_route: "gateway", cost: { status: "unknown" } }]), [
    { route: "api", sessions: 1, apiEquivalentUsd: 3, estimatedBilledUsd: 3 },
    { route: "gateway", sessions: 1, apiEquivalentUsd: null, estimatedBilledUsd: null },
    { route: "subscription", sessions: 1, apiEquivalentUsd: 2, estimatedBilledUsd: null },
  ]);
});

test("billingMismatches warns only on a detected route that differs from the declaration", () => {
  assert.deepEqual(billingMismatches([
    { agent: "claude", session_id: "a", billing_route: "api" },
    { agent: "claude", session_id: "b", billing_route: "subscription" },
    { agent: "claude", session_id: "c" },
  ], { claude: { expected_route: "subscription" } }), [
    { client: "claude", sessionId: "a", expected: "subscription", detected: "api" },
  ]);
});

test("normalizedCost should preserve canonical billing concepts and explicit zero", () => {
  assert.deepEqual(normalizedCost({ cost: {
    api_equivalent_usd: 1.25,
    vendor_estimated_usd: 1.1,
    estimated_billed_usd: 0,
    plan_credits: 42,
    status: "included",
    coverage: 1,
    pricing_source: "https://example.test/prices",
  }}), {
    apiEquivalentUsd: 1.25,
    vendorEstimatedUsd: 1.1,
    planCredits: 42,
    estimatedBilledUsd: 0,
    status: "included",
    coverage: 1,
    priceKind: null,
    pricingProvider: null,
    pricingRetrievedAt: null,
    pricingAsOf: null,
    pricingVersion: null,
    pricingVersions: [],
    pricingSources: ["https://example.test/prices"],
    mixedPricingVersions: false,
    vendorStatus: null,
    vendorScope: null,
    pricedTokens: 0,
    unpricedUsageEvents: 0,
    unpricedTokens: 0,
    pricedToolUnits: 0,
    unpricedToolUnits: 0,
    unpricedReasons: [],
  });
});

test("normalizedCost should expose a provider-native cumulative estimate without treating it as API cost", () => {
  const cost = normalizedCost({
    cost: { api_equivalent_usd: 2, status: "estimated", pricing_versions: ["a", "b"] },
    vendor_usage: {
      scope: "latest_cumulative_thread_snapshot",
      cost: { vendor_estimated_usd: 1.5, plan_credits: 10, status: "stale" },
    },
  });
  assert.equal(cost.apiEquivalentUsd, 2);
  assert.equal(cost.vendorEstimatedUsd, 1.5);
  assert.equal(cost.planCredits, 10);
  assert.equal(cost.vendorStatus, "stale");
  assert.equal(cost.vendorScope, "latest_cumulative_thread_snapshot");
  assert.deepEqual(cost.pricingVersions, ["a", "b"]);
});

test("normalizedCost should accept canonical pricing provenance and coverage fields", () => {
  const cost = normalizedCost({ cost: {
    api_equivalent_usd: 2,
    status: "partial",
    coverage: 0.8,
    pricing_provider: "openai",
    pricing_kind: "spot_estimate",
    pricing_effective_at: "2026-08-25T00:00:00Z",
    pricing_retrieved_at: "2026-08-25T12:00:00Z",
    pricing_version: "sha256:abc",
    mixed_pricing_versions: true,
    priced_tokens: 80,
    unpriced_tokens: 20,
    priced_tool_units: 2,
    unpriced_tool_units: 1,
    unpriced_events: 1,
    unpriced_reasons: ["model is unknown"],
  }});
  assert.equal(cost.pricingProvider, "openai");
  assert.equal(cost.priceKind, "spot_estimate");
  assert.equal(cost.pricingAsOf, "2026-08-25T00:00:00Z");
  assert.equal(cost.mixedPricingVersions, true);
  assert.equal(cost.pricedTokens, 80);
  assert.equal(cost.unpricedTokens, 20);
  assert.equal(cost.pricedToolUnits, 2);
  assert.equal(cost.unpricedToolUnits, 1);
  assert.equal(cost.unpricedUsageEvents, 1);
  assert.deepEqual(cost.unpricedReasons, ["model is unknown"]);
});

test("normalizedCost should ignore legacy estimates and preserve structured zero", () => {
  assert.equal(apiEquivalentCost({}), null);
  assert.equal(normalizedCost({}).status, "unknown");
  const legacyTotal = { cost_usd: 0 };
  assert.equal(apiEquivalentCost(legacyTotal as CostedRecord), null);
  assert.equal(normalizedCost(legacyTotal as CostedRecord).status, "unknown");
  assert.equal(apiEquivalentCost({ cost: { api_equivalent_usd: 99, status: "partial", legacy: true } }), null);
  assert.equal(normalizedCost({ cost: { api_equivalent_usd: 99, status: "partial", legacy: true } }).status, "unknown");
  assert.equal(apiEquivalentCost({
    cost: { api_equivalent_usd: 99, status: "partial", legacy: true },
    cost_estimate: { api_equivalent_usd: 2, status: "estimated" },
  }), 2);
  const legacyVendor = normalizedCost({ vendor_usage: { scope: "legacy", cost: {
    vendor_estimated_usd: 99, status: "partial", legacy: true,
  } } });
  assert.equal(legacyVendor.vendorEstimatedUsd, null);
  assert.equal(legacyVendor.vendorStatus, null);
  assert.equal(apiEquivalentCost({ cost: { api_equivalent_usd: 0, status: "estimated" } }), 0);
  assert.equal(normalizedCost({ cost: { status: "unknown" } }).apiEquivalentUsd, null);
});

test("costCoveragePercent should round, clamp, and preserve unknown coverage", () => {
  assert.equal(costCoveragePercent({ coverage: 0.834 }), 83);
  assert.equal(costCoveragePercent({ coverage: 1 }), 100);
  assert.equal(costCoveragePercent({ coverage: -0.2 }), 0);
  assert.equal(costCoveragePercent({ coverage: 1.4 }), 100);
  assert.equal(costCoveragePercent({ coverage: null }), null);
  assert.equal(costCoveragePercent(null), null);
});

test("adaptProviderTimeline should project nested Codex threads without duplicating Claude subagents", () => {
  const claude = {
    session_id: "claude:c-root", provider: "claude", agent: "claude", pid: 1,
    start: at(0), end: at(10),
    intervals: [
      { status: "working", start: at(0), end: at(5) },
      { status: "dormant", start: at(5), end: at(7), subagents: 1 },
      { status: "working", start: at(7), end: at(10) },
    ],
    subagents: [{ agent_type: "Explore", tool_use_id: "legacy", start: at(5), end: at(7) }],
  };
  const codex = {
    session_id: "claude:x-root", provider: "claude", agent: "codex", pid: 2,
    start: at(0), end: at(10),
    intervals: [{ status: "working", start: at(0), end: at(10) }],
  };
  const input: any = {
    lanes: [claude, codex],
    summary: { by_status: { working: 18 * 60e9, dormant: 2 * 60e9 }, attention_union: 10 * 60e9, attention_per_session: 20 * 60e9, attention_fanout: 20 * 60e9 },
    totals: { subagents: 1 },
    agent_timeline: {
      roots: [{
        session_id: "claude:x-root", provider: "codex", pid: 2,
        nodes: [
          {
            thread_id: "child-a", parent_thread_id: "x-root", nickname: "Atlas", role: "explorer", depth: 1,
            runtime: "idle", attention_state: "none", lifecycle: "completed",
            activity: [{ start: at(2), end: at(8) }],
            attention: [{ reason: "approval", start: at(3), end: at(4) }],
          },
          {
            thread_id: "child-b", parent_thread_id: "child-a", role: "reviewer", depth: 2,
            runtime: "idle", attention_state: "none", lifecycle: "completed",
            activity: [{ start: at(4), end: at(6) }],
          },
        ],
      }],
      summary: {},
    },
  };

  const got = adaptProviderTimeline(input);
  assert.notEqual(got, input, "the wire payload remains untouched");
  assert.equal(got.lanes[0].subagents.length, 1, "Claude keeps only its native legacy projection");
  assert.equal(got.lanes[1].subagents.length, 2, "Codex receives one bar per canonical child activity span");
  assert.deepEqual(got.lanes[1].subagents.map((child: Subagent) => child.tool_use_id), ["child-a", "child-b"]);
  assert.equal(got.lanes[1].subagents[0].agent_type, "Atlas");
  assert.equal(got.lanes[1].subagents[1].agent_type, "reviewer");
  assert.equal(got.lanes[1].subagents[1].depth, 2, "nested graph depth reaches the sub-bar record");
  assert.equal(got.lanes[1].subagents[0].attention[0].reason, "approval");
  assert.deepEqual(got.lanes.map((lane: Lane) => lane.data_provider), ["claude", "codex"],
    "mixed roots get provider accents even though their adapter namespace is shared");

  assert.deepEqual(got.lanes[1].intervals, codex.intervals,
    "an active child does not imply the Codex root stopped working");
  assert.strictEqual(got.summary, input.summary,
    "canonical graph evidence stays additive instead of silently rewriting the legacy summary");
  assert.strictEqual(got.totals, input.totals,
    "canonical nodes are not reclassified as legacy Task launches");
  const profile = concurrencyProfile(workIntervalsMs(got.lanes));
  assert.equal(profile.maxN, 4, "nested Codex children are visible as separate agents aloft");
  assert.equal(profile.integralMs, 27 * MIN,
    "Codex root and child work stay separate when they overlap; child-a's minute on approval is not work");
  assert.deepEqual(graphAwareAttention(got.summary, got.lanes), {
    attention_union: 10 * 60e9,
    attention_per_session: 20 * 60e9,
    attention_fanout: 27 * 60e9,
  }, "graph-aware headline accounting is derived without mutating the wire summary");
});

test("adaptProviderTimeline should degrade without changing accounting when canonical child history is absent", () => {
  const input: any = {
    lanes: [{ session_id: "x", agent: "codex", intervals: [] }],
    summary: { attention_fanout: 7 }, totals: { subagents: 0 },
  };
  const got = adaptProviderTimeline(input);
  assert.deepEqual(got.summary, input.summary);
  assert.deepEqual(got.totals, input.totals);
  assert.equal(got.lanes[0].data_provider, "codex",
    "a Codex-only live feed still opts into the provider label and accent");
  assert.deepEqual(providerLegend(got.lanes), [{
    provider: "codex", label: "Codex", count: 1,
  }], "the rendered provider key remains visible for one online Codex session");
  assert.deepEqual(got.lanes[0].subagents, undefined);
  assert.deepEqual(graphAwareAttention(input.summary, got.lanes), {
    attention_union: 0,
    attention_per_session: 0,
    attention_fanout: 7,
  }, "old and activity-free payloads keep the producer's established figures");
});

test("adaptProviderTimeline should keep a lone Claude feed visually untagged", () => {
  const input: any = { lanes: [{ session_id: "c", agent: "claude", intervals: [] }] };
  const got = adaptProviderTimeline(input);
  assert.equal(got.lanes[0].data_provider, undefined);
  assert.deepEqual(providerLegend(got.lanes), []);
});

test("adaptProviderTimeline should preserve stop-and-restart spans for one exact Codex child", () => {
  const input: any = {
    lanes: [{
      session_id: "root", agent: "codex", pid: 7,
      intervals: [{ status: "working", start: at(0), end: at(20) }],
    }],
    summary: { attention_union: 20 * MIN * 1e6, attention_per_session: 20 * MIN * 1e6, attention_fanout: 20 * MIN * 1e6 },
    agent_timeline: { roots: [{
      session_id: "root", pid: 7, provider: "codex",
      nodes: [{
        thread_id: "child", parent_thread_id: "root", nickname: "Atlas", depth: 1,
        runtime: "idle", attention_state: "none", lifecycle: "completed",
        activity: [
          { start: at(2), end: at(12) },
          { start: at(14), end: at(18) },
        ],
      }],
    }], summary: { agent_activity: 14 * MIN * 1e6 } },
  };

  const got = adaptProviderTimeline(input);
  assert.deepEqual(got.lanes[0].subagents.map((span: Subagent) => [span.tool_use_id, span.start, span.end]), [
    ["child", at(2), at(12)],
    ["child", at(14), at(18)],
  ], "one child identity may contribute several disjoint activity intervals");
  assert.equal(concurrencyProfile(workIntervalsMs(got.lanes)).integralMs, 34 * MIN,
    "the root and both exact child intervals contribute to fanout");
});

test("adaptProviderTimeline should not infer fanout from topology-only Codex children", () => {
  const input: any = {
    lanes: [{ session_id: "root", agent: "codex", pid: 7, intervals: [] }],
    summary: { attention_fanout: 11 },
    agent_timeline: { roots: [{
      session_id: "root", pid: 7, provider: "codex",
      nodes: [{
        thread_id: "child", parent_thread_id: "root", depth: 1,
        runtime: "not_loaded", attention_state: "none", lifecycle: "unknown",
      }],
    }], summary: {} },
  };

  const got = adaptProviderTimeline(input);
  assert.equal(got.lanes[0].subagents, undefined,
    "structural presence without positive lifecycle evidence is not activity");
  assert.equal(graphAwareAttention(got.summary, got.lanes).attention_fanout, 11,
    "a topology-only node does not opt the headline into inferred accounting");
});

function ghostLane(): Lane {
  return {
    session_id: "ghost",
    start: at(0),
    end: at(360),
    intervals: [{ status: "working", start: at(0), end: at(360) }],
    suspect: true,
    suspect_reason: "unclosed lane stretched to now: silent 5h0m0s >= 4h0m0s cap",
    suspect_since: at(60),
  };
}

test("laneActiveMs should stop at the evidence bound when the lane is suspect", () => {
  assert.equal(laneActiveMs(ghostLane()), 60 * MIN);
});

test("laneActiveMs should count the whole lane when it is not flagged", () => {
  const lane = ghostLane();
  lane.suspect = false;
  assert.equal(laneActiveMs(lane), 360 * MIN);
});

test("laneActiveMs should count the whole lane when suspect_since is unusable", () => {
  const lane = ghostLane();
  lane.suspect_since = "not-a-timestamp";
  assert.equal(laneActiveMs(lane), 360 * MIN);
  const missing = ghostLane();
  delete missing.suspect_since;
  assert.equal(laneActiveMs(missing), 360 * MIN);
});

test("laneActiveMs should drop intervals that start inside the synthesized tail", () => {
  const lane = ghostLane();
  lane.intervals = [
    { status: "working", start: at(0), end: at(30) },
    { status: "idle", start: at(30), end: at(90) },
    { status: "working", start: at(90), end: at(360) },
  ];
  assert.equal(laneActiveMs(lane), 60 * MIN);
});

test("suspectSinceMs should return null for a lane the producer did not flag", () => {
  assert.equal(suspectSinceMs({ intervals: [] }), null);
  assert.equal(suspectSinceMs(null), null);
});

test("suspectTailMs should span from the last evidence to the lane end", () => {
  assert.deepEqual(suspectTailMs(ghostLane()), [baseMs + 60 * MIN, baseMs + 360 * MIN]);
});

test("suspectTailMs should return null when there is no tail to draw", () => {
  const lane = ghostLane();
  lane.end = lane.suspect_since;
  assert.equal(suspectTailMs(lane), null);
  assert.equal(suspectTailMs({ start: at(0), end: at(10) }), null);
});

test("clipSpanMs should drop a span that starts exactly at the cut", () => {
  assert.equal(clipSpanMs(ms(60), ms(90), ms(60)), null);
});

test("clipSpanMs should keep a span that ends exactly at the cut in full", () => {
  assert.deepEqual(clipSpanMs(ms(30), ms(60), ms(60)), [ms(30), ms(60)]);
});

test("clipSpanMs should drop a zero-length span at the cut", () => {
  assert.equal(clipSpanMs(ms(60), ms(60), ms(60)), null);
});

test("clipSpanMs should drop an inverted span whether or not a cut applies", () => {
  assert.equal(clipSpanMs(ms(60), ms(30), null), null);
  assert.equal(clipSpanMs(ms(60), ms(30), ms(90)), null);
  assert.equal(clipSpanMs(ms(60), ms(30), ms(45)), null);
});

test("clipSpanMs should trim a straddling span and pass a trusted one through", () => {
  assert.deepEqual(clipSpanMs(ms(30), ms(90), ms(60)), [ms(30), ms(60)]);
  assert.deepEqual(clipSpanMs(ms(0), ms(30), null), [ms(0), ms(30)]);
});

test("clipSpanMs should drop a span with an unparseable endpoint", () => {
  assert.equal(clipSpanMs(NaN, ms(30), null), null);
  assert.equal(clipSpanMs(ms(0), NaN, ms(60)), null);
});

function ghostLaneWithPhantom() {
  const lane = ghostLane();
  lane.project = "alpha";
  lane.subagents = [{ agent_type: "Explore", start: at(60), end: at(360), suspect: true }];
  return lane;
}

test("workIntervalsMs should hold a suspect lane's working interval to the evidence bound", () => {
  assert.deepEqual(workIntervalsMs([ghostLane()]), [[ms(0), ms(60)]]);
});

test("workIntervalsMs should not credit a phantom subagent span at all", () => {
  assert.deepEqual(workIntervalsMs([ghostLaneWithPhantom()]), [[ms(0), ms(60)]]);
});

test("workIntervalsMs should trim a non-phantom subagent span at the evidence bound", () => {
  const lane = ghostLane();
  lane.subagents = [{ start: at(30), end: at(120) }];
  assert.deepEqual(workIntervalsMs([lane]), [[ms(0), ms(60)], [ms(30), ms(60)]]);
});

test("workIntervalsMs should count an unflagged lane's spans in full", () => {
  const lane = ghostLaneWithPhantom();
  lane.suspect = false;
  lane.subagents![0].suspect = false;
  assert.deepEqual(workIntervalsMs([lane]), [[ms(0), ms(360)], [ms(60), ms(360)]]);
});

test("the aloft chart should agree with the producer's union on a ghost lane", () => {
  const prof = concurrencyProfile(workIntervalsMs([ghostLaneWithPhantom()]));
  assert.equal(prof.activeMs, 60 * MIN, "active time matches attention_union");
  assert.equal(prof.maxN, 1, "only one agent was ever evidenced");
  assert.equal(prof.integralMs, 60 * MIN, "no phantom agent-minutes");
  assert.equal(laneActiveMs(ghostLaneWithPhantom()), prof.activeMs);
});

test("projectHoursMs should credit a suspect lane only its evidenced fanout", () => {
  const rows = projectHoursMs([ghostLaneWithPhantom()]);
  assert.equal(rows.length, 1);
  assert.equal(rows[0].project, "alpha");
  assert.equal(rows[0].ms, 60 * MIN);
  assert.equal(rows[0].parts[0].ms, 60 * MIN, "the session's stacked part is clipped too");
});

test("projectHoursMs should drop a lane whose evidenced work is entirely phantom", () => {
  const lane = ghostLaneWithPhantom();
  lane.intervals = [{ status: "working", start: at(60), end: at(360) }];
  assert.deepEqual(projectHoursMs([lane]), []);
});

test("projectHoursMs should count an unflagged lane's spans in full", () => {
  const lane = ghostLaneWithPhantom();
  lane.suspect = false;
  lane.subagents![0].suspect = false;
  assert.equal(projectHoursMs([lane])[0].ms, 360 * MIN + 300 * MIN);
});

test("summaryBodyHTML should list the tasks above the prose when the summary has tasks", () => {
  const html = summaryBodyHTML({
    description: "Did three jobs",
    tasks: ["Fixed the lookup", "Added the endpoint"],
    summary: "A mixed session that landed on main.",
  });
  assert.match(html, /<ul class="po-tasks">/, "tasks render as a bullet list");
  assert.match(html, /<li>Fixed the lookup<\/li><li>Added the endpoint<\/li>/, "one li per task, in order");
  assert.ok(
    html.indexOf('class="po-tasks"') < html.indexOf('class="po-summary"'),
    "the bullets sit above the framing prose",
  );
});

test("summaryBodyHTML should render prose alone when the summary has no tasks", () => {
  for (const sum of [
    { description: "d", summary: "One continuous task." },
    { description: "d", tasks: [], summary: "One continuous task." },
    { description: "d", tasks: ["   ", ""], summary: "One continuous task." },
  ]) {
    const html = summaryBodyHTML(sum);
    assert.doesNotMatch(html, /po-tasks/, "no empty bullet list");
    assert.equal(html, `<div class="po-summary">One continuous task.</div>`);
  }
});

test("summaryBodyHTML should escape markup when a task or the prose contains HTML", () => {
  const html = summaryBodyHTML({
    tasks: ["<img src=x onerror=alert(1)> & \"quoted\""],
    summary: "<script>alert(2)</script>",
  });
  assert.doesNotMatch(html, /<img|<script/, "no raw markup survives into the card");
  assert.match(html, /&lt;img src=x onerror=alert\(1\)&gt; &amp; &quot;quoted&quot;/);
  assert.match(html, /&lt;script&gt;alert\(2\)&lt;\/script&gt;/);
});

test("summaryBodyHTML should render nothing when there is no summary record", () => {
  assert.equal(summaryBodyHTML(null), "");
  assert.equal(summaryBodyHTML({ description: "d" }), "");
});

test("summaryTasks should trim entries and drop empties when the model pads the list", () => {
  assert.deepEqual(summaryTasks({ tasks: ["  Fixed it  ", "", "   ", null, "Shipped it"] }),
    ["Fixed it", "Shipped it"]);
  assert.deepEqual(summaryTasks(null), []);
});

test("summaryTasks should yield no tasks when the field is not an array", () => {
  for (const tasks of ["a\nb", 42, true, { 1: "Fixed it" }]) {
    assert.deepEqual(summaryTasks({ description: "d", tasks }), []);
  }
  assert.equal(summaryBodyHTML({ tasks: "a\nb", summary: "Prose." }),
    `<div class="po-summary">Prose.</div>`);
  assert.equal(summaryHintText({ tasks: "a\nb", summary: "Prose." }),
    "click for the session summary");
});

test("summaryHintText should advertise the step count when the session had several tasks", () => {
  assert.equal(
    summaryHintText({ tasks: ["a", "b", "c", "d", "e"], summary: "s" }),
    "click for 5 steps",
  );
});

test("summaryHintText should keep the plain hint when there are no tasks to count", () => {
  assert.equal(summaryHintText({ summary: "s" }), "click for the session summary");
  assert.equal(summaryHintText({ tasks: ["only one"], summary: "s" }), "click for the session summary");
});

test("summaryHintText should advertise the summary when a lone task is all the digest holds", () => {
  const sum = { description: "d", tasks: ["Fixed the lookup"] };
  assert.equal(summaryHintText(sum), "click for the session summary");
  assert.notEqual(summaryBodyHTML(sum), "", "the card does render that bullet");
});

test("summaryHintText should still promise details when the digest has nothing", () => {
  for (const sum of [
    null, {}, { name: "amber-kite" }, { description: "d" },
    { description: "d", tasks: [] }, { description: "d", tasks: ["  "] },
  ]) {
    assert.equal(summaryHintText(sum), "click for details", `for ${JSON.stringify(sum)}`);
    assert.equal(summaryBodyHTML(sum), "", "and the digest contributes no body");
  }
});

test("summaryHintText should sharpen the promise exactly as far as the digest allows", () => {
  const cases = [
    [{ description: "d", tasks: ["a", "b"] }, "click for 2 steps"],
    [{ description: "", tasks: ["a", "b"], summary: "Prose." }, "click for 2 steps"],
    [{ description: "d", summary: "Prose." }, "click for the session summary"],
    [{ tasks: ["only one"] }, "click for the session summary"],
    [{ description: "d", tasks: "a\nb", summary: "Prose." }, "click for the session summary"],
    [{ name: "amber-kite", description: "Reworked the gate" }, "click for details"],
  ];
  for (const [sum, want] of cases) {
    assert.equal(summaryHintText(sum as SummaryLike), want, `for ${JSON.stringify(sum)}`);
  }
});

function tokensFixture(overrides?: object): any {
  return Object.assign({
    main: {
      responses: 236, inputFresh: 646, cacheCreation: 259595, cacheCreation1h: 259595,
      cacheRead: 34532761, output: 104821, peakTurnInput: 236518,
    },
    byModel: {
      "claude-opus-5": {
        responses: 236, inputFresh: 646, cacheCreation: 259595,
        cacheRead: 34532761, output: 104821, peakTurnInput: 236518,
      },
    },
  }, overrides);
}

test("fmtTokens should scale a count to the unit a reader can hold", () => {
  assert.equal(fmtTokens(2), "2");
  assert.equal(fmtTokens(999), "999");
  assert.equal(fmtTokens(1000), "1k");
  assert.equal(fmtTokens(9500), "9.5k");
  assert.equal(fmtTokens(104821), "105k");
  assert.equal(fmtTokens(34532761), "35M");
  assert.equal(fmtTokens(2400000000), "2.4B");
  assert.equal(fmtTokens(undefined), "—", "an absent count must not render as 0");
});

test("shortModel should drop the constant prefix and the dated suffix", () => {
  assert.equal(shortModel("claude-opus-5"), "opus-5");
  assert.equal(shortModel("claude-haiku-4-5-20251001"), "haiku-4-5");
  assert.equal(shortModel(""), "");
});

test("tokenBilled should sum all three input components, not input_tokens alone", () => {
  const main = tokensFixture().main;
  assert.equal(tokenBilled(main), 646 + 259595 + 34532761);
  assert.notEqual(tokenBilled(main), main.inputFresh);
  assert.equal(tokenBilled(null), 0);
});

test("tokenTotals should fold delegated spend into the headline while keeping the split", () => {
  const t = tokenTotals(tokensFixture({
    sidechain: {
      responses: 55, inputFresh: 101, cacheCreation: 352990,
      cacheRead: 2646005, output: 14546, peakTurnInput: 97105,
    },
  }))!;
  assert.equal(t.output, 104821 + 14546);
  assert.equal(t.responses, 236 + 55);
  assert.equal(t.cacheRead, 34532761 + 2646005);
  assert.equal(t.delegatedOutput, 14546);
  assert.equal(t.delegatedResponses, 55);
});

test("tokenTotals should report peak context from the main chain alone", () => {
  const t = tokenTotals(tokensFixture({
    sidechain: { responses: 3, output: 10, cacheRead: 5, peakTurnInput: 999999 },
  }))!;
  assert.equal(t.peakContext, 236518, "peak context is the session's own high-water mark");
});

test("tokenTotals should report nothing when no response was ever recorded", () => {
  assert.equal(tokenTotals(null), null);
  assert.equal(tokenTotals({}), null);
  assert.equal(tokenTotals({ main: { responses: 0 } }), null);
});

test("tokenRowsHTML should render nothing when the session never called the API", () => {
  assert.equal(tokenRowsHTML(null), "");
  assert.equal(tokenRowsHTML(undefined), "");
  assert.equal(tokenRowsHTML({ main: { responses: 0 } }), "");
});

test("tokenRowsHTML should show output, billed input, and the cache split", () => {
  const html = tokenRowsHTML(tokensFixture());
  assert.match(html, /105k<\/b> out/, "output leads");
  assert.match(html, /35M<\/b> in/, "billed input, not the 646-token remainder");
  assert.ok(!html.includes("646"), "the uncached remainder is never shown as the input figure");
  assert.match(html, /35M read/, "the cache read is broken out — it is a tenth the price");
  assert.match(html, /260k written/);
  assert.match(html, /peak ctx<\/span> 237k/);
  assert.match(html, /236 turns/);
});

test("tokenRowsHTML should keep every row inside the tooltip's width", () => {
  const html = tokenRowsHTML(tokensFixture({
    sidechain: { responses: 55, output: 14546, cacheRead: 2646005, peakTurnInput: 97105 },
    byModel: {
      "claude-opus-5": { responses: 236, output: 104821, cacheRead: 34532761 },
      "claude-haiku-4-5-20251001": { responses: 55, output: 14546, cacheRead: 2646005 },
    },
  }));
  for (const row of html.split("</div>").filter((r) => r.trim())) {
    const text = row.replace(/<[^>]*>/g, "");
    assert.ok(text.length <= 44, `row is ${text.length} columns and will wrap: ${text}`);
  }
});

test("tokenRowsHTML should break out the models only when a session used several", () => {
  const single = tokenRowsHTML(tokensFixture());
  assert.ok(!single.includes("opus-5"), "one model needs no breakdown");

  const mixed = tokenRowsHTML(tokensFixture({
    byModel: {
      "claude-opus-5": { responses: 200, output: 90000, cacheRead: 30000000 },
      "claude-fable-5": { responses: 36, output: 14821, cacheRead: 4532761 },
    },
  }));
  assert.match(mixed, /opus-5<\/span> 90k/);
  assert.match(mixed, /fable-5<\/span> 15k/);
  assert.ok(mixed.indexOf("opus-5") < mixed.indexOf("fable-5"), "sorted by output, heaviest first");
});

test("tokenRowsHTML should omit the delegated row when the session delegated nothing", () => {
  assert.ok(!tokenRowsHTML(tokensFixture()).includes("delegated"));
  const delegated = tokenRowsHTML(tokensFixture({
    sidechain: { responses: 55, output: 14546, cacheRead: 2646005, peakTurnInput: 97105 },
  }));
  assert.match(delegated, /delegated<\/span> 15k out/);
  assert.match(delegated, /over 55 turns/);
});

test("tokenRowsHTML should use the caller's row class so both surfaces are styled", () => {
  assert.match(tokenRowsHTML(tokensFixture()), /class="t-row"/);
  assert.match(tokenRowsHTML(tokensFixture(), "po-row"), /class="po-row"/);
  assert.ok(!tokenRowsHTML(tokensFixture(), "po-row").includes(`class="t-row"`));
});

test("tokenRowsHTML should escape a model name before interpolating it", () => {
  const html = tokenRowsHTML(tokensFixture({
    byModel: {
      "claude-<img src=x onerror=alert(1)>": { responses: 1, output: 10 },
      "claude-opus-5": { responses: 1, output: 20 },
    },
  }));
  assert.ok(!html.includes("<img"), "markup in a model id must not reach innerHTML");
  assert.match(html, /&lt;img/);
});

test("normalizeView should resolve the legacy 'bars' spelling to 'sessions'", () => {
  assert.equal(normalizeView("bars"), "sessions");
});

test("normalizeView should pass the current view names through unchanged", () => {
  assert.equal(normalizeView("sessions"), "sessions");
  assert.equal(normalizeView("line"), "line");
  assert.equal(normalizeView("projects"), "projects");
  assert.equal(normalizeView("tools"), "tools");
});

test("normalizeView should return null when the view is unknown or missing", () => {
  assert.equal(normalizeView(null), null);
  assert.equal(normalizeView(undefined), null);
  assert.equal(normalizeView(""), null);
  assert.equal(normalizeView("foo"), null);
});

test("parseISODate should reject anything that is not a whole ISO day", () => {
  assert.ok(Number.isFinite(parseISODate("2026-08-05")));
  assert.ok(Number.isNaN(parseISODate("2026-02-31")));
  assert.ok(Number.isNaN(parseISODate("2026-08-05T12:00:00Z")));
  assert.ok(Number.isNaN(parseISODate("2026-8-5")));
  assert.ok(Number.isNaN(parseISODate("2026")));
  assert.ok(Number.isNaN(parseISODate("")));
  assert.ok(Number.isNaN(parseISODate(null)));
});

test("localDayBoundsMs should return local midnight to local midnight", () => {
  const { t0, t1 } = localDayBoundsMs("2026-08-13");
  const a = new Date(t0), b = new Date(t1);
  assert.equal(a.getHours(), 0);
  assert.equal(a.getMinutes(), 0);
  assert.equal(a.getDate(), 13);
  assert.equal(b.getHours(), 0);
  assert.equal(b.getDate(), 14);
});

test("localDayBoundsMs should give a DST day its true 23 or 25 hours", () => {
  for (const iso of ["2026-03-08", "2026-11-01", "2026-08-13"]) {
    const { t0, t1 } = localDayBoundsMs(iso);
    const hours = (t1 - t0) / 3600e3;
    assert.ok(hours >= 23 && hours <= 25, `${iso} spans ${hours}h`);
    assert.equal(new Date(t1 - 1).getDate(), Number(iso.slice(8)));
  }
});

test("localDayBoundsMs should be NaN for anything that is not a whole ISO day", () => {
  for (const bad of ["2026-02-31", "2026-8-5", "", null, "2026-08-05T12:00:00Z"]) {
    assert.ok(Number.isNaN(localDayBoundsMs(bad).t0));
    assert.ok(Number.isNaN(localDayBoundsMs(bad).t1));
  }
});

test("dayWindowMs should frame a closed day whole, however short the work was", () => {
  const day = localDayBoundsMs("2026-08-13");
  const workFrom = day.t0 + 13 * 3600e3, workTo = day.t0 + 14 * 3600e3;
  const w = dayWindowMs("2026-08-13", workFrom, workTo, day.t1 + 5 * 3600e3);
  assert.equal(w.t0, day.t0, "starts at midnight, not at the first session");
  assert.equal(w.t1, day.t1, "runs to midnight, not to the last session");
});

test("dayWindowMs should stop the day in progress at now", () => {
  const day = localDayBoundsMs("2026-08-13");
  const now = day.t0 + 17 * 3600e3;
  const w = dayWindowMs("2026-08-13", day.t0 + 3600e3, now - 60e3, now);
  assert.equal(w.t0, day.t0);
  assert.equal(w.t1, now, "a day still being written has no future to draw");
});

test("dayWindowMs should let data widen the window but never narrow it", () => {
  const day = localDayBoundsMs("2026-08-13");
  const before = day.t0 - 2 * 3600e3;
  const closed = dayWindowMs("2026-08-13", before, day.t0 + 3600e3, day.t1 + 1);
  assert.equal(closed.t0, before);
  assert.equal(closed.t1, day.t1);

  const now = day.t0 + 17 * 3600e3;
  const tail = now + 90e3;
  const live = dayWindowMs("2026-08-13", day.t0, tail, now);
  assert.equal(live.t1, tail);
});

test("dayWindowMs should ignore a day the data does not touch at all", () => {
  const june = localDayBoundsMs("2026-06-26");
  const w = dayWindowMs("2026-08-13", june.t0 + 3600e3, june.t0 + 7200e3, Date.now());
  assert.deepEqual(w, { t0: june.t0 + 3600e3, t1: june.t0 + 7200e3 });
});

test("dayWindowMs should fall back to the data's own bounds with no named day", () => {
  const w = dayWindowMs("", 1000, 5000, 9000);
  assert.deepEqual(w, { t0: 1000, t1: 5000 });
});

test("dayWindowMs should always return a positive span", () => {
  const day = localDayBoundsMs("2026-08-13");
  const w = dayWindowMs("2026-08-13", day.t0, day.t0, day.t0);
  assert.ok(w.t1 > w.t0);
});

test("stepISODate should move one day in either direction", () => {
  assert.equal(stepISODate("2026-08-05", +1), "2026-08-06");
  assert.equal(stepISODate("2026-08-05", -1), "2026-08-04");
  assert.equal(stepISODate("2026-08-05", 0), "2026-08-05");
});

test("stepISODate should cross month, year and leap-day boundaries", () => {
  assert.equal(stepISODate("2026-08-31", +1), "2026-09-01");
  assert.equal(stepISODate("2026-01-01", -1), "2025-12-31");
  assert.equal(stepISODate("2024-02-28", +1), "2024-02-29");
  assert.equal(stepISODate("2026-02-28", +1), "2026-03-01");
});

test("stepISODate should hold a day across a DST transition", () => {
  assert.equal(stepISODate("2026-03-07", +1), "2026-03-08");
  assert.equal(stepISODate("2026-03-08", +1), "2026-03-09");
  assert.equal(stepISODate("2026-11-01", -1), "2026-10-31");
});

test("stepISODate should return a non-date unchanged", () => {
  assert.equal(stepISODate("", +1), "");
  assert.equal(stepISODate("nope", +1), "nope");
});

test("clampISODate should hold a day past the ceiling at the ceiling", () => {
  assert.equal(clampISODate("2026-08-06", "2026-08-05"), "2026-08-05");
  assert.equal(clampISODate("2026-09-01", "2026-08-05"), "2026-08-05");
  assert.equal(clampISODate("2027-01-01", "2026-08-05"), "2026-08-05");
});

test("clampISODate should pass through a day at or below the ceiling", () => {
  assert.equal(clampISODate("2026-08-05", "2026-08-05"), "2026-08-05");
  assert.equal(clampISODate("2026-08-04", "2026-08-05"), "2026-08-04");
  assert.equal(clampISODate("2019-02-28", "2026-08-05"), "2019-02-28");
});

test("clampISODate should compare by day, not by string length or year alone", () => {
  assert.equal(clampISODate("2026-12-31", "2026-08-05"), "2026-08-05");
  assert.equal(clampISODate("2026-08-31", "2026-08-05"), "2026-08-05");
  assert.equal(clampISODate("2026-01-09", "2026-08-05"), "2026-01-09");
});

test("clampISODate should return a non-date unchanged on either side", () => {
  assert.equal(clampISODate("", "2026-08-05"), "");
  assert.equal(clampISODate("nope", "2026-08-05"), "nope");
  assert.equal(clampISODate("2026-02-31", "2026-08-05"), "2026-02-31");
  assert.equal(clampISODate("2026-12-31", ""), "2026-12-31");
  assert.equal(clampISODate("2026-12-31", "nope"), "2026-12-31");
  assert.equal(clampISODate(undefined, "2026-08-05"), undefined);
});

test("stepISOMonth should page a month while holding the day of the month", () => {
  assert.equal(stepISOMonth("2026-08-05", +1), "2026-09-05");
  assert.equal(stepISOMonth("2026-08-05", -1), "2026-07-05");
  assert.equal(stepISOMonth("2026-01-15", -1), "2025-12-15");
  assert.equal(stepISOMonth("2026-12-15", +1), "2027-01-15");
});

test("stepISOMonth should clamp to the last day when the target month is shorter", () => {
  assert.equal(stepISOMonth("2026-03-31", -1), "2026-02-28");
  assert.equal(stepISOMonth("2024-03-31", -1), "2024-02-29");
  assert.equal(stepISOMonth("2026-05-31", +1), "2026-06-30");
});

test("monthGrid should return six Sunday-first weeks covering the month", () => {
  const g = monthGrid("2026-08-05")!;
  assert.equal(g.year, 2026);
  assert.equal(g.month, 7);
  assert.equal(g.cells.length, 42);
  assert.equal(g.cells[0].iso, "2026-07-26");
  assert.equal(g.cells[0].inMonth, false);
  assert.equal(g.cells[41].iso, "2026-09-05");
  for (let i = 1; i < g.cells.length; i++) {
    assert.equal(g.cells[i].iso, stepISODate(g.cells[i - 1].iso, 1), `cell ${i}`);
  }
});

test("monthGrid should mark exactly the days belonging to the month on display", () => {
  const g = monthGrid("2026-08-05")!;
  const inMonth = g.cells.filter((c) => c.inMonth);
  assert.equal(inMonth.length, 31);
  assert.equal(inMonth[0].iso, "2026-08-01");
  assert.equal(inMonth[30].iso, "2026-08-31");
  assert.equal(g.cells.find((c) => c.iso === "2026-08-05")!.day, 5);
});

test("monthGrid should open on Sunday for every month of a year", () => {
  for (let m = 1; m <= 12; m++) {
    const iso = `2026-${String(m).padStart(2, "0")}-15`;
    const g = monthGrid(iso)!;
    assert.equal(g.cells.length, 42, iso);
    assert.equal(new Date(g.cells[0].iso + "T00:00:00Z").getUTCDay(), 0, `${iso} opens Sunday`);
    assert.ok(g.cells.some((c) => c.iso === iso && c.inMonth), `${iso} is in its own grid`);
  }
});

test("monthGrid should include a whole month that begins on a Sunday", () => {
  const g = monthGrid("2026-02-15")!;
  assert.equal(g.cells[0].iso, "2026-02-01");
  assert.equal(g.cells.filter((c) => c.inMonth).length, 28);
  assert.equal(g.cells[41].iso, "2026-03-14");
});

test("monthGrid should return null for a non-date", () => {
  assert.equal(monthGrid(""), null);
  assert.equal(monthGrid("2026-13-01"), null);
  assert.equal(monthGrid(undefined), null);
});

test("stepView should advance through the views in switcher order when stepping forward", () => {
  assert.equal(stepView("sessions", +1), "line");
  assert.equal(stepView("line", +1), "projects");
  assert.equal(stepView("projects", +1), "tools");
});

test("stepView should walk back through the views in switcher order when stepping backward", () => {
  assert.equal(stepView("tools", -1), "projects");
  assert.equal(stepView("projects", -1), "line");
  assert.equal(stepView("line", -1), "sessions");
});

test("stepView should wrap at both ends so no keypress is a dead end", () => {
  assert.equal(stepView("tools", +1), "sessions");
  assert.equal(stepView("sessions", -1), "tools");
});

test("stepView should fall back to the default view when the current view is unknown", () => {
  assert.equal(stepView("foo", +1), "line");
  assert.equal(stepView(null, +1), "line");
  assert.equal(stepView(undefined, -1), "tools");
});

test("stepView should accept the legacy 'bars' spelling as the sessions view", () => {
  assert.equal(stepView("bars", +1), "line");
  assert.equal(stepView("bars", -1), "tools");
});

test("stepView should return to the starting view after a full cycle in either direction", () => {
  for (const view of VIEW_ORDER) {
    let forward = view;
    let backward = view;
    for (let i = 0; i < VIEW_ORDER.length; i++) {
      forward = stepView(forward, +1);
      backward = stepView(backward, -1);
    }
    assert.equal(forward, view, `forward cycle from ${view}`);
    assert.equal(backward, view, `backward cycle from ${view}`);
  }
});

const MB = 1024 * 1024;
const GB = 1024 * MB;

test("fmtBytes should read in MB and GB when the figure is process-sized", () => {
  assert.equal(fmtBytes(812 * MB), "812 MB");
  assert.equal(fmtBytes(1 * MB), "1 MB");
  assert.equal(fmtBytes(1024 * MB), "1 GB", "a full 1024 MB rolls over to GB");
  assert.equal(fmtBytes(2 * GB), "2 GB", "a whole GB drops the trailing .0");
  assert.equal(fmtBytes(1.4 * GB), "1.4 GB");
  assert.equal(fmtBytes(11.25 * GB), "11.3 GB", "one decimal at GB scale, no more");
});

test("fmtBytes should distinguish absent from zero at the small end", () => {
  assert.equal(fmtBytes(null), "—");
  assert.equal(fmtBytes(undefined), "—");
  assert.equal(fmtBytes(NaN), "—");
  assert.equal(fmtBytes(0), "0 MB");
  assert.equal(fmtBytes(1), "<1 MB");
  assert.equal(fmtBytes(MB - 1), "<1 MB");
});

test("spawnedBytes should be the tree minus the agent when both were sampled", () => {
  assert.equal(spawnedBytes(1500 * MB, 400 * MB), 1100 * MB);
  assert.equal(spawnedBytes(400 * MB, 400 * MB), 0, "a lone agent spawned nothing");
});

test("spawnedBytes should floor at zero when sampling skew inverts the pair", () => {
  assert.equal(spawnedBytes(362 * MB, 400 * MB), 0);
});

test("spawnedBytes should return nothing when either side was not measured", () => {
  assert.equal(spawnedBytes(1500 * MB, null), null);
  assert.equal(spawnedBytes(null, 400 * MB), null);
  assert.equal(spawnedBytes(undefined, undefined), null);
});

function memoryPayload(): any {
  return {
    sessions: {
      ghost: {
        peak_agent_bytes: 400 * MB,
        avg_agent_bytes: 250 * MB,
        peak_tree_bytes: 1500 * MB,
        avg_tree_bytes: 900 * MB,
      },
    },
    pressure: [],
  };
}

test("laneMemory should report the producer's peaks and averages when the lane is trusted", () => {
  const lane = ghostLane();
  lane.suspect = false;
  const mem = laneMemory(lane, memoryPayload())!;
  assert.equal(mem.peakAgentBytes, 400 * MB);
  assert.equal(mem.avgAgentBytes, 250 * MB);
  assert.equal(mem.peakTreeBytes, 1500 * MB);
  assert.equal(mem.avgTreeBytes, 900 * MB);
  assert.equal(mem.peakSpawnedBytes, 1100 * MB, "spawned is the tree above the agent");
  assert.equal(mem.avgSpawnedBytes, 650 * MB);
  assert.equal(mem.clipped, false);
});

test("laneMemory should return nothing when the session has no memory data", () => {
  const lane = ghostLane();
  assert.equal(laneMemory(lane, null), null);
  assert.equal(laneMemory(lane, {}), null);
  assert.equal(laneMemory(lane, { sessions: {} }), null);
  assert.equal(laneMemory(lane, { sessions: { other: { peak_tree_bytes: 900 * MB } } }), null);
  assert.equal(laneMemory(lane, { sessions: { ghost: {} } }), null, "an empty record is no data");
  assert.equal(laneMemory(lane, {
    sessions: { ghost: { peak_agent_bytes: null, avg_agent_bytes: null, peak_tree_bytes: null, avg_tree_bytes: null } },
  }), null, "a record of explicit nulls is no data");
  assert.equal(laneMemory(null, memoryPayload()), null);
});

test("laneMemory should keep a real zero apart from a missing figure", () => {
  const lane = ghostLane();
  lane.suspect = false;
  const mem = laneMemory(lane, {
    sessions: { ghost: { peak_agent_bytes: 0, avg_agent_bytes: 0, peak_tree_bytes: 0, avg_tree_bytes: 0 } },
  })!;
  assert.equal(mem.peakTreeBytes, 0, "a zero record is data, not absence");
  assert.equal(mem.peakSpawnedBytes, 0);
  assert.equal(fmtBytes(mem.peakTreeBytes), "0 MB");
});

test("laneMemory should keep the tree alone when the provider reports no agent split", () => {
  const lane = ghostLane();
  lane.suspect = false;
  const mem = laneMemory(lane, {
    sessions: {
      ghost: {
        peak_agent_bytes: null, avg_agent_bytes: null,
        peak_tree_bytes: 2 * GB, avg_tree_bytes: 1 * GB,
        mem: [{ ts: at(0), agent: null, tree: 2 * GB }],
      },
    },
  })!;
  assert.equal(mem.peakTreeBytes, 2 * GB);
  assert.equal(mem.peakAgentBytes, null, "absent, not zero");
  assert.equal(mem.peakSpawnedBytes, null, "no split to report");
  assert.equal(fmtBytes(mem.peakAgentBytes), "—");
});

test("laneMemory should re-derive the tree alone when a suspect container lane has no agent side", () => {
  const mem = laneMemory(ghostLane(), {
    sessions: {
      ghost: {
        peak_agent_bytes: null, avg_agent_bytes: null,
        peak_tree_bytes: 4 * GB, avg_tree_bytes: 3 * GB,
        mem: [
          { ts: at(0), agent: null, tree: 1 * GB },
          { ts: at(60), agent: null, tree: 2 * GB },
          { ts: at(300), agent: null, tree: 4 * GB },
        ],
      },
    },
  })!;
  assert.equal(mem.clipped, true);
  assert.equal(mem.peakTreeBytes, 2 * GB, "the tail's 4 GB is not evidence");
  assert.equal(mem.peakAgentBytes, null);
  assert.equal(mem.peakSpawnedBytes, null);
});

function ghostLaneMemory(): any {
  return {
    sessions: {
      ghost: {
        peak_agent_bytes: 900 * MB,
        avg_agent_bytes: 600 * MB,
        peak_tree_bytes: 2000 * MB,
        avg_tree_bytes: 1200 * MB,
        mem: [
          { ts: at(0), agent: 100 * MB, tree: 300 * MB },
          { ts: at(30), agent: 200 * MB, tree: 500 * MB },
          { ts: at(60), agent: 120 * MB, tree: 400 * MB },
          { ts: at(120), agent: 900 * MB, tree: 2000 * MB },
          { ts: at(300), agent: 800 * MB, tree: 1900 * MB },
        ],
      },
    },
    pressure: [],
  };
}

test("laneMemory should re-derive at the evidence bound when the lane is suspect", () => {
  const mem = laneMemory(ghostLane(), ghostLaneMemory())!;
  assert.equal(mem.clipped, true);
  assert.equal(mem.samples.length, 3, "the sample at suspect_since is itself evidence");
  assert.equal(mem.peakAgentBytes, 200 * MB, "the tail's 900 MB spike is not evidence");
  assert.equal(mem.peakTreeBytes, 500 * MB);
  assert.equal(mem.avgAgentBytes, 140 * MB, "time-weighted over the trusted prefix");
  assert.equal(mem.avgTreeBytes, 400 * MB);
  assert.equal(mem.peakSpawnedBytes, 300 * MB);
});

test("laneMemory should keep the producer's scalars when a suspect lane ships no series", () => {
  const mem = laneMemory(ghostLane(), memoryPayload())!;
  assert.equal(mem.clipped, false);
  assert.equal(mem.peakTreeBytes, 1500 * MB);
});

test("laneMemory should return nothing when every sample lands in the synthesized tail", () => {
  const payload = ghostLaneMemory();
  payload.sessions.ghost.mem = payload.sessions.ghost.mem.filter((s: { ts: string }) => Date.parse(s.ts) > ms(60));
  assert.equal(laneMemory(ghostLane(), payload), null, "no evidenced memory is no data");
});

test("laneMemory should join a namespaced lane id and fall back to the bare one", () => {
  const lane = ghostLane();
  lane.provider = "harbor";
  lane.session_id = "harbor:ghost";
  assert.equal(laneMemory(lane, { sessions: { "harbor:ghost": { peak_tree_bytes: 7 * MB } } })!.peakTreeBytes, 7 * MB);
  assert.equal(laneMemory(lane, { sessions: { ghost: { peak_tree_bytes: 7 * MB } } })!.peakTreeBytes, 7 * MB);
});

test("laneMemory should join an unidentified lane to its pid-keyed memory", () => {
  const lane = { pid: 4821, start: at(0), end: at(60), intervals: [] };
  const mem = { sessions: { "pid:4821": { peak_agent_bytes: 500 * MB, peak_tree_bytes: 900 * MB } } };
  assert.equal(laneMemory(lane, mem)!.peakTreeBytes, 900 * MB);
  assert.equal(laneMemory(lane, mem)!.peakSpawnedBytes, 400 * MB);
});

test("laneMemory should not join an unidentified lane to an unrelated pid", () => {
  const lane = { pid: 4821, start: at(0), end: at(60), intervals: [] };
  assert.equal(laneMemory(lane, { sessions: { "pid:9999": { peak_tree_bytes: 900 * MB } } }), null);
});

function splitPayload(): any {
  return {
    sessions: {
      ghost: {
        peak_agent_bytes: 300 * MB,
        avg_agent_bytes: 300 * MB,
        peak_tree_bytes: 400 * MB,
        avg_tree_bytes: 400 * MB,
        mem: [
          { ts: at(0), agent: 300 * MB, tree: 400 * MB },
          { ts: at(10), agent: 300 * MB, tree: 400 * MB },
        ],
      },
      "pid:4821": {
        peak_agent_bytes: 900 * MB,
        avg_agent_bytes: 800 * MB,
        peak_tree_bytes: 1200 * MB,
        avg_tree_bytes: 1000 * MB,
        mem: [
          { ts: at(20), agent: 900 * MB, tree: 1200 * MB },
          { ts: at(50), agent: 700 * MB, tree: 900 * MB },
        ],
      },
    },
    pressure: [],
  };
}

function splitLane(): Lane {
  return { session_id: "ghost", pid: 4821, start: at(0), end: at(60), intervals: [] };
}

test("laneMemory should join an identified lane to its pid-keyed memory too", () => {
  const mem = laneMemory(splitLane(), splitPayload())!;
  assert.equal(mem.peakTreeBytes, 1200 * MB, "the peak is the higher of the two stretches");
  assert.equal(mem.peakAgentBytes, 900 * MB);
  assert.equal(mem.samples.length, 4, "both series, not whichever key matched first");
});

test("laneMemory should weight a blended average by each stretch's own span", () => {
  const mem = laneMemory(splitLane(), splitPayload())!;
  assert.equal(mem.avgTreeBytes, 850 * MB, "(400*10 + 1000*30) / 40");
  assert.equal(mem.avgAgentBytes, 675 * MB, "(300*10 + 800*30) / 40");
});

test("laneMemory should leave a single record's scalars exactly as the producer sent them", () => {
  const lane = ghostLane();
  lane.suspect = false;
  const mem = laneMemory(lane, memoryPayload())!;
  assert.equal(mem.avgTreeBytes, 900 * MB);
  assert.equal(mem.avgAgentBytes, 250 * MB);
});

test("laneMemory should find the pid bucket under its provider prefix", () => {
  const lane = { session_id: "claude:ghost", provider: "claude", pid: 4821, start: at(0), end: at(60), intervals: [] };
  const mem = {
    sessions: {
      "claude:ghost": { peak_tree_bytes: 400 * MB, mem: [{ ts: at(0), tree: 400 * MB }] },
      "claude:pid:4821": { peak_tree_bytes: 1200 * MB, mem: [{ ts: at(20), tree: 1200 * MB }] },
    },
  };
  const joined = laneMemory(lane, mem)!;
  assert.equal(joined.samples.length, 2, "both halves, found under the namespaced key");
  assert.equal(joined.peakTreeBytes, 1200 * MB);
});

test("laneMemory should not credit a lane with a pid bucket outside its own span", () => {
  const payload = splitPayload();
  payload.sessions["pid:4821"].mem.push({ ts: at(200), agent: 4000 * MB, tree: 4000 * MB });
  payload.sessions["pid:4821"].peak_tree_bytes = 4000 * MB;
  const mem = laneMemory(splitLane(), payload)!;
  assert.equal(mem.peakTreeBytes, 1200 * MB, "the out-of-span sample belongs to whoever held the pid next");
  assert.equal(mem.samples.length, 4);
});

test("memoryWindow should re-derive over both stretches of a split session", () => {
  const win = memoryWindow(splitLane(), splitPayload(), ms(20), ms(50))!;
  assert.equal(win.samples.length, 2);
  assert.equal(win.peakTreeBytes, 1200 * MB);
});

function pressureSeries(): any[] {
  return [
    { ts: at(0), avail_bytes: 8 * GB, psi_avg10: 0.4, psi_stall_us: 1200 },
    { ts: at(30), avail_bytes: 2 * GB, psi_avg10: 12.5, psi_stall_us: 90000 },
    { ts: at(60), avail_bytes: 5 * GB, psi_avg10: 3, psi_stall_us: 400 },
  ];
}

test("memoryWindow should re-derive over only the samples inside the interval", () => {
  const win = memoryWindow(ghostLane(), ghostLaneMemory(), ms(0), ms(30))!;
  assert.equal(win.samples.length, 2);
  assert.equal(win.peakAgentBytes, 200 * MB);
  assert.equal(win.peakTreeBytes, 500 * MB);
  assert.equal(win.peakSpawnedBytes, 300 * MB);
});

test("memoryWindow should return nothing when no sample falls in the interval", () => {
  assert.equal(memoryWindow(ghostLane(), ghostLaneMemory(), ms(200), ms(220)), null);
});

test("memoryWindow should stop at the evidence bound when the interval runs into a synthesized tail", () => {
  const win = memoryWindow(ghostLane(), ghostLaneMemory(), ms(0), ms(300))!;
  assert.equal(win.clipped, true);
  assert.equal(win.samples.length, 3, "the sample at suspect_since is itself evidence");
  assert.equal(win.peakAgentBytes, 200 * MB, "the tail's 900 MB spike is not evidence");
});

test("memoryWindow should return nothing when the whole interval sits past the evidence bound", () => {
  assert.equal(memoryWindow(ghostLane(), ghostLaneMemory(), ms(120), ms(300)), null);
});

test("pressureWindow should total the stall and report the tightest headroom in the window", () => {
  const win = pressureWindow({ pressure: pressureSeries() }, ms(0), ms(60))!;
  assert.equal(win.totalStallUs, 1200 + 90000 + 400);
  assert.equal(win.minAvailBytes, 2 * GB);
  assert.equal(win.peakPsiAvg10, 12.5);
  assert.equal(win.samples, 3);
  assert.equal(win.windowMs, 60 * MIN, "the window it was measured over travels with it");
});

test("pressureWindow should not let a missed tick masquerade as a stall spike", () => {
  const dense = pressureWindow({
    pressure: [{ ts: at(0.5), psi_stall_us: 15e6 }, { ts: at(1), psi_stall_us: 15e6 }],
  }, ms(0), ms(1))!;
  const sparse = pressureWindow({
    pressure: [{ ts: at(1), psi_stall_us: 30e6 }],
  }, ms(0), ms(1))!;
  assert.equal(dense.totalStallUs, sparse.totalStallUs, "same stall, different cadence");
  assert.equal(dense.stallFraction, sparse.stallFraction);
});

test("pressureWindow should report the stalled fraction of the window's wall clock", () => {
  const win = pressureWindow({
    pressure: [
      { ts: at(0), psi_stall_us: 10e6 },
      { ts: at(0.5), psi_stall_us: 10e6 },
      { ts: at(1), psi_stall_us: 10e6 },
    ],
  }, ms(0), ms(1))!;
  assert.equal(win.totalStallUs, 30e6);
  assert.equal(win.stallFraction, 0.5);
});

test("pressureWindow should leave the leading-edge overhang uncorrected", () => {
  const win = pressureWindow({
    pressure: [{ ts: at(0), psi_stall_us: 60e6 }, { ts: at(1), psi_stall_us: 60e6 }],
  }, ms(0), ms(1))!;
  assert.equal(win.totalStallUs, 120e6);
  assert.equal(win.stallFraction, 2, "reported honestly rather than saturated at 1");
});

test("pressureWindow should keep an absent PSI reading absent rather than reading zero", () => {
  const win = pressureWindow({ pressure: [{ ts: at(0), avail_bytes: 8 * GB }] }, ms(0), ms(60))!;
  assert.equal(win.totalStallUs, null);
  assert.equal(win.stallFraction, null);
  assert.equal(win.peakPsiAvg10, null);
  assert.equal(win.minAvailBytes, 8 * GB, "the reading that IS present still lands");
  const calm = pressureWindow({ pressure: [{ ts: at(0), psi_stall_us: 0 }] }, ms(0), ms(60))!;
  assert.equal(calm.totalStallUs, 0);
  assert.equal(calm.stallFraction, 0);
});

test("pressureWindow should include only the samples inside the bounds", () => {
  const mem = { pressure: pressureSeries() };
  const late = pressureWindow(mem, ms(45), ms(90))!;
  assert.equal(late.samples, 1);
  assert.equal(late.totalStallUs, 400, "the earlier spike is outside this interval");
  assert.equal(late.minAvailBytes, 5 * GB);
  const instant = pressureWindow(mem, ms(30), ms(30))!;
  assert.equal(instant.samples, 1);
  assert.equal(instant.totalStallUs, 90000);
  assert.equal(instant.windowMs, 0);
  assert.equal(instant.stallFraction, null);
});

test("pressureWindow should return nothing when the series does not cover the window", () => {
  const mem = { pressure: pressureSeries() };
  assert.equal(pressureWindow(mem, ms(120), ms(180)), null);
  assert.equal(pressureWindow(mem, ms(-120), ms(-60)), null);
  assert.equal(pressureWindow({ pressure: [] }, ms(0), ms(60)), null);
  assert.equal(pressureWindow({}, ms(0), ms(60)), null);
  assert.equal(pressureWindow(null, ms(0), ms(60)), null);
  assert.equal(pressureWindow(mem, ms(60), ms(0)), null, "an inverted window matches nothing");
});

const ZMIN = 60, ZMAX = 1200, ZSTEP = 1.25;
const HOUR = 3600e3;
const SHORT = 100 * 60e3, PLOT = 1110;
const geo = (span: number, fitPlotW: number, px: number) => scaleGeometry(span, fitPlotW, px, ZMIN, ZMAX);

test("scaleGeometry should draw a long window at the requested density", () => {
  const g = geo(8 * HOUR, PLOT, 240)!;
  assert.equal(g.plotW, 1920);
  assert.equal(Math.round(g.effective), 240);
  assert.equal(g.atFit, false);
  assert.equal(g.canZoomOut, true);
});

test("scaleGeometry should report the fit density, not the setting, when the window already fits", () => {
  const g = geo(SHORT, PLOT, 240)!;
  assert.equal(g.plotW, PLOT, "a fitting window draws to the plot width");
  assert.equal(Math.round(g.fit), 666);
  assert.equal(Math.round(g.effective), 666, "the readout must show what is drawn");
  assert.equal(g.atFit, true);
});

test("scaleGeometry should draw every setting under the fit density identically", () => {
  const widths = [60, 120, 192, 240, 400, 600].map((px) => geo(SHORT, PLOT, px).plotW);
  assert.deepEqual(widths, new Array(6).fill(PLOT));
});

test("scaleGeometry should refuse to zoom out when the window already fits the width", () => {
  assert.equal(geo(SHORT, PLOT, 240).canZoomOut, false);
  assert.equal(geo(SHORT, PLOT, ZMIN).canZoomOut, false);
});

test("scaleGeometry should let one zoom-in step off the fit density widen the plot", () => {
  const before = geo(SHORT, PLOT, 240);
  const after = geo(SHORT, PLOT, before.effective * ZSTEP);
  assert.ok(after.plotW > before.plotW, "the first click must widen the plot");
  assert.equal(Math.round(after.effective), Math.round(before.effective * ZSTEP));
});

test("scaleGeometry should hand a zoom-out step back to the floor and stop", () => {
  const raised = geo(SHORT, PLOT, geo(SHORT, PLOT, 240).effective * ZSTEP);
  const dropped = geo(SHORT, PLOT, raised.effective / ZSTEP);
  assert.equal(dropped.plotW, PLOT);
  assert.equal(dropped.canZoomOut, false);
});

test("scaleGeometry should stay zoomable-out above the floor even below the default", () => {
  const g = geo(24 * HOUR, PLOT, 154)!;
  assert.equal(g.canZoomOut, true);
  assert.equal(g.atFit, false);
});

test("scaleGeometry should bound zoom-in at the maximum density", () => {
  assert.equal(geo(8 * HOUR, PLOT, ZMAX).canZoomIn, false);
  assert.equal(geo(8 * HOUR, PLOT, ZMAX / ZSTEP).canZoomIn, true);
});

test("scaleGeometry should freeze both directions when fit alone exceeds the maximum", () => {
  const g = geo(10 * 60e3, PLOT, 240)!;
  assert.equal(Math.round(g.fit), 6660);
  assert.equal(g.canZoomIn, false);
  assert.equal(g.canZoomOut, false);
});

test("scaleGeometry should fall back to the plot width for an empty window", () => {
  const g = geo(0, PLOT, 240)!;
  assert.equal(g.plotW, PLOT);
  assert.equal(g.fit, 0);
  assert.equal(g.effective, 240, "with no window, the setting speaks for itself");
  assert.equal(g.atFit, false);
});

test("visiblePlotCenter should centre on the plot when the chart fits the container", () => {
  assert.equal(visiblePlotCenter(0, 900, 34, 848), 34 + 848 / 2);
});

test("visiblePlotCenter should centre on the visible part when a wide chart is scrolled to the start", () => {
  assert.equal(visiblePlotCenter(0, 900, 34, 2832), (34 + 900) / 2);
});

test("visiblePlotCenter should centre between the frozen axis and the right edge when a wide chart is scrolled to the end", () => {
  const plotW = 2832, viewW = 900, end = 34 + plotW + 18 - viewW;
  assert.equal(visiblePlotCenter(end, viewW, 34, plotW), (end + 34 + 34 + plotW) / 2);
});

test("visiblePlotCenter should stay inside the container when the container is narrower than the plot", () => {
  const x = visiblePlotCenter(100, 400, 34, 2832);
  assert.ok(x > 100 + 34 && x < 100 + 400);
});

test("visiblePlotCenter should fall back to the plot centre when none of the plot is visible", () => {
  assert.equal(visiblePlotCenter(0, 20, 34, 848), 34 + 848 / 2);
});

const FLICK_BASE =Date.parse("2026-08-13T12:00:00.000Z");
function iv(status: string, fromSec: number, toSec: number): Interval {
  return {
    status,
    start: new Date(FLICK_BASE + fromSec * 1000).toISOString(),
    end: new Date(FLICK_BASE + toSec * 1000).toISOString(),
  };
}
const spans = (list: Interval[]) => list.map((x) => [x.status, (Date.parse(x.end) - Date.parse(x.start)) / 1000]);

test("deflickerIntervals should absorb a sub-5s idle between two running intervals", () => {
  const out = deflickerIntervals([iv("working", 0, 600), iv("idle", 600, 602), iv("working", 602, 1800)])!;
  assert.deepEqual(spans(out), [["working", 1800]],
    "a 2s blip never stopped the agent, so the run is one run");
});

test("deflickerIntervals should absorb a sub-5s idle between working and waiting", () => {
  const out = deflickerIntervals([iv("working", 0, 600), iv("idle", 600, 602), iv("waiting", 602, 1800)])!;
  assert.deepEqual(spans(out), [["working", 602], ["waiting", 1198]]);
});

test("deflickerIntervals should keep a sub-5s idle when it borders scheduled", () => {
  const out = deflickerIntervals([iv("working", 0, 600), iv("idle", 600, 602), iv("scheduled", 602, 1800)])!;
  assert.deepEqual(spans(out), [["working", 600], ["idle", 2], ["scheduled", 1198]]);
});

test("deflickerIntervals should keep an idle at or over the 5s floor", () => {
  const out = deflickerIntervals([iv("working", 0, 600), iv("idle", 600, 605), iv("working", 605, 1800)])!;
  assert.deepEqual(spans(out), [["working", 600], ["idle", 5], ["working", 1195]],
    "5s is long enough to have read the screen and reprompted, so it stands");
  assert.equal(FLICKER_MS, 5000);
});

test("deflickerIntervals should not absorb a blip that opens or closes a lane", () => {
  const head = deflickerIntervals([iv("idle", 0, 2), iv("working", 2, 600), iv("working", 600, 900)]);
  assert.equal(head[0].status, "idle", "nothing before it to be interrupting");
  const tail = deflickerIntervals([iv("working", 0, 600), iv("working", 600, 900), iv("idle", 900, 902)])!;
  assert.equal(tail[tail.length - 1].status, "idle", "nor anything after it");
});

test("deflickerIntervals should leave a blip alone when a neighbour is not running", () => {
  const out = deflickerIntervals([iv("permission", 0, 60), iv("idle", 60, 62), iv("working", 62, 600)])!;
  assert.deepEqual(spans(out), [["permission", 60], ["idle", 2], ["working", 538]],
    "an idle beside a permission stop is part of the stop, not a blip in a run");
});

test("deflickerIntervals should not absorb a short permission, however brief", () => {
  const out = deflickerIntervals([iv("working", 0, 600), iv("permission", 600, 601), iv("working", 601, 1200)])!;
  assert.deepEqual(spans(out), [["working", 600], ["permission", 1], ["working", 599]],
    "a one-second permission is an event that happened and was answered fast");
});

test("deflickerIntervals should bridge a blip between two DIFFERENT running statuses", () => {
  const out = deflickerIntervals([iv("working", 0, 600), iv("idle", 600, 601), iv("delegating", 601, 1200)])!;
  assert.deepEqual(spans(out), [["working", 601], ["delegating", 599]],
    "the gap closes into the run that preceded it; both sides stay running");
});

test("deflickerIntervals should collapse a run broken by several blips into one", () => {
  const out = deflickerIntervals([
    iv("working", 0, 300), iv("idle", 300, 302), iv("working", 302, 600),
    iv("idle", 600, 601), iv("working", 601, 1800),
  ]);
  assert.deepEqual(spans(out), [["working", 1800]],
    "this is the case that was doubling the free-block count");
});

test("deflickerIntervals should pass through unparseable intervals rather than drop them", () => {
  const junk = { status: "idle", start: "not-a-date", end: "also-not" };
  const out = deflickerIntervals([iv("working", 0, 600), junk, iv("working", 600, 1200)])!;
  assert.equal(out.length, 3, "a smoothing pass may not delete data it cannot read");
  assert.equal(out[1].start, "not-a-date");
});

test("deflickerIntervals should return short lists untouched", () => {
  assert.deepEqual(deflickerIntervals([]), []);
  assert.deepEqual(spans(deflickerIntervals([iv("idle", 0, 1), iv("working", 1, 60)])),
    [["idle", 1], ["working", 59]], "two intervals cannot sandwich anything");
});

test("deflickerLanes should deflicker every lane and leave the rest of it alone", () => {
  const lanes = [{
    session_id: "s1", project: "p",
    intervals: [iv("working", 0, 600), iv("idle", 600, 602), iv("working", 602, 1800)],
  }];
  const out = deflickerLanes(lanes)!;
  assert.equal(out[0].session_id, "s1");
  assert.equal(out[0].project, "p");
  assert.deepEqual(spans(out[0].intervals), [["working", 1800]]);
  assert.deepEqual(spans(lanes[0].intervals), [["working", 600], ["idle", 2], ["working", 1198]],
    "the input is not mutated — the raw payload stays raw");
});

test("laneFlagKey should separate two lanes when one session produced both", () => {
  const id = "0d0e0f10-0000-4000-8000-000000000001";
  const real = { session_id: id, start: "2026-08-05T10:29:18.669751036-07:00" };
  const ghost = { session_id: id, start: "2026-08-05T10:29:37.438991459-07:00" };
  assert.equal(laneIdentity(real), laneIdentity(ghost), "precondition: one bar identity");
  assert.notEqual(laneFlagKey(real), laneFlagKey(ghost));
});

test("laneFlagKey should agree with the server key when the lane is the known ghost", () => {
  const key = laneFlagKey({
    session_id: "0d0e0f10-0000-4000-8000-000000000001",
    start: "2026-08-05T10:29:37.438991459-07:00",
  });
  assert.equal(key, "0d0e0f10-0000-4000-8000-000000000001__1785950977438");
});

test("laneFlagKey should collapse spellings when the same instant carries a different offset", () => {
  const utc = laneFlagKey({ session_id: "s", start: "2026-08-05T17:29:37.438991459Z" });
  const offset = laneFlagKey({ session_id: "s", start: "2026-08-05T10:29:37.438991459-07:00" });
  assert.equal(utc, offset);
});

test("laneFlagKey should strip the provider namespace when the view is merged", () => {
  const key = laneFlagKey({ session_id: "claude:0d0e0f10", start: "2026-08-05T17:29:37Z" });
  assert.ok(!key.includes(":"), `key still holds a colon: ${key}`);
  assert.equal(key, "claude-0d0e0f10__1785950977000");
});

test("laneFlagKey should still distinguish lanes when the session has no id", () => {
  const a = laneFlagKey({ start: "2026-08-05T10:00:00Z" });
  const b = laneFlagKey({ start: "2026-08-05T11:00:00Z" });
  assert.ok(a.startsWith("session__"));
  assert.notEqual(a, b);
});

test("localDayBoundsMs should give 25 and 23 hours on New York DST days when the zone is set", () => {
  const saved = process.env.TZ;
  process.env.TZ = "America/New_York";
  try {
    const fall = localDayBoundsMs("2026-11-01");
    const spring = localDayBoundsMs("2026-03-08");
    assert.equal(fall.t0, Date.UTC(2026, 10, 1, 4));
    assert.equal(fall.t1, Date.UTC(2026, 10, 2, 5));
    assert.equal((spring.t1 - spring.t0) / 3600e3, 23);
  } finally {
    if (saved === undefined) delete process.env.TZ;
    else process.env.TZ = saved;
  }
});

{
  const at = (s: number) => new Date(Date.UTC(2026, 10, 5, 0, 0, s)).toISOString();
  const iv = (status: string, a: number, b: number, underlying?: string): Interval => ({ status, start: at(a), end: at(b), ...(underlying ? { underlying } : {}) });

  test("deflickerIntervals should keep underlying when it absorbs a blip elsewhere in the lane", () => {
    const out = deflickerIntervals([iv("working", 0, 10), iv("idle", 10, 12), iv("working", 12, 20), iv("suspended", 20, 30, "working")])!;
    assert.equal(out.length, 2);
    assert.equal(out[1].underlying, "working");
  });

  test("deflickerIntervals should not merge suspended neighbours with different underlying", () => {
    const out = deflickerIntervals([iv("working", 0, 5), iv("suspended", 5, 10, "working"), iv("suspended", 10, 15, "idle")])!;
    assert.equal(out.length, 3);
  });

  test("deflickerIntervals should not add an underlying key when the input has none", () => {
    const input = [iv("working", 0, 10), iv("idle", 10, 20), iv("suspended", 20, 30)];
    assert.deepEqual(deflickerIntervals(input), input);
  });

  test("shownStatus should return underlying when a suspended interval has one", () => {
    assert.equal(shownStatus({ status: "suspended", underlying: "idle" }), "idle");
  });

  test("shownStatus should return the status when suspended has no underlying or the interval is not suspended", () => {
    assert.equal(shownStatus({ status: "suspended" }), "suspended");
    assert.equal(shownStatus({ status: "working", underlying: "idle" }), "working");
  });
}

test("workIntervalsMs should cut a lane's tool waits out of its working time", () => {
  const lane = {
    start: at(0), end: at(60),
    intervals: [{ start: at(0), end: at(60), status: "working" }],
    tool_waits: [{ start: at(10), end: at(20) }, { start: at(40), end: at(70) }],
  };
  assert.deepEqual(workIntervalsMs([lane]), [[ms(0), ms(10)], [ms(20), ms(40)]]);
});

test("workIntervalsMs should cut a subagent's tool waits out of its span", () => {
  const lane = {
    start: at(0), end: at(60), intervals: [],
    subagents: [{ start: at(0), end: at(30), tool_waits: [{ start: at(5), end: at(25) }] }],
  };
  assert.deepEqual(workIntervalsMs([lane]), [[ms(0), ms(5)], [ms(25), ms(30)]]);
});

test("projectHoursMs should leave tool waits out of a project's agent time", () => {
  const lane = {
    project: "alpha", start: at(0), end: at(60),
    intervals: [{ start: at(0), end: at(60), status: "working" }],
    tool_waits: [{ start: at(0), end: at(30) }],
    subagents: [{ start: at(0), end: at(20), tool_waits: [{ start: at(0), end: at(20) }] }],
  };
  assert.equal(projectHoursMs([lane])[0].ms, 30 * MIN);
});

test("workIntervalsMs should ignore a malformed tool wait", () => {
  const lane = {
    start: at(0), end: at(60),
    intervals: [{ start: at(0), end: at(60), status: "working" }],
    tool_waits: [{ start: "nonsense", end: at(20) }, { start: at(30), end: at(30) }],
  };
  assert.deepEqual(workIntervalsMs([lane]), [[ms(0), ms(60)]]);
});

test("callsOverlappingMs should return the calls that overlap the wait, longest overlap first", () => {
  const calls = [
    { start: at(0), end: at(2), command: "short" },
    { start: at(0), end: at(10), command: "long" },
    { start: at(20), end: at(30), command: "later" },
  ];
  const hits = callsOverlappingMs(calls, ms(1), ms(9));
  assert.deepEqual(hits.map((c) => c.command), ["long", "short"]);
});

test("callsOverlappingMs should cap the list when many calls overlap", () => {
  const calls = [0, 1, 2, 3, 4].map((i) => ({ start: at(0), end: at(10 + i), command: "c" + i }));
  assert.equal(callsOverlappingMs(calls, ms(0), ms(5)).length, 3);
  assert.equal(callsOverlappingMs(calls, ms(0), ms(5), 5).length, 5);
});

test("callsOverlappingMs should return nothing when calls are missing or malformed", () => {
  assert.deepEqual(callsOverlappingMs(undefined, 0, 10), []);
  assert.deepEqual(callsOverlappingMs([null, { start: "x", end: "y" }, { start: at(5), end: at(5) }], ms(0), ms(10)), []);
  assert.deepEqual(callsOverlappingMs([{ start: at(0), end: at(1) }], ms(1), ms(2)), []);
});

test("rankWaitCategories should sort by time and scale the bar to the leader", () => {
  const rows = rankWaitCategories({ categories: [
    { category: "build", ms: 50, runs: 2 }, { category: "test", ms: 200, runs: 5, longest: [{ ms: 9 }] },
  ] });
  assert.deepEqual(rows.map((r) => [r.category, r.pct, r.runs]), [["test", 100, 5], ["build", 25, 2]]);
  assert.equal(rows[0].longest.length, 1);
  assert.deepEqual(rows[1].longest, []);
});

test("rankWaitCategories should return nothing when the summary is empty or malformed", () => {
  assert.deepEqual(rankWaitCategories(null), []);
  assert.deepEqual(rankWaitCategories({}), []);
  assert.deepEqual(rankWaitCategories({ categories: "no" }), []);
  assert.deepEqual(rankWaitCategories({ categories: [null, { category: "x", ms: 0 }, { category: "y", ms: "z" }] }), []);
});

test("truncateText should cut long text with an ellipsis and tolerate non-strings", () => {
  assert.equal(truncateText("abcdef", 4), "abc\u2026");
  assert.equal(truncateText("abc", 4), "abc");
  assert.equal(truncateText(null, 4), "");
});

test("fmtToplineDuration should show minutes only when the duration is under an hour", () => {
  assert.deepEqual(fmtToplineDuration(14 * 60000), { hours: null, minutes: "14m" });
  assert.deepEqual(fmtToplineDuration(59 * 60000), { hours: null, minutes: "59m" });
});

test("fmtToplineDuration should pad minutes to two digits when hours are shown", () => {
  assert.deepEqual(fmtToplineDuration(3600000), { hours: "1h", minutes: "00m" });
  assert.deepEqual(fmtToplineDuration(3600000 + 5 * 60000), { hours: "1h", minutes: "05m" });
});

test("fmtToplineDuration should not pad hours", () => {
  assert.equal(fmtToplineDuration(2 * 3600000).hours, "2h");
  assert.deepEqual(fmtToplineDuration(35 * 3600000 + 28 * 60000), { hours: "35h", minutes: "28m" });
});

test("fmtToplineDuration should show 0m when the duration is zero", () => {
  assert.deepEqual(fmtToplineDuration(0), { hours: null, minutes: "0m" });
});

test("fmtToplineDuration should round to the nearest minute when seconds remain", () => {
  assert.equal(fmtToplineDuration(14 * 60000 + 29999).minutes, "14m");
  assert.equal(fmtToplineDuration(14 * 60000 + 30000).minutes, "15m");
});

test("fmtToplineDuration should carry into the hour when minutes round to 60", () => {
  assert.deepEqual(fmtToplineDuration(59 * 60000 + 31000), { hours: "1h", minutes: "00m" });
  assert.deepEqual(fmtToplineDuration(3600000 + 59 * 60000 + 40000), { hours: "2h", minutes: "00m" });
});

test("fmtToplineDuration should return a dash when the duration is null or not finite", () => {
  const dash = { hours: null, minutes: "—" };
  assert.deepEqual(fmtToplineDuration(null), dash);
  assert.deepEqual(fmtToplineDuration(undefined), dash);
  assert.deepEqual(fmtToplineDuration(NaN), dash);
  assert.deepEqual(fmtToplineDuration(Infinity), dash);
});

test("fmtToplineDuration should show 0m when the duration is negative", () => {
  assert.deepEqual(fmtToplineDuration(-5 * 60000), { hours: null, minutes: "0m" });
});

const GUIDE_IDS = ["status", "sessions", "evidence", "hooks", "definitions"];
const EVIDENCE_IDS = ["claude", "codex", "pi"];

test("should fall back to the first tab when the stored value is unknown", () => {
  assert.equal(resolveGuideTab("nonsense", GUIDE_IDS), "status");
});

test("should fall back to the first tab when the stored value is missing", () => {
  assert.equal(resolveGuideTab(null, GUIDE_IDS), "status");
  assert.equal(resolveGuideTab(undefined, GUIDE_IDS), "status");
  assert.equal(resolveGuideTab("", GUIDE_IDS), "status");
});

test("should fall back to the first tab when the stored value is not a string", () => {
  assert.equal(resolveGuideTab({ id: "sessions" }, GUIDE_IDS), "status");
  assert.equal(resolveGuideTab(["sessions"], GUIDE_IDS), "status");
});

test("should not treat inherited object keys as tabs when resolving", () => {
  assert.equal(resolveGuideTab("constructor", GUIDE_IDS), "status");
  assert.equal(resolveGuideTab("__proto__", GUIDE_IDS), "status");
});

test("should keep a stored value when it names a tab", () => {
  assert.equal(resolveGuideTab("evidence", GUIDE_IDS), "evidence");
});

test("should select the tab named by an in-page link", () => {
  assert.equal(resolveGuideTab("#sessions", GUIDE_IDS), "sessions");
});

test("should fall back to the first tab when the stored value is a removed section name", () => {
  for (const name of ["precedence", "timeouts", "how", "figures", "#figures", "statuses"]) assert.equal(resolveGuideTab(name, GUIDE_IDS), "status");
});

test("should keep a stored evidence subtab when it names one", () => {
  assert.equal(resolveEvidenceTab("pi", EVIDENCE_IDS), "pi");
});

test("should fall back to Claude when the stored evidence subtab is unknown", () => {
  assert.equal(resolveEvidenceTab("gemini", EVIDENCE_IDS), "claude");
  assert.equal(resolveEvidenceTab(null, EVIDENCE_IDS), "claude");
  assert.equal(resolveEvidenceTab({ id: "pi" }, EVIDENCE_IDS), "claude");
  assert.equal(resolveEvidenceTab("constructor", EVIDENCE_IDS), "claude");
});

test("should step evidence subtabs and wrap when Right or Left is pressed", () => {
  assert.equal(stepGuideTab("claude", EVIDENCE_IDS, +1), "codex");
  assert.equal(stepGuideTab("pi", EVIDENCE_IDS, +1), "claude");
  assert.equal(stepGuideTab("claude", EVIDENCE_IDS, -1), "pi");
});

test("should return null when there are no tabs", () => {
  assert.equal(resolveGuideTab("status", []), null);
});

test("should move to the next tab when Right is pressed", () => {
  assert.equal(stepGuideTab("status", GUIDE_IDS, +1), "sessions");
});

test("should move to the previous tab when Left is pressed", () => {
  assert.equal(stepGuideTab("evidence", GUIDE_IDS, -1), "sessions");
});

test("should wrap to the first tab when Right is pressed on the last", () => {
  assert.equal(stepGuideTab("definitions", GUIDE_IDS, +1), "status");
});

test("should wrap to the last tab when Left is pressed on the first", () => {
  assert.equal(stepGuideTab("status", GUIDE_IDS, -1), "definitions");
});

test("should start from the first tab when stepping from an unknown tab", () => {
  assert.equal(stepGuideTab("nope", GUIDE_IDS, +1), "sessions");
});

test("should draw delegating as working when subagents are hidden", () => {
  assert.equal(collapsedStatus("delegating", false), "working");
});

test("should draw dormant as working when subagents are hidden", () => {
  assert.equal(collapsedStatus("dormant", false), "working");
});

test("should keep delegating when subagents are shown", () => {
  assert.equal(collapsedStatus("delegating", true), "delegating");
  assert.equal(collapsedStatus("dormant", true), "dormant");
});

test("should leave permission and idle unchanged when subagents are hidden", () => {
  assert.equal(collapsedStatus("permission", false), "permission");
  assert.equal(collapsedStatus("idle", false), "idle");
  assert.equal(collapsedStatus("working", false), "working");
});

test("should pass unknown and undefined statuses through when subagents are hidden", () => {
  assert.equal(collapsedStatus("bogus", false), "bogus");
  assert.equal(collapsedStatus(undefined, false), undefined);
  assert.equal(collapsedStatus(null, false), null);
});

const SW_RULES = { switch_engage_ms: 2000, excursion_limit_ms: 600000 };

function swLane(id: string, focus: [number, number][], intervals?: Interval[]): Lane {
  return {
    session_id: id,
    intervals: intervals || [],
    focus: focus.map(([from, to]) => ({
      start: new Date(baseMs + from * 1000).toISOString(),
      end: new Date(baseMs + to * 1000).toISOString(),
    })),
  };
}

function swSummary(list: Switch[]) {
  return list.map((s) => [(s.at - baseMs) / 1000, s.fromLane, s.toLane, s.reason]);
}

const mmss = (m: number, s: number) => m * 60 + s;

test("should count two switches in the 16:00 to 16:12 fixture", () => {
  const com = swLane("builder", [[mmss(2, 46), mmss(3, 31)], [mmss(11, 58), mmss(11, 59)]]);
  const sb = swLane("switchboard", [
    [mmss(0, 18), mmss(2, 10)], [mmss(2, 11), mmss(2, 46)],
    [mmss(3, 31), mmss(4, 10)], [mmss(4, 20), mmss(6, 21)],
    [mmss(6, 22), mmss(6, 29)], [mmss(6, 29), mmss(7, 17)],
    [mmss(7, 20), mmss(8, 5)], [mmss(8, 7), mmss(8, 27)],
    [mmss(8, 41), mmss(9, 41)], [mmss(9, 56), mmss(11, 58)],
  ]);
  assert.deepEqual(swSummary(contextSwitches([com, sb], SW_RULES)), [
    [mmss(2, 46), "switchboard", "builder", "session"],
    [mmss(3, 31), "builder", "switchboard", "session"],
  ]);
});

test("should not count an open-ended visit when it is shorter than the engage floor at the window end", () => {
  const a = swLane("a", [[0, 60]]);
  const b = swLane("b", [[100, 101]]);
  assert.deepEqual(contextSwitches([a, b], SW_RULES), []);
});

test("should count an open-ended visit when it reaches the engage floor at the window end", () => {
  const a = swLane("a", [[0, 60]]);
  const b = swLane("b", [[100, 102]]);
  assert.deepEqual(swSummary(contextSwitches([a, b], SW_RULES)), [[100, "a", "b", "session"]]);
});

test("should not count a switch when the same lane is refocused after a gap", () => {
  const a = swLane("a", [[0, 60], [120, 200]]);
  assert.deepEqual(contextSwitches([a], SW_RULES), []);
});

test("should not count a switch when a visit is shorter than two seconds", () => {
  const a = swLane("a", [[0, 60], [100, 160]]);
  const b = swLane("b", [[60, 61.9]]);
  assert.deepEqual(contextSwitches([a, b], SW_RULES), []);
});

test("should count a switch when a short visit has a submit", () => {
  const a = swLane("a", [[0, 60]]);
  const b = swLane("b", [[70, 71]], [
    { status: "idle", start: new Date(baseMs).toISOString(), end: new Date(baseMs + 70500).toISOString() },
    { status: "working", start: new Date(baseMs + 70500).toISOString(), end: new Date(baseMs + 90000).toISOString() },
  ]);
  assert.deepEqual(swSummary(contextSwitches([a, b], SW_RULES)), [[70, "a", "b", "session"]]);
});

test("should not count a short visit when its submit happened outside the visit", () => {
  const a = swLane("a", [[0, 60]]);
  const b = swLane("b", [[70, 71]], [
    { status: "idle", start: new Date(baseMs).toISOString(), end: new Date(baseMs + 30000).toISOString() },
    { status: "working", start: new Date(baseMs + 30000).toISOString(), end: new Date(baseMs + 90000).toISOString() },
  ]);
  assert.deepEqual(contextSwitches([a, b], SW_RULES), []);
});

test("should count a resumed switch when the anchor returns after more than ten minutes", () => {
  const a = swLane("a", [[0, 60], [60 + 601, 800]]);
  assert.deepEqual(swSummary(contextSwitches([a], SW_RULES)), [[661, "a", "a", "resumed"]]);
});

test("should not count a resumed switch when the anchor returns after exactly ten minutes", () => {
  const a = swLane("a", [[0, 60], [660, 800]]);
  assert.deepEqual(contextSwitches([a], SW_RULES), []);
});

test("should never count the first engagement", () => {
  const a = swLane("a", [[0, 60]]);
  assert.deepEqual(contextSwitches([a], SW_RULES), []);
  assert.deepEqual(contextSwitches([swLane("a", [[5, 6], [100, 160]])], SW_RULES), []);
});

test("should return no switches when lanes are empty, absent or have no focus", () => {
  assert.deepEqual(contextSwitches([], SW_RULES), []);
  assert.deepEqual(contextSwitches(null, SW_RULES), []);
  assert.deepEqual(contextSwitches([{ session_id: "a", intervals: [] }, swLane("b", [])], SW_RULES), []);
});

test("should ignore unparseable focus spans when finding switches", () => {
  const a = swLane("a", [[0, 60]]);
  a.focus!.push({ start: "nope", end: "nope" });
  const b = swLane("b", [[70, 100]]);
  assert.deepEqual(swSummary(contextSwitches([a, b], SW_RULES)), [[70, "a", "b", "session"]]);
});

test("should order switches by arrival when focus spans are unsorted", () => {
  const a = swLane("a", [[200, 260], [0, 60]]);
  const b = swLane("b", [[100, 160]]);
  assert.deepEqual(swSummary(contextSwitches([b, a], SW_RULES)), [
    [100, "a", "b", "session"], [200, "b", "a", "session"],
  ]);
});

test("should treat overlapping focus spans on one lane as one visit", () => {
  const a = swLane("a", [[0, 1.5], [1, 3]]);
  const b = swLane("b", [[10, 20]]);
  assert.deepEqual(swSummary(contextSwitches([a, b], SW_RULES)), [[10, "a", "b", "session"]]);
});

test("should fall back to default rules when rules are missing", () => {
  const a = swLane("a", [[0, 60], [60 + 601, 800]]);
  assert.deepEqual(swSummary(contextSwitches([a])), [[661, "a", "a", "resumed"]]);
  assert.deepEqual(swSummary(contextSwitches([a], {})), [[661, "a", "a", "resumed"]]);
});

const ARROW_CTX: ArrowContext = {
  laneY: { a: 100, b: 200, c: 300 },
  spanFrom: (key, at) => [at - 100, at - 20],
  spanTo: (key, at) => [at, at + 200],
  x: (ms) => ms,
  t0: 0, t1: 10000,
  halfH: 5,
};
const sw = (at: number, fromLane: string | null, toLane: string | null, reason: string | undefined = "session"): Switch => ({ at, fromLane, toLane, reason });

test("should start at the bottom edge midpoint of the source span when the target lane is below", () => {
  const { arrows } = switchArrows([sw(1000, "a", "b")], ARROW_CTX);
  assert.equal(arrows.length, 1);
  assert.equal(arrows[0].kind, "line");
  assert.deepEqual(arrows[0].points[0], [940, 105]);
});

test("should end at the top edge midpoint of the target span when the target lane is below", () => {
  const { arrows } = switchArrows([sw(1000, "a", "b")], ARROW_CTX);
  assert.deepEqual(arrows[0].points[1], [1100, 195]);
  assert.deepEqual(arrows[0].head[0], [1100, 195]);
});

test("should start at the top edge midpoint of the source span when the target lane is above", () => {
  const { arrows } = switchArrows([sw(1000, "c", "a")], ARROW_CTX);
  assert.deepEqual(arrows[0].points[0], [940, 295]);
});

test("should end at the bottom edge midpoint of the target span when the target lane is above", () => {
  const { arrows } = switchArrows([sw(1000, "c", "a")], ARROW_CTX);
  const pts = arrows[0].points;
  assert.equal(pts.length, 2);
  assert.deepEqual(pts[1], [1100, 105]);
  assert.deepEqual(arrows[0].head[0], [1100, 105]);
});

test("should draw no arrow when the switch returns to the same lane", () => {
  const res = switchArrows([sw(1000, "a", "a", "resumed")], ARROW_CTX);
  assert.deepEqual(res.arrows, []);
  assert.equal(res.total, 0);
});

test("should not count same-lane switches toward the cap", () => {
  const list = [sw(1000, "a", "a", "resumed"), sw(1100, "a", "a", "resumed"), sw(1200, "a", "b"), sw(1300, "a", "b")];
  const res = switchArrows(list, { ...ARROW_CTX, cap: 2 });
  assert.equal(res.capped, false);
  assert.equal(res.arrows.length, 2);
});

test("should drop all arrows when the cap is exceeded", () => {
  const list = [];
  for (let i = 0; i < 5; i++) list.push(sw(1000 + i * 100, "a", "b"));
  const res = switchArrows(list, { ...ARROW_CTX, cap: 4 });
  assert.deepEqual(res.arrows, []);
  assert.equal(res.capped, true);
  assert.equal(res.total, 5);
  assert.equal(switchArrows(list, { ...ARROW_CTX, cap: 5 }).arrows.length, 5);
});

test("should skip the arrow when a lane is missing from the layout", () => {
  const res = switchArrows([sw(1000, "a", "zz"), sw(2000, "zz", "a"), sw(3000, "a", "b")], ARROW_CTX);
  assert.equal(res.arrows.length, 1);
  assert.equal(res.arrows[0].at, 3000);
});

test("should skip the arrow when no earlier focus block exists", () => {
  const res = switchArrows([sw(1000, "a", "b")], { ...ARROW_CTX, spanFrom: () => null });
  assert.deepEqual(res.arrows, []);
});

test("should skip the arrow when no incoming focus block exists", () => {
  const res = switchArrows([sw(1000, "a", "b")], { ...ARROW_CTX, spanTo: () => null });
  assert.deepEqual(res.arrows, []);
});

test("should keep the path finite when both spans have zero length", () => {
  const res = switchArrows([sw(1000, "a", "b")], { ...ARROW_CTX, spanFrom: (k, at) => [at, at], spanTo: (k, at) => [at, at] });
  const { points, head } = res.arrows[0];
  for (const [px, py] of [...points, ...head]) assert.ok(Number.isFinite(px) && Number.isFinite(py));
  assert.deepEqual(points[0], [1000, 105]);
  assert.deepEqual(points[1], [1000, 195]);
});

test("should skip the arrow when both ends are outside the visible range", () => {
  const ctx = { ...ARROW_CTX, t0: 2000, t1: 3000 };
  const res = switchArrows([sw(1000, "a", "b"), sw(2010, "a", "b"), sw(2990, "b", "a"), sw(5000, "a", "b")], ctx);
  assert.deepEqual(res.arrows.map((a) => a.at), [2010, 2990]);
});

test("should not count skipped arrows toward the cap", () => {
  const list = [sw(1000, "a", "zz"), sw(1100, "a", "b"), sw(1200, "a", "b")];
  const res = switchArrows(list, { ...ARROW_CTX, cap: 2 });
  assert.equal(res.capped, false);
  assert.equal(res.arrows.length, 2);
});

test("should end the arrowhead at the target pointing along the line", () => {
  const { arrows } = switchArrows([sw(1000, "a", "b")], ARROW_CTX);
  const [tip, l, r] = arrows[0].head;
  assert.deepEqual(tip, [1100, 195]);
  assert.ok(l[1] < 195 && r[1] < 195);
});

test("should return the whole ruler when nothing covers it", () => {
  assert.deepEqual(rulerSegments(0, 100, []), [[0, 100]]);
  assert.deepEqual(rulerSegments(0, 100, null), [[0, 100]]);
});

test("should leave only the gaps when bars cover parts of the ruler", () => {
  assert.deepEqual(rulerSegments(0, 100, [[60, 80], [10, 30]]), [[0, 10], [30, 60], [80, 100]]);
});

test("should merge overlapping covers and ignore ones outside the ruler", () => {
  assert.deepEqual(rulerSegments(0, 100, [[10, 50], [40, 70], [-20, -5], [120, 130]]), [[0, 10], [70, 100]]);
});

test("should return nothing when the ruler is fully covered", () => {
  assert.deepEqual(rulerSegments(0, 100, [[-5, 105]]), []);
});

test("should skip empty and non-finite covers when computing ruler gaps", () => {
  assert.deepEqual(rulerSegments(0, 100, [[50, 50], [NaN, 70], [20, 10]]), [[0, 100]]);
});

test("should find the last focus span ending at or before the switch when spans follow it", () => {
  const lane = { focus: [{ start: at(0), end: at(1) }, { start: at(2), end: at(3) }, { start: at(5), end: at(6) }] };
  assert.deepEqual(lastFocusSpanBefore(lane, baseMs + 5 * 60000), [baseMs + 2 * 60000, baseMs + 3 * 60000]);
  assert.equal(lastFocusSpanBefore(lane, baseMs - 1), null);
  assert.equal(lastFocusSpanBefore(null, baseMs), null);
});

test("should find the focus span starting at the switch when other spans are near", () => {
  const lane = { focus: [{ start: at(0), end: at(1) }, { start: at(2), end: at(3) }] };
  assert.deepEqual(focusSpanAt(lane, baseMs + 2 * 60000), [baseMs + 2 * 60000, baseMs + 3 * 60000]);
  assert.equal(focusSpanAt(null, baseMs), null);
  assert.equal(focusSpanAt({ focus: [] }, baseMs), null);
});

test("formulaRowsHTML should render operators between terms when an equation has three terms", () => {
  const html = formulaRowsHTML([
    { name: "session", value: "35h 39m" },
    { name: "tool wait", value: "4h 00m", op: "\u2212" },
    { name: "permission", value: "14m", op: "\u2212" },
  ], { name: "useful", value: "31h 26m" });
  assert.equal((html.match(/class="t-op"/g) || []).length, 3);
  assert.equal((html.match(/\u2212/g) || []).length, 2);
  assert.ok(html.includes(">=<"));
  assert.ok(html.indexOf("session") < html.indexOf("tool wait"));
  assert.ok(html.indexOf("permission") < html.indexOf("useful"));
  assert.ok(html.includes("<b>31h 26m</b>"));
});

test("formulaRowsHTML should omit the equation when terms are empty", () => {
  assert.equal(formulaRowsHTML([], { name: "x", value: "1" }), "");
  assert.equal(formulaRowsHTML(null, null), "");
  assert.equal(formulaRowsHTML(undefined), "");
});

test("formulaRowsHTML should escape names and values when they contain markup", () => {
  const html = formulaRowsHTML([
    { name: "<img src=x>", value: "\"a\" & 'b'" },
    { name: "<b>", value: "<script>", op: "+" },
  ], { name: "<i>", value: "</div>" });
  assert.ok(!html.includes("<img"));
  assert.ok(!html.includes("<script"));
  assert.ok(!html.includes("<i>"));
  assert.ok(html.includes("&lt;img src=x&gt;"));
  assert.ok(html.includes("&amp;"));
  assert.ok(html.includes("&lt;/div&gt;"));
});

test("should restore a toggle as on when the stored value is true", () => {
  assert.equal(restoreToggle("true", false), true);
});

test("should restore a toggle as off when the stored value is false", () => {
  assert.equal(restoreToggle("false", true), false);
});

test("should keep the default when the stored value is missing or unknown", () => {
  for (const bad of [null, undefined, "", "1", "TRUE", "yes", "{}", 1, true]) {
    assert.equal(restoreToggle(bad, true), true);
    assert.equal(restoreToggle(bad, false), false);
  }
});

test("should toggle the guide when F1 is pressed whether it is open or closed", () => {
  assert.equal(guideKeyAction("F1", false), "toggle");
  assert.equal(guideKeyAction("F1", true), "toggle");
});

test("should ignore shortcut keys when the guide is open", () => {
  for (const key of ["c", "ArrowLeft", "+", "3", "F", ""]) {
    assert.equal(guideKeyAction(key, true), "ignore");
  }
});

test("should step to the next tab when Tab is pressed in the open guide", () => {
  assert.equal(guideKeyAction("Tab", true, false), "next");
  assert.equal(guideKeyAction("Tab", true), "next");
});

test("should step to the previous tab when Shift+Tab is pressed in the open guide", () => {
  assert.equal(guideKeyAction("Tab", true, true), "prev");
});

test("should pass Tab through when the guide is closed whether Shift is held or not", () => {
  assert.equal(guideKeyAction("Tab", false, false), "pass");
  assert.equal(guideKeyAction("Tab", false, true), "pass");
});

test("should let Escape reach the dialog when the guide is open", () => {
  assert.equal(guideKeyAction("Escape", true), "pass");
});

test("should pass every other key through when the guide is closed", () => {
  for (const key of ["c", "Escape", "Tab", "F2", undefined]) {
    assert.equal(guideKeyAction(key, false), "pass");
  }
});

function wait(fromMin: number, toMin: number) { return { start: at(fromMin), end: at(toMin) }; }
function level(spans: FlightSpan[], min: number) {
  return spans.filter((x) => x.s <= ms(min) && x.e > ms(min)).length;
}

test("aloftFlightSpans should count an agent in a tool wait as aloft but not working", () => {
  const lanes = [{ intervals: [interval("working", ms(0), ms(10))], tool_waits: [wait(4, 6)] }];
  assert.equal(level(aloftFlightSpans(lanes), 5), 1);
  assert.equal(level(workingSpans(lanes), 5), 0);
});

test("aloftFlightSpans should not count an agent waiting on permission as aloft", () => {
  const lanes = [{ intervals: [
    interval("working", ms(0), ms(4)), interval("permission", ms(4), ms(6)), interval("working", ms(6), ms(10)),
  ] }];
  assert.equal(level(aloftFlightSpans(lanes), 5), 0);
  assert.equal(level(aloftFlightSpans(lanes), 2), 1);
});

test("aloftFlightSpans should not count a subagent during its attention wait", () => {
  const lanes = [{
    intervals: [interval("delegating", ms(0), ms(10))],
    subagents: [{ start: at(0), end: at(10), attention: [wait(3, 5)], tool_waits: [wait(6, 8)] }],
  }];
  assert.equal(level(aloftFlightSpans(lanes), 4), 0);
  assert.equal(level(aloftFlightSpans(lanes), 7), 1);
  assert.equal(level(workingSpans(lanes), 7), 0);
});

test("aloftFlightSpans should count a working subagent in both series", () => {
  const lanes = [{
    intervals: [interval("working", ms(0), ms(10))],
    subagents: [{ start: at(2), end: at(8) }],
  }];
  assert.equal(level(aloftFlightSpans(lanes), 5), 2);
  assert.equal(level(workingSpans(lanes), 5), 2);
});

test("aloftFlightSpans should never report fewer aloft agents than working agents at any instant", () => {
  const lanes = [
    {
      intervals: [interval("working", ms(0), ms(20)), interval("permission", ms(20), ms(25))],
      tool_waits: [wait(3, 7), wait(15, 22)],
      subagents: [
        { start: at(2), end: at(18), tool_waits: [wait(4, 9)], attention: [wait(10, 12)] },
        { start: at(5), end: at(30), attention: [wait(5, 8)] },
      ],
    },
    { intervals: [interval("working", ms(1), ms(9))], tool_waits: [wait(2, 3)] },
  ];
  const aloft = aloftFlightSpans(lanes);
  const working = workingSpans(lanes);
  for (let m = 0; m <= 30; m += 0.5) assert.ok(level(working, m) <= level(aloft, m), `at minute ${m}`);
});

test("aloftFlightSpans should skip a suspect subagent and clip a suspect lane at its evidence bound", () => {
  assert.deepEqual(aloftFlightSpans([ghostLaneWithPhantom()]).map((x) => [x.s, x.e]), [[ms(0), ms(60)]]);
});

test("aloftFlightSpans should return no spans when there are no lanes", () => {
  assert.deepEqual(aloftFlightSpans([]), []);
  assert.deepEqual(aloftFlightSpans(null), []);
  assert.deepEqual(aloftFlightSpans([{ intervals: [] }]), []);
});

test("aloftFlightSpans should total session time minus permission wait", () => {
  const lanes = [{
    intervals: [interval("working", ms(0), ms(10)), interval("permission", ms(10), ms(14))],
    subagents: [{ start: at(0), end: at(10), attention: [wait(2, 5)] }],
  }];
  const total = concurrencyProfile(aloftFlightSpans(lanes).map((x) => [x.s, x.e])).integralMs;
  assert.equal(total, (10 + 10 - 3) * 60000);
});

test("should measure agent uptime over aloft time when agents only wait on tools", () => {
  const lanes = [{ intervals: [interval("working", ms(0), ms(10))], tool_waits: [wait(4, 6)] }];
  assert.equal(agentUptimeMs(lanes), 10 * 60000);
  assert.equal(concurrencyProfile(workIntervalsMs(lanes)).activeMs, 8 * 60000);
});

test("should leave permission waits out of agent uptime when no agent is aloft", () => {
  const lanes = [{ intervals: [
    interval("working", ms(0), ms(4)), interval("permission", ms(4), ms(6)), interval("working", ms(6), ms(10)),
  ] }];
  assert.equal(agentUptimeMs(lanes), 8 * 60000);
});

test("should count overlapping agents once when measuring agent uptime", () => {
  const lanes = [{ intervals: [interval("working", ms(0), ms(10))], subagents: [{ start: at(2), end: at(8) }] }];
  assert.equal(agentUptimeMs(lanes), 10 * 60000);
  assert.equal(agentUptimeMs([]), 0);
});

const FIT_H = 3600e3;
const fitWindow = [baseMs, baseMs + 24 * FIT_H];

test("should fit the aloft span into the plot width with a margin when fitting", () => {
  const spans = [{ s: baseMs + 10 * FIT_H, e: baseMs + 12 * FIT_H }, { s: baseMs + 13 * FIT_H, e: baseMs + 14 * FIT_H }];
  const fit = fitAloftSpan(spans, fitWindow[0], fitWindow[1], 1000, 0.03, 60, 1200)!;
  assert.ok(Math.abs(fit.pxPerHour - 235) < 1e-9, "4h span fills 94% of the plot");
  assert.ok(Math.abs(fit.scrollLeft - (12 * 235 - 500)) < 1e-9, "the span centre sits at the plot centre");
});

test("should centre the span when it is narrower than the plot at the minimum zoom", () => {
  const spans = [{ s: baseMs + 11.9 * FIT_H, e: baseMs + 12.1 * FIT_H }];
  const fit = fitAloftSpan(spans, fitWindow[0], fitWindow[1], 1000, 0.03, 60, 1200)!;
  assert.equal(fit.pxPerHour, 1200, "the zoom stops at its limit");
  assert.ok(Math.abs(fit.scrollLeft - (12 * 1200 - 500)) < 1e-9);
});

test("should clamp the scroll offset to the drawn plot when fitting a span near the window edge", () => {
  const spans = [{ s: baseMs, e: baseMs + 2 * FIT_H }];
  const fit = fitAloftSpan(spans, fitWindow[0], fitWindow[1], 1000, 0.03, 60, 1200)!;
  assert.equal(fit.scrollLeft, 0);
});

test("should do nothing when there is no aloft time", () => {
  assert.equal(fitAloftSpan([], fitWindow[0], fitWindow[1], 1000, 0.03, 60, 1200), null);
  assert.equal(fitAloftSpan([{ s: baseMs, e: baseMs }], fitWindow[0], fitWindow[1], 1000, 0.03, 60, 1200), null);
});

test("should hide a topline term when it rounds to zero minutes", () => {
  assert.equal(toplineTermShown(0), false);
  assert.equal(toplineTermShown(29000), false);
  assert.equal(toplineTermShown(30000), true);
  assert.equal(toplineTermShown(NaN), false);
});

test("should not anchor an arrow to a span that does not contain the switch time", () => {
  const lane = { focus: [{ start: at(0), end: at(1) }, { start: at(200), end: at(210) }] };
  assert.equal(focusSpanAt(lane, baseMs + 30 * 60000), null);
  assert.deepEqual(focusSpanAt(lane, baseMs + 60000 + 500), [baseMs, baseMs + 60000]);
  assert.equal(focusSpanAt(lane, baseMs + 60000 + 5000), null);
});

test("should find the incoming span on any lane of a resumed session", () => {
  const first = { session_id: "s", pid: 1, start: at(0), focus: [{ start: at(0), end: at(1) }] };
  const second = { session_id: "s", pid: 2, start: at(10), focus: [{ start: at(11), end: at(13) }] };
  const hit = incomingFocus([first, second], baseMs + 12 * 60000)!;
  assert.deepEqual(hit.span, [baseMs + 11 * 60000, baseMs + 13 * 60000]);
  assert.equal(hit.laneKey, laneInstanceKey(second));
  assert.notEqual(laneInstanceKey(first), laneInstanceKey(second));
  assert.equal(incomingFocus([first, second], baseMs + 6 * 60000), null);
  const out = outgoingFocus([first, second], baseMs + 20 * 60000)!;
  assert.equal(out.laneKey, laneInstanceKey(second));
});

test("should skip the arrow when the source span is older than the excursion limit", () => {
  const old: ArrowContext = { ...ARROW_CTX, t1: 1e7, excursionLimitMs: 600000, spanFrom: (k, atMs) => [atMs - 900000, atMs - 700000] };
  assert.deepEqual(switchArrows([sw(2000000, "a", "b")], old).arrows, []);
  const recent: ArrowContext = { ...ARROW_CTX, t1: 1e7, excursionLimitMs: 600000, spanFrom: (k, atMs) => [atMs - 500000, atMs - 400000] };
  assert.equal(switchArrows([sw(2000000, "a", "b")], recent).arrows.length, 1);
});

test("should place the arrow on the row of the lane that holds the span", () => {
  const ctx: ArrowContext = {
    ...ARROW_CTX,
    laneY: { a: 100, "a|2": 150, b: 200, "b|9": 250 },
    spanFrom: (k, atMs) => ({ span: [atMs - 100, atMs - 20], laneKey: "a|2" }),
    spanTo: (k, atMs) => ({ span: [atMs, atMs + 200], laneKey: "b|9" }),
  };
  const { arrows } = switchArrows([sw(1000, "a", "b")], ctx);
  assert.equal(arrows[0].points[0][1], 155);
  assert.equal(arrows[0].points[1][1], 245);
});

test("should fit when a day is shown for the first time", () => {
  assert.equal(dayViewAction({ isNewDay: true, saved: null, hasAloft: true }), "fit");
});

test("should restore the saved view when the user navigated that day before", () => {
  const saved = { px: 300, scrollLeft: 1200 };
  assert.equal(dayViewAction({ isNewDay: true, saved, hasAloft: true }), "restore");
  assert.equal(dayViewAction({ isNewDay: true, saved, hasAloft: false }), "restore");
});

test("should not refit the live day on refresh", () => {
  assert.equal(dayViewAction({ isNewDay: false, saved: null, hasAloft: true }), "leave");
  assert.equal(dayViewAction({ isNewDay: false, saved: { px: 300, scrollLeft: 0 }, hasAloft: true }), "leave");
});

test("should leave the view alone when the day has no aloft time", () => {
  assert.equal(dayViewAction({ isNewDay: true, saved: null, hasAloft: false }), "leave");
});

function nestedSpan(id: string, pid: number, fromMin: number, toMin: number, parentPid?: number | null): Lane {
  const lane: Lane = { ...laneSpan(id, fromMin, toMin), pid, starttime: 7 };
  if (parentPid != null) lane.parent = { pid: parentPid, starttime: 7 };
  return lane;
}

test("packLanes puts a nested lane on the row right under its parent", () => {
  const rows = packLanes([nestedSpan("A", 1, 0, 30), nestedSpan("B", 2, 5, 40), nestedSpan("N", 3, 10, 20, 1)]);
  assert.deepEqual(idsOf(rows), [["A"], ["N"], ["B"]]);
});

test("packLanes keeps two levels of nesting under each parent", () => {
  const rows = packLanes([nestedSpan("A", 1, 0, 50), nestedSpan("B", 2, 5, 60), nestedSpan("N2", 4, 20, 30, 3), nestedSpan("N1", 3, 10, 40, 1)]);
  assert.deepEqual(idsOf(rows), [["A"], ["N1"], ["N2"], ["B"]]);
});

test("packLanes treats a nested lane as a root when its parent has no lane", () => {
  const rows = packLanes([nestedSpan("A", 1, 0, 30), nestedSpan("N", 3, 10, 20, 99)]);
  assert.deepEqual(idsOf(rows), [["A"], ["N"]]);
});

test("packLanes keeps every lane when parents form a cycle", () => {
  const rows = packLanes([nestedSpan("A", 1, 0, 30, 2), nestedSpan("B", 2, 5, 40, 1)]);
  assert.deepEqual(idsOf(rows).flat().sort(), ["A", "B"]);
});

test("aloftFlightSpans should count an agent as aloft but not working when it is in the waiting status", () => {
  const lanes = [{ intervals: [
    interval("working", ms(0), ms(4)), interval("waiting", ms(4), ms(8)), interval("working", ms(8), ms(10)),
  ] }];
  assert.equal(level(aloftFlightSpans(lanes), 6), 1);
  assert.equal(level(workingSpans(lanes), 6), 0);
  assert.equal(level(aloftFlightSpans(lanes), 2), 1);
  assert.equal(level(aloftFlightSpans(lanes), 9), 1);
});

test("aloftFlightSpans should not count an agent as aloft or working when it is in the scheduled status", () => {
  const lanes = [{ intervals: [
    interval("working", ms(0), ms(4)), interval("scheduled", ms(4), ms(8)), interval("working", ms(8), ms(10)),
  ] }];
  assert.equal(level(aloftFlightSpans(lanes), 6), 0);
  assert.equal(level(workingSpans(lanes), 6), 0);
  assert.equal(level(aloftFlightSpans(lanes), 9), 1);
});

test("agentUptimeMs should include waiting time and leave out scheduled time", () => {
  const lanes = [{ intervals: [
    interval("working", ms(0), ms(2)), interval("waiting", ms(2), ms(5)), interval("scheduled", ms(5), ms(9)),
  ] }];
  assert.equal(agentUptimeMs(lanes), 5 * 60000);
});

test("aloftFlightSpans should count a subagent on top of its lead when the lead is in the waiting status", () => {
  const lanes = [{
    intervals: [interval("waiting", ms(0), ms(10))],
    subagents: [{ start: at(2), end: at(6), attention: [], tool_waits: [] }],
  }];
  assert.equal(level(aloftFlightSpans(lanes), 4), 2);
  assert.equal(level(aloftFlightSpans(lanes), 8), 1);
});

const OPR_RULES = { awayAfterMs: 120000, switchRecoveryMs: 60000, switchFlickerMs: 500, minEngageMs: 15000, switchEngageMs: 2000, excursionLimitMs: 600000 };
const sec = (s: number) => new Date(baseMs + s * 1000).toISOString();
const secSpan = ([a, b]: number[]) => ({ start: sec(a), end: sec(b) });
function opLane(id: string, focus: [number, number][], running: [number, number][], extra?: Lane): Lane {
  return {
    session_id: id, pid: 1, start: sec(0), end: sec(3600),
    intervals: running.map(([a, b]) => ({ start: sec(a), end: sec(b), status: "working" })),
    focus: focus.map(secSpan), ...extra,
  };
}
const sessionCtx = (id: string): OperatorCtx => ({ kind: "session", who: id + ":1", session_id: id });
function operatorRows(parts: any): Operator {
  return {
    contexts: (parts.contexts || []).map(([a, b, ctx]: [number, number, OperatorCtx]) => ({ ...secSpan([a, b]), ctx })),
    switches: (parts.switches || []).map(([at, from, to, reason]: [number, OperatorCtx, OperatorCtx, string]) => ({ at: sec(at), from, to, reason })),
    recovery: (parts.recovery || []).map(secSpan),
    away: (parts.away || []).map(secSpan),
    since: parts.since === undefined ? sec(0) : parts.since,
  };
}
const opSplit = (t: OperatorTime) => ({ promptMs: t.promptMs, refocusMs: t.refocusMs, freeMs: t.freeMs, runningMs: t.runningMs, switches: t.switches });

test("should give the same split when the operator rows hold only agent focus", () => {
  const a = opLane("a", [[0, 300], [700, 900]], [[0, 1000]]);
  const b = opLane("b", [[300, 700]], [[100, 1000]], { pid: 2 });
  const lanes = [a, b];
  const operator = operatorRows({
    contexts: [[0, 300, sessionCtx("a")], [300, 700, sessionCtx("b")], [700, 900, sessionCtx("a")]],
    switches: [[300, sessionCtx("a"), sessionCtx("b"), "session"], [700, sessionCtx("b"), sessionCtx("a"), "session"]],
    recovery: [[300, 360], [700, 760]],
  });
  const fallback = operatorTime({ lanes }, lanes, OPR_RULES);
  const served = operatorTime({ lanes, operator }, lanes, OPR_RULES);
  assert.deepEqual(opSplit(served), opSplit(fallback));
  assert.deepEqual(served.occupied, fallback.occupied);
  assert.deepEqual(served.free, fallback.free);
  assert.equal(served.switches, 2);
});

test("should give the same split when away follows the last input by the away limit", () => {
  const a = opLane("a", [[0, 600]], [[0, 1000]]);
  const data = { lanes: [a], activity: [{ ...secSpan([0, 100]), state: "active" }, { ...secSpan([100, 1000]), state: "idle" }] };
  const operator = operatorRows({ contexts: [[0, 600, sessionCtx("a")]], away: [[220, 1000]] });
  const fallback = operatorTime(data, [a], OPR_RULES);
  const served = operatorTime({ ...data, operator }, [a], OPR_RULES);
  assert.deepEqual(opSplit(served), opSplit(fallback));
  assert.equal(served.promptMs, 220000);
});

test("should keep the fallback path when operator is missing or not an object", () => {
  const a = opLane("a", [[0, 300]], [[0, 1000]]);
  const plain = operatorTime({ lanes: [a] }, [a], OPR_RULES);
  assert.deepEqual(opSplit(operatorTime({ lanes: [a], operator: null }, [a], OPR_RULES)), opSplit(plain));
  assert.deepEqual(opSplit(operatorTime({ lanes: [a], operator: "x" } as unknown as TimelineData, [a], OPR_RULES)), opSplit(plain));
  assert.equal(plain.promptMs, 300000);
});

test("should count no attending time when operator rows are empty", () => {
  const a = opLane("a", [[0, 300]], [[0, 1000]]);
  const t = operatorTime({ lanes: [a], operator: operatorRows({}) }, [a], OPR_RULES)!;
  assert.equal(t.promptMs, 0);
  assert.equal(t.freeMs, 1000000);
});

test("should count project context time as prompting when agents run", () => {
  const a = opLane("a", [], [[0, 1000]]);
  const operator = operatorRows({ contexts: [[100, 400, { kind: "project", project: "/work/a" }]] });
  const t = operatorTime({ lanes: [a], operator }, [a], OPR_RULES)!;
  assert.equal(t.promptMs, 300000);
  assert.equal(t.hasAttention, true);
});

test("should take prompting as engaged time minus recovery when a switch lands in a project", () => {
  const a = opLane("a", [], [[0, 1000]]);
  const proj = { kind: "project", project: "/work/b" };
  const operator = operatorRows({
    contexts: [[100, 400, proj]],
    switches: [[100, sessionCtx("a"), proj, "project"]],
    recovery: [[100, 160]],
  });
  const t = operatorTime({ lanes: [a], operator }, [a], OPR_RULES)!;
  assert.equal(t.refocusMs, 60000);
  assert.equal(t.promptMs, 240000);
});

test("should leave away time out of prompting when the operator reports away", () => {
  const a = opLane("a", [], [[0, 1000]]);
  const operator = operatorRows({ contexts: [[0, 500, sessionCtx("a")]], away: [[200, 300]] });
  const t = operatorTime({ lanes: [a], operator }, [a], OPR_RULES)!;
  assert.equal(t.promptMs, 400000);
  assert.deepEqual(t.present, [[baseMs, baseMs + 200000], [baseMs + 300000, baseMs + 3600000]]);
});

test("should fail open with no away rows when the operator has no input edges", () => {
  const a = opLane("a", [], [[0, 1000]]);
  const t = operatorTime({ lanes: [a], operator: operatorRows({ contexts: [[0, 500, sessionCtx("a")]] }) }, [a], OPR_RULES)!;
  assert.equal(t.promptMs, 500000);
  assert.deepEqual(t.present, [[baseMs, baseMs + 3600000]]);
});

test("should map session contexts to lane ids and leave project contexts without a lane when listing switches", () => {
  const proj = { kind: "project", project: "/work/b" };
  const list = operatorSwitchList([
    { at: sec(50), from: sessionCtx("a"), to: proj, reason: "project" },
    { at: sec(10), from: sessionCtx("a"), to: sessionCtx("b"), reason: "session" },
    { at: sec(90), from: { kind: "session", who: "9:9", session_id: null }, to: sessionCtx("a"), reason: "session" },
  ]);
  assert.deepEqual(list.map((s) => [(s.at - baseMs) / 1000, s.fromLane, s.toLane, s.reason]), [
    [10, "a", "b", "session"], [50, "a", null, "project"], [90, null, "a", "session"],
  ]);
});

test("should list no switches when the operator rows are missing or malformed", () => {
  assert.deepEqual(operatorSwitchList(undefined), []);
  assert.deepEqual(operatorSwitchList([{ at: "bad", from: null, to: null, reason: "session" }]), []);
});

test("should keep a resumed switch in the list and the count but draw no arrow", () => {
  const a = opLane("a", [[0, 100]], [[0, 1000]]);
  const operator = operatorRows({ switches: [[800, sessionCtx("a"), sessionCtx("a"), "resumed"]] });
  const t = operatorTime({ lanes: [a], operator }, [a], OPR_RULES)!;
  assert.equal(t.switches, 1);
  assert.deepEqual(t.switchTimes, [baseMs + 800000]);
  const res = switchArrows([sw(1000, "a", "b", "resumed")], ARROW_CTX);
  assert.deepEqual(res.arrows, []);
  assert.equal(res.total, 0);
});

test("should draw no arrow when a switch goes to or from a project", () => {
  const list = [sw(1000, "a", null, "project"), sw(2000, null, "b", "project")];
  const res = switchArrows(list, ARROW_CTX);
  assert.deepEqual(res.arrows, []);
  assert.equal(res.total, 0);
});

test("should still drop all arrows when more than 600 operator switches are in view", () => {
  const list = [];
  for (let i = 0; i < 601; i++) list.push(sw(1000 + i * 10, "a", "b"));
  const res = switchArrows(list, ARROW_CTX);
  assert.equal(res.capped, true);
  assert.deepEqual(res.arrows, []);
  assert.equal(switchArrows(list.slice(0, 600), ARROW_CTX).arrows.length, 600);
});

test("should count switch reasons in the order sessions projects resumed", () => {
  const list = [
    ...[1, 2, 3].map((i) => sw(i, "a", "b", "session")), sw(4, "a", null, "project"), sw(5, "a", "a", "resumed"),
  ];
  assert.deepEqual(switchReasonCounts(list), { session: 3, project: 1, resumed: 1 });
  assert.equal(switchReasonsLabel({ session: 3, project: 1, resumed: 1 }), "3 sessions · 1 project · 1 resumed");
});

test("should use singular words and skip zero reasons when labelling", () => {
  assert.equal(switchReasonsLabel({ session: 1, project: 0, resumed: 0 }), "1 session");
  assert.equal(switchReasonsLabel({ session: 0, project: 2, resumed: 1 }), "2 projects · 1 resumed");
  assert.equal(switchReasonsLabel({ session: 0, project: 0, resumed: 0 }), "");
  assert.equal(switchReasonsLabel(null), "");
});

test("should ignore unknown switch reasons when counting", () => {
  assert.deepEqual(switchReasonCounts([sw(1, "a", "b", "weird"), sw(2, "a", "b", "session")]), { session: 1, project: 0, resumed: 0 });
});

test("should place reader focus on the attached lane when the context is not agent focus", () => {
  const a = opLane("a", [[0, 100]], [[0, 1000]]);
  const operator = operatorRows({ contexts: [[0, 100, sessionCtx("a")], [100, 250, sessionCtx("a")]] });
  const t = operatorTime({ lanes: [a], operator }, [a], OPR_RULES)!;
  assert.deepEqual([...t.readerFocus.entries()], [[laneInstanceKey(a), [[baseMs + 100000, baseMs + 250000]]]]);
  assert.equal(t.readMs, 150000);
});

test("should place no reader focus when the context is covered by the lane's own focus", () => {
  const a = opLane("a", [[0, 300]], [[0, 1000]]);
  const operator = operatorRows({ contexts: [[0, 300, sessionCtx("a")]] });
  assert.equal(operatorTime({ lanes: [a], operator }, [a], OPR_RULES).readerFocus.size, 0);
});

test("should drop reader slivers under a second when focus edges differ slightly", () => {
  const a = opLane("a", [[0.4, 300]], [[0, 1000]]);
  const operator = operatorRows({ contexts: [[0, 300, sessionCtx("a")]] });
  assert.equal(operatorTime({ lanes: [a], operator }, [a], OPR_RULES).readerFocus.size, 0);
});

test("should put reader focus on the lane instance whose span holds it when a session has two lanes", () => {
  const first = opLane("a", [], [[0, 500]], { pid: 1, start: sec(0), end: sec(500) });
  const second = opLane("a", [], [[600, 1000]], { pid: 2, start: sec(600), end: sec(1000) });
  const operator = operatorRows({ contexts: [[700, 800, sessionCtx("a")]] });
  const t = operatorTime({ lanes: [first, second], operator }, [first, second], OPR_RULES)!;
  assert.deepEqual([...t.readerFocus.keys()], [laneInstanceKey(second)]);
});

test("should ignore reader focus for a context with no matching lane", () => {
  const a = opLane("a", [], [[0, 1000]]);
  const operator = operatorRows({ contexts: [[0, 100, { kind: "session", who: "x:1", session_id: null }], [0, 100, sessionCtx("zz")], [0, 100, { kind: "elsewhere" }]] });
  assert.equal(operatorTime({ lanes: [a], operator }, [a], OPR_RULES).readerFocus.size, 0);
});

test("should count reading inside prompting and leave it out of recovery", () => {
  const a = opLane("a", [], [[0, 1000]]);
  const operator = operatorRows({ contexts: [[0, 200, sessionCtx("a")]], recovery: [[0, 60]] });
  const t = operatorTime({ lanes: [a], operator }, [a], OPR_RULES)!;
  assert.equal(t.promptMs, 140000);
  assert.equal(t.readMs, 140000);
});

test("should resolve a switch to the lane of the process that held the time when a process has several lanes", () => {
  const early = opLane("s1", [], [[0, 500]], { pid: 7, starttime: 70, start: sec(0), end: sec(500) });
  const late = opLane("s2", [], [[500, 1000]], { pid: 7, starttime: 70, start: sec(500), end: sec(1000) })!;
  const other = opLane("o", [], [[0, 1000]], { pid: 8, starttime: 80 });
  const here = { kind: "session", who: "7:70", session_id: "s1" };
  const there = { kind: "session", who: "8:80", session_id: "o" };
  const list = operatorSwitchList([
    { at: sec(100), from: there, to: here, reason: "session" },
    { at: sec(700), from: there, to: here, reason: "session" },
  ], [early, late, other]);
  assert.deepEqual(list.map((s) => [s.fromLane, s.toLane]), [["o", "s1"], ["o", "s2"]]);
});

test("should not call a process's other lane focus reading when a process has several lanes", () => {
  const early = opLane("s1", [[0, 300]], [[0, 500]], { pid: 7, starttime: 70, start: sec(0), end: sec(500) });
  const late = opLane("s2", [[500, 800]], [[500, 1000]], { pid: 7, starttime: 70, start: sec(500), end: sec(1000) })!;
  const here = { kind: "session", who: "7:70", session_id: "s1" };
  const operator = operatorRows({ contexts: [[0, 300, here], [500, 800, here], [850, 950, here]] });
  const t = operatorTime({ lanes: [early, late], operator }, [early, late], OPR_RULES)!;
  assert.deepEqual([...t.readerFocus.entries()], [[laneInstanceKey(late), [[baseMs + 850000, baseMs + 950000]]]]);
});

function straddleLanes() {
  const a = opLane("a", [[0, 300], [700, 900]], [[0, 1000]]);
  const b = opLane("b", [[300, 700]], [[0, 1000]], { pid: 2 });
  return [a, b];
}
function straddleRows(since?: string | null) {
  return operatorRows({
    contexts: [[500, 700, sessionCtx("b")], [700, 900, sessionCtx("a")]],
    switches: [[700, sessionCtx("b"), sessionCtx("a"), "session"]],
    recovery: [[700, 760]],
    since,
  });
}

test("should give the served result when operator rows cover the whole window", () => {
  const lanes = straddleLanes();
  const operator = operatorRows({
    contexts: [[0, 300, sessionCtx("a")], [300, 700, sessionCtx("b")], [700, 900, sessionCtx("a")], [920, 960, sessionCtx("a")]],
    switches: [[300, sessionCtx("a"), sessionCtx("b"), "session"], [700, sessionCtx("b"), sessionCtx("a"), "session"]],
    recovery: [[300, 360], [700, 760]],
    away: [[960, 1000]],
  });
  const atStart = operatorTime({ lanes, operator }, lanes, OPR_RULES);
  const longBefore = operatorTime({ lanes, operator: { ...operator, since: sec(-86400) } }, lanes, OPR_RULES);
  assert.deepEqual(atStart, longBefore);
  assert.equal(atStart.switches, 2);
  assert.equal(atStart.refocusMs, 120000);
  assert.equal(atStart.promptMs, 820000);
  assert.equal(atStart.readMs, 40000);
  assert.deepEqual([...atStart.readerFocus.keys()], [laneInstanceKey(lanes[0])]);
  assert.deepEqual(atStart.present, [[baseMs, baseMs + 960000], [baseMs + 1000000, baseMs + 3600000]]);
});

test("should give the fallback result when operator rows cover none of the window", () => {
  const lanes = straddleLanes();
  const data = { lanes, activity: [{ ...secSpan([0, 600]), state: "active" }, { ...secSpan([600, 3600]), state: "idle" }] };
  const fallback = operatorTime(data, lanes, OPR_RULES);
  const rows = straddleRows(null);
  assert.deepEqual(operatorTime({ ...data, operator: rows }, lanes, OPR_RULES), fallback);
  const { since, ...noSince } = rows;
  assert.deepEqual(operatorTime({ ...data, operator: noSince }, lanes, OPR_RULES), fallback);
  assert.deepEqual(operatorTime({ ...data, operator: { ...rows, since: "garbage" } }, lanes, OPR_RULES), fallback);
  assert.deepEqual(operatorTime({ ...data, operator: { ...rows, since: sec(3600) } }, lanes, OPR_RULES), fallback);
  assert.equal(fallback.switches, 2);
});

test("should take switches from both sides when the window straddles since", () => {
  const lanes = straddleLanes();
  const t = operatorTime({ lanes, operator: straddleRows(sec(500)) }, lanes, OPR_RULES)!;
  assert.deepEqual(t.switchTimes, [baseMs + 300000, baseMs + 700000]);
  assert.deepEqual(t.switchList.map((s) => [s.fromLane, s.toLane]), [["a", "b"], ["b", "a"]]);
  assert.equal(t.switches, 2);
  assert.deepEqual(t.switchReasons, { session: 2, project: 0, resumed: 0 });
  assert.equal(t.refocusMs, 120000);
  assert.equal(t.occupiedMs, 900000);
  assert.equal(t.promptMs, 780000);
  assert.equal(t.freeMs, 100000);
  assert.equal(t.occupiedMs + t.freeMs, t.runningMs);
  assert.equal(t.hasActivity, true);
  assert.equal(t.hasAttention, true);
});

test("should count a switch once when both sides report it at since", () => {
  const lanes = straddleLanes();
  const operator = operatorRows({
    contexts: [[300, 700, sessionCtx("b")], [700, 900, sessionCtx("a")]],
    switches: [[300, sessionCtx("a"), sessionCtx("b"), "session"], [700, sessionCtx("b"), sessionCtx("a"), "session"]],
    recovery: [[300, 360], [700, 760]],
    since: sec(300),
  });
  const t = operatorTime({ lanes, operator }, lanes, OPR_RULES)!;
  assert.deepEqual(t.switchTimes, [baseMs + 300000, baseMs + 700000]);
  assert.equal(t.refocusMs, 120000);
  assert.equal(t.occupiedMs + t.freeMs, t.runningMs);
});

test("should clip a fallback recovery at since when it runs past the boundary", () => {
  const lanes = straddleLanes();
  const t = operatorTime({ lanes, operator: straddleRows(sec(330)) }, lanes, OPR_RULES)!;
  assert.deepEqual(t.switchTimes, [baseMs + 300000, baseMs + 700000]);
  assert.equal(t.refocusMs, 90000);
  assert.equal(t.occupiedMs + t.freeMs, t.runningMs);
});

test("should keep the early span present when the window straddles since and has no activity stream", () => {
  const lanes = straddleLanes();
  const t = operatorTime({ lanes, operator: straddleRows(sec(500)) }, lanes, OPR_RULES)!;
  assert.deepEqual(t.present, [[baseMs, baseMs + 3600000]]);
});

test("should take the early span's presence from activity when the window straddles since", () => {
  const lanes = straddleLanes();
  const data = { lanes, activity: [{ ...secSpan([0, 100]), state: "active" }, { ...secSpan([100, 3600]), state: "idle" }] };
  const operator = { ...straddleRows(sec(500)), away: [secSpan([900, 3600])] };
  const t = operatorTime({ ...data, operator }, lanes, OPR_RULES)!;
  assert.deepEqual(t.present, [[baseMs, baseMs + 220000], [baseMs + 300000, baseMs + 420000], [baseMs + 500000, baseMs + 900000]]);
  assert.equal(t.promptMs, (220000 + 120000 - 60000) + (400000 - 60000));
  assert.equal(t.occupiedMs + t.freeMs, t.runningMs);
});

test("should keep served reader focus only after since when the window straddles since", () => {
  const a = opLane("a", [], [[0, 1000]]);
  const operator = operatorRows({ contexts: [[100, 400, sessionCtx("a")]], since: sec(200) });
  const t = operatorTime({ lanes: [a], operator }, [a], OPR_RULES)!;
  assert.deepEqual([...t.readerFocus.entries()], [[laneInstanceKey(a), [[baseMs + 200000, baseMs + 400000]]]]);
  assert.equal(t.promptMs, 200000);
});

test("should keep labels under their segments when every label fits", () => {
  assert.equal(splitLabelMode([{ needPx: 90, havePx: 300 }, { needPx: 60, havePx: 60 }]), "inline");
});

test("should move labels to one row when any segment is too narrow for its label", () => {
  assert.equal(splitLabelMode([{ needPx: 120, havePx: 400 }, { needPx: 80, havePx: 30 }]), "row");
});

test("should keep inline when there are no labels", () => {
  assert.equal(splitLabelMode([]), "inline");
  assert.equal(splitLabelMode(null), "inline");
});

test("should move labels to a row when a width is not a number", () => {
  assert.equal(splitLabelMode([{ needPx: 50, havePx: NaN }]), "row");
});

const READ_T0 = Date.parse("2026-11-05T10:00:00Z");
const readAt = (ms: number) => new Date(READ_T0 + ms).toISOString();
function readSpan(startMs: number, endMs: number, extra?: Reader): Reader {
  return { start: readAt(startMs), end: readAt(endMs), pid: 7, window: 1, resource: "/c/abc/answer.md", title: "Answer", session_id: "abc", ...extra };
}

test("should label a reader by its title when it has one", () => {
  assert.equal(readerLabel(readSpan(0, 1)), "Answer");
});

test("should label a reader by the page basename when the title is empty", () => {
  assert.equal(readerLabel(readSpan(0, 1, { title: "" })), "answer.md");
  assert.equal(readerLabel(readSpan(0, 1, { title: "", resource: "" })), "reader");
  assert.equal(readerLabel(null), "reader");
});

test("should sum the overlap per page and window when reader spans cross the hovered segment", () => {
  const readers = [
    readSpan(0, 60000),
    readSpan(120000, 180000),
    readSpan(60000, 300000, { window: 2, title: "Plan" }),
    readSpan(0, 600000, { session_id: "other", title: "Elsewhere" }),
  ];
  assert.deepEqual(readersDuring(readers, READ_T0 + 30000, READ_T0 + 150000, "abc"), [
    { label: "Plan", window: 2, ms: 90000 },
    { label: "Answer", window: 1, ms: 60000 },
  ]);
  assert.equal(readersDuring(readers, READ_T0 + 30000, READ_T0 + 150000).length, 3);
});

test("should list no readers when none overlap the segment or the list is missing", () => {
  assert.deepEqual(readersDuring([readSpan(0, 1000)], READ_T0 + 1000, READ_T0 + 2000), []);
  assert.deepEqual(readersDuring(undefined, 0, 1), []);
});

test("should count overlapping reader windows once when totalling a session's reading time", () => {
  const readers = [readSpan(0, 60000), readSpan(30000, 90000, { pid: 8 }), readSpan(0, 999999, { session_id: "other" })];
  assert.equal(laneReadingMs({ session_id: "abc" }, readers), 90000);
  assert.equal(laneReadingMs({ session_id: "none" }, readers), 0);
  assert.equal(laneReadingMs({}, readers), 0);
  assert.equal(laneReadingMs({ session_id: "abc" }, null), 0);
});

test("liveBoardHTML: should draw one chip per session with its tone and selector", () => {
  const html = liveBoardHTML({ up: true, attention: 1, sessions: [
    { selector: "12:34", label: "api fix", tone: "permission", focused: true, dim: false, tooltip: "api fix\npermission" },
    { selector: "56:78", label: "docs", tone: "working", focused: false, dim: true },
  ] });
  assert.match(html, /class="board-chip tone-permission focused" data-selector="12:34"/);
  assert.match(html, /class="board-chip tone-working dim" data-selector="56:78" title="docs"/);
  assert.match(html, /board-attention hot/);
  assert.match(html, /<span class="board-count">1<\/span>/);
});

test("liveBoardHTML: should escape labels and selectors when they hold markup", () => {
  const html = liveBoardHTML({ sessions: [{ selector: "a\"><img>", label: "<b>x</b>", tone: "idle" }] });
  assert.ok(!html.includes("<img>"));
  assert.ok(!html.includes("<b>x</b>"));
  assert.match(html, /data-selector="a&quot;&gt;&lt;img&gt;"/);
});

test("liveBoardHTML: should fall back to a muted tone when the tone is unknown", () => {
  const html = liveBoardHTML({ sessions: [{ selector: "s", label: "l", tone: "onclick=x" }] });
  assert.match(html, /board-chip tone-unknown"/);
});

test("liveBoardHTML: should say why the board is empty when there are no sessions", () => {
  assert.match(liveBoardHTML({ up: true, sessions: [] }), /No sessions/);
  assert.match(liveBoardHTML({ up: false, sessions: [] }), /Switchboard down/);
  assert.match(liveBoardHTML(null), /No sessions/);
  assert.ok(!liveBoardHTML({ attention: 0, sessions: [] }).includes("hot"));
});

test("liveBoardHTML: should skip sessions without a selector", () => {
  const html = liveBoardHTML({ sessions: [{ label: "x" }, null, { selector: "", label: "y" }] });
  assert.ok(!html.includes("board-chip"));
});
