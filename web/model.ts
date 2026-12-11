import type {
  AgentTimelineRoot, BillingPayload, CostedRecord, Interval, Lane, MemoryPayload, MemoryRecord, NameSpan, Operator,
  OperatorCtx, OperatorRow, OperatorSwitch, Reader, Subagent, Summary, TimelineData, TimeSpan,
} from "./types.ts";
import { EXECUTION_PROVIDER_LABELS, modelPrefixes, providerAdapter } from "./providers.ts";

export type Pair = [number, number];
type MaybeLane = Lane | null | undefined;
export type View = "sessions" | "line" | "projects" | "tools";

export interface RouteCost {
  route: string;
  sessions: number;
  apiEquivalentUsd: number | null;
  estimatedBilledUsd: number | null;
}

export interface BillingMismatch {
  client: string;
  expected: string;
  detected: string;
  sessionId: string | null;
}

export interface NormalizedCost {
  apiEquivalentUsd: number | null;
  vendorEstimatedUsd: number | null;
  planCredits: number | null;
  estimatedBilledUsd: number | null;
  status: string;
  coverage: number | null;
  priceKind: string | null;
  pricingProvider: string | null;
  pricingRetrievedAt: string | null;
  pricingAsOf: string | null;
  pricingVersion: string | null;
  pricingVersions: string[];
  pricingSources: string[];
  mixedPricingVersions: boolean;
  vendorStatus: string | null;
  vendorScope: string | null;
  pricedTokens: number;
  unpricedTokens: number;
  pricedToolUnits: number;
  unpricedToolUnits: number;
  unpricedUsageEvents: number;
  unpricedReasons: string[];
}

export interface NameSegment {
  label: string | undefined;
  start: number;
  end: number;
  kind: "lead" | "name";
}

export interface Bar {
  key: string;
  sessionId: string | null;
  pid: number | null | undefined;
  project: string | null;
  agent: string | null;
  start: number;
  end: number;
  segments: NameSegment[];
  lane: Lane;
}

export interface Switch {
  at: number;
  fromLane: string | null;
  toLane: string | null;
  reason: string | null | undefined;
}

export interface FocusHit {
  span: Pair;
  laneKey: string;
}

export interface ArrowContext {
  laneY: Record<string, number>;
  spanFrom: (lane: string, at: number) => Pair | FocusHit | null;
  spanTo: (lane: string, at: number) => Pair | FocusHit | null;
  x: (t: number) => number;
  t0: number;
  t1: number;
  halfH?: number;
  cap?: number;
  excursionLimitMs?: number;
}

export interface Arrow {
  at: number;
  kind: "line";
  dir: "down" | "up";
  reason: string | null | undefined;
  points: Pair[];
  head: Pair[];
}

export interface Arrival {
  at: number;
  until: number;
  unblocks?: number[];
}

export interface SwitchReasons {
  session: number;
  project: number;
  resumed: number;
}

export interface OperatorRules {
  awayAfterMs: number;
  switchRecoveryMs: number;
  switchFlickerMs: number;
  minEngageMs: number;
  switchEngageMs: number;
  excursionLimitMs: number;
}

interface OperatorParts {
  switchList: Switch[];
  ctxRecovery: Pair[];
  attending: Pair[];
  present: Pair[];
  hasActivity: boolean;
  hasAttention: boolean;
  readerFocus: Map<string, Pair[]>;
}

export interface OperatorTime {
  running: Pair[];
  occupied: Pair[];
  free: Pair[];
  runningMs: number;
  freeMs: number;
  occupiedMs: number;
  present: Pair[];
  hasActivity: boolean;
  hasAttention: boolean;
  switches: number;
  switchTimes: number[];
  switchList: Switch[];
  switchReasons: SwitchReasons;
  promptMs: number;
  readMs: number;
  refocusMs: number;
  readerFocus: Map<string, Pair[]>;
  freeFrac: number | null;
}

export interface FlightSpan {
  s: number;
  e: number;
  open: boolean;
}

export interface ConcurrencyProfile {
  points: { t: number; n: number }[];
  maxN: number;
  integralMs: number;
  activeMs: number;
  avgActive: number | null;
}

export interface ProjectPart {
  label: string;
  ms: number;
  startMs: number | null;
  costUsd: number | null;
  sessionId: string | null;
}

export interface ProjectHours {
  project: string;
  ms: number;
  sessions: number;
  costUsd: number | null;
  parts: ProjectPart[];
}

export interface FreeBin {
  label: string;
  fromMs: number;
  toMs: number;
  count: number;
  ms: number;
}

export interface FreeBlockStats {
  count: number;
  totalMs: number;
  medianMs: number | null;
  meanMs: number | null;
  longestMs: number | null;
  deepCount: number;
  deepMs: number;
  deepFrac: number | null;
  fragCount: number;
  fragMs: number;
  blocksMs: number[];
  bins: FreeBin[];
  maxBinCount: number;
}

export interface FreeBucket {
  key: string;
  label: string;
  minMs: number;
  maxMs: number;
  gloss: string;
  note: string;
}

export interface FreeBucketStat extends FreeBucket {
  count: number;
  ms: number;
  frac: number | null;
  blocksMs: number[];
}

interface Sample {
  ts: number;
  agent: number | null;
  tree: number | null;
}

interface MemoryClaim {
  record: MemoryRecord;
  samples: Sample[];
  inferred: boolean;
}

interface Stat {
  peak: number | null;
  avg: number | null;
}

type MemoryFigureKey = "peak_agent_bytes" | "avg_agent_bytes" | "peak_tree_bytes" | "avg_tree_bytes";

export interface MemoryFigures {
  peakAgentBytes: number | null;
  avgAgentBytes: number | null;
  peakTreeBytes: number | null;
  avgTreeBytes: number | null;
  peakSpawnedBytes: number | null;
  avgSpawnedBytes: number | null;
  samples: Sample[];
  clipped: boolean;
}

export interface PressureFigures {
  totalStallUs: number | null;
  stallFraction: number | null;
  minAvailBytes: number | null;
  peakPsiAvg10: number | null;
  samples: number;
  windowMs: number;
}

export interface FormulaTerm {
  name: string;
  value: string;
  op?: string;
}

export interface TokenCounts {
  responses?: number;
  output?: number;
  inputFresh?: number;
  cacheCreation?: number;
  cacheRead?: number;
  peakTurnInput?: number;
}

export interface TokenReport {
  main?: TokenCounts | null;
  sidechain?: TokenCounts | null;
  byModel?: Record<string, TokenCounts>;
}

export interface TokenTotals {
  responses: number;
  output: number;
  billedInput: number;
  cacheRead: number;
  cacheCreation: number;
  inputFresh: number;
  peakContext: number;
  delegatedOutput: number;
  delegatedResponses: number;
  models: { model: string; label: string; output: number; billedInput: number }[];
}

export interface ScaleGeometry {
  plotW: number;
  fit: number;
  effective: number;
  canZoomOut: boolean;
  canZoomIn: boolean;
  atFit: boolean;
}

export interface SummaryLike {
  name?: string | null;
  description?: string;
  tasks?: unknown;
  summary?: string;
}

export interface RankedWait {
  category: string;
  ms: number;
  runs: number;
  longest: unknown[];
  pct: number;
}

export function laneIdentity(lane: MaybeLane): string {
  if (lane && lane.session_id) return lane.session_id;
  if (lane && lane.pid != null) return "pid:" + lane.pid;
  return "?";
}

// Must match the server's flag key, which is also a filename.
export function laneFlagKey(lane: MaybeLane): string {
  if (!lane) return "";
  const stem = sanitizeKey(lane.session_id || "") || "session";
  const ms = Date.parse(lane.start);
  return stem + "__" + (isFinite(ms) ? ms : 0);
}

function sanitizeKey(s: unknown): string {
  return String(s).replace(/[^A-Za-z0-9.-]/g, "-").replace(/^-+|-+$/g, "");
}

export function rawSessionId(lane: MaybeLane): string | null {
  if (!lane || !lane.session_id) return null;
  const id = lane.session_id;
  if (lane.provider && id.startsWith(lane.provider + ":")) {
    return id.slice(lane.provider.length + 1);
  }
  return id;
}

export function laneProvider(lane: MaybeLane): string {
  if (!lane) return "";
  const agent = String(lane.agent || "").toLowerCase();
  if (providerAdapter(agent)) return agent;
  return String(lane.provider || agent || "").toLowerCase();
}

export function providerLabel(provider: string | null | undefined): string {
  const id = String(provider || "").toLowerCase();
  if (!id) return "";
  const adapter = providerAdapter(id);
  if (adapter && adapter.label) return adapter.label;
  return id.charAt(0).toUpperCase() + id.slice(1);
}

export function billingProviderLabel(lane: MaybeLane): string {
  if (!lane) return "";
  const client = providerLabel(laneProvider(lane));
  const gateway = String(lane.gateway || (lane.billing_identity && lane.billing_identity.gateway) || "").toLowerCase();
  if (gateway) return `${client} via ${EXECUTION_PROVIDER_LABELS[gateway] || providerLabel(gateway)}`;
  let raw = String(
    lane.execution_provider ||
    (lane.billing_identity && lane.billing_identity.execution_provider) ||
    ""
  ).toLowerCase();
  if (!raw && Array.isArray(lane.pricing_groups)) {
    const providers = [...new Set(lane.pricing_groups
      .map((group) => group && group.identity && group.identity.execution_provider)
      .filter((provider): provider is string => typeof provider === "string" && !!provider)
      .map((provider) => provider.toLowerCase()))];
    if (providers.length > 1) return client ? `${client} via multiple providers` : "Multiple providers";
    if (providers.length === 1) raw = providers[0];
  }
  if (!raw) return client;
  const execution = EXECUTION_PROVIDER_LABELS[raw] || providerLabel(raw);
  if (!client || client.toLowerCase() === execution.toLowerCase()) return execution;
  return `${client} via ${execution}`;
}

export function routeCosts(lanes: Lane[] | null | undefined): RouteCost[] {
  const rows = new Map<string, { route: string; apiEquivalentUsd: number; estimatedBilledUsd: number; hasAPI: boolean; hasBilled: boolean; sessions: number }>();
  for (const lane of lanes || []) {
    const groups = Array.isArray(lane.pricing_groups) && lane.pricing_groups.length
      ? lane.pricing_groups : [lane];
    const seen = new Set();
    for (const group of groups) {
      const route = String((group.identity && group.identity.billing_route) || lane.billing_route ||
        (lane.billing_identity && lane.billing_identity.billing_route) || "unknown").toLowerCase();
      const cost = normalizedCost(group);
      const row = rows.get(route) || { route, apiEquivalentUsd: 0, estimatedBilledUsd: 0, hasAPI: false, hasBilled: false, sessions: 0 };
      if (!seen.has(route)) { row.sessions++; seen.add(route); }
      if (cost.apiEquivalentUsd != null) { row.apiEquivalentUsd += cost.apiEquivalentUsd; row.hasAPI = true; }
      if (cost.estimatedBilledUsd != null) { row.estimatedBilledUsd += cost.estimatedBilledUsd; row.hasBilled = true; }
      rows.set(route, row);
    }
  }
  return [...rows.values()].map((row) => ({
    route: row.route, sessions: row.sessions,
    apiEquivalentUsd: row.hasAPI ? row.apiEquivalentUsd : null,
    estimatedBilledUsd: row.hasBilled ? row.estimatedBilledUsd : null,
  })).sort((a, b) => a.route.localeCompare(b.route));
}

export function billingMismatches(lanes: Lane[] | null | undefined, expectations: BillingPayload | null | undefined): BillingMismatch[] {
  const mismatches = [];
  for (const lane of lanes || []) {
    const client = laneProvider(lane);
    const expected = expectations && expectations[client] && expectations[client].expected_route;
    if (!expected) continue;
    const groups = Array.isArray(lane.pricing_groups) && lane.pricing_groups.length
      ? lane.pricing_groups : [lane];
    const routes = new Set(groups.map((group) => String((group.identity && group.identity.billing_route) ||
      lane.billing_route || "").toLowerCase()).filter((route) => route && route !== "unknown"));
    for (const detected of routes) {
      if (detected !== expected) mismatches.push({ client, expected, detected, sessionId: rawSessionId(lane) });
    }
  }
  return mismatches;
}

export function normalizedCost(record: CostedRecord | null | undefined): NormalizedCost {
  const obj = record || {};
  const raw = [obj.cost, obj.cost_estimate]
    .find((candidate) => candidate && typeof candidate === "object" && candidate.legacy !== true) || null;
  const vendorCandidate = obj.vendor_usage && obj.vendor_usage.cost && typeof obj.vendor_usage.cost === "object"
    ? obj.vendor_usage.cost
    : null;
  const vendor = vendorCandidate && vendorCandidate.legacy !== true ? vendorCandidate : null;
  const finite = (v: unknown) => Number.isFinite(v) ? v : null;
  const apiEquivalentUsd = raw ? finite(raw.api_equivalent_usd) : null;
  const status = String(
    (raw && (raw.status || raw.cost_status)) || "unknown"
  ).toLowerCase();
  const sources = raw && Array.isArray(raw.pricing_sources)
    ? raw.pricing_sources.filter((v): v is string => typeof v === "string" && !!v)
    : [];
  if (raw && typeof raw.pricing_source === "string" && raw.pricing_source && !sources.includes(raw.pricing_source)) {
    sources.push(raw.pricing_source);
  }
  const versions = raw && Array.isArray(raw.pricing_versions)
    ? raw.pricing_versions.filter((v): v is string => typeof v === "string" && !!v)
    : [];
  if (raw && typeof raw.pricing_version === "string" && raw.pricing_version && raw.pricing_version !== "mixed" && !versions.includes(raw.pricing_version)) {
    versions.push(raw.pricing_version);
  }
  return {
    apiEquivalentUsd,
    vendorEstimatedUsd: raw && finite(raw.vendor_estimated_usd) != null
      ? finite(raw.vendor_estimated_usd)
      : (vendor ? finite(vendor.vendor_estimated_usd) : null),
    planCredits: raw && finite(raw.plan_credits) != null
      ? finite(raw.plan_credits)
      : (vendor ? finite(vendor.plan_credits) : null),
    estimatedBilledUsd: raw && finite(raw.estimated_billed_usd) != null
      ? finite(raw.estimated_billed_usd)
      : (vendor ? finite(vendor.estimated_billed_usd) : null),
    status,
    coverage: raw ? finite(raw.coverage) : null,
    priceKind: raw && (raw.pricing_kind || raw.price_kind)
      ? String(raw.pricing_kind || raw.price_kind)
      : null,
    pricingProvider: raw && raw.pricing_provider ? String(raw.pricing_provider) : null,
    pricingRetrievedAt: raw && raw.pricing_retrieved_at ? String(raw.pricing_retrieved_at) : null,
    pricingAsOf: raw && (raw.pricing_effective_at || raw.pricing_as_of)
      ? String(raw.pricing_effective_at || raw.pricing_as_of)
      : null,
    pricingVersion: raw && raw.pricing_version ? String(raw.pricing_version) : null,
    pricingVersions: versions,
    pricingSources: sources,
    mixedPricingVersions: raw ? raw.mixed_pricing_versions === true : false,
    vendorStatus: vendor && vendor.status ? String(vendor.status).toLowerCase() : null,
    vendorScope: obj.vendor_usage && obj.vendor_usage.scope ? String(obj.vendor_usage.scope) : null,
    pricedTokens: raw && Number.isFinite(raw.priced_tokens) ? raw.priced_tokens : 0,
    unpricedTokens: raw && Number.isFinite(raw.unpriced_tokens) ? raw.unpriced_tokens : 0,
    pricedToolUnits: raw && Number.isFinite(raw.priced_tool_units) ? raw.priced_tool_units : 0,
    unpricedToolUnits: raw && Number.isFinite(raw.unpriced_tool_units) ? raw.unpriced_tool_units : 0,
    unpricedUsageEvents: raw && Number.isInteger(raw.unpriced_events)
      ? raw.unpriced_events
      : (raw && Number.isInteger(raw.unpriced_usage_events) ? raw.unpriced_usage_events : 0),
    unpricedReasons: raw && Array.isArray(raw.unpriced_reasons)
      ? raw.unpriced_reasons.filter((v): v is string => typeof v === "string" && !!v)
      : [],
  };
}

export function apiEquivalentCost(record: CostedRecord | null | undefined): number | null {
  return normalizedCost(record).apiEquivalentUsd;
}

export function costCoveragePercent(cost: { coverage?: number | null } | null | undefined): number | null {
  if (!cost || !Number.isFinite(cost.coverage)) return null;
  return Math.round(Math.max(0, Math.min(1, cost.coverage)) * 100);
}

export function providerLegend(lanes: Lane[] | null | undefined): { provider: string; label: string; count: number }[] {
  const list = lanes || [];
  const counts = new Map<string, number>();
  for (const lane of list) {
    const provider = laneProvider(lane);
    if (!provider) continue;
    counts.set(provider, (counts.get(provider) || 0) + 1);
  }
  const explicitlyIdentified = list.some((lane) => !!(lane.provider || lane.data_provider));
  if (counts.size === 0 || (counts.size === 1 && !explicitlyIdentified)) return [];
  return [...counts.keys()].sort().map((provider) => ({
    provider,
    label: providerLabel(provider),
    count: counts.get(provider) as number,
  }));
}

function rootMatchesLane(root: AgentTimelineRoot | null | undefined, lane: MaybeLane): boolean {
  if (!root || !lane) return false;
  const rootProvider = String(root.provider || "").toLowerCase();
  if (rootProvider && rootProvider !== laneProvider(lane)) return false;

  const rootID = root.session_id || null;
  const laneID = lane.session_id || null;
  if (rootID && laneID) {
    if (rootID === laneID || rootID === rawSessionId(lane)) return true;
    if (lane.provider && laneID === lane.provider + ":" + rootID) return true;
    return false;
  }
  return !rootID && !laneID && root.pid != null && lane.pid != null && root.pid === lane.pid;
}

function agentTimelineSpans(root: AgentTimelineRoot | null | undefined, childNoun: string): Subagent[] {
  const out = [];
  for (const node of (root && root.nodes) || []) {
    if (!node || !node.thread_id) continue;
    for (const span of node.activity || []) {
      const start = Date.parse(span && span.start), end = Date.parse(span && span.end);
      if (!(Number.isFinite(start) && Number.isFinite(end) && end > start)) continue;
      out.push({
        agent_type: node.nickname || node.role || childNoun,
        tool_use_id: node.thread_id,
        nickname: node.nickname || "",
        role: node.role || "",
        parent_thread_id: node.parent_thread_id || "",
        depth: node.depth || 1,
        runtime: node.runtime || "unknown",
        attention_state: node.attention_state || "none",
        lifecycle: node.lifecycle || "unknown",
        attention: (node.attention || []).map((wait) => ({ ...wait })),
        start: span.start,
        end: span.end,
        suspect: !!span.suspect,
        suspect_reason: span.suspect_reason || "",
        canonical_agent: true,
      });
    }
  }
  return out;
}

function childSpanKey(span: Subagent | null | undefined): string {
  return [span && span.tool_use_id, span && span.start, span && span.end].join("\u0000");
}

export function adaptProviderTimeline<T extends TimelineData | null | undefined>(data: T): T {
  if (!data || typeof data !== "object") return data;
  const lanes = (data.lanes || []).map((lane) => ({ ...lane }));
  const providerKinds = new Set(lanes.map(laneProvider).filter(Boolean));
  if (providerKinds.size > 1 || [...providerKinds].some((kind) => providerAdapter(kind)?.tagLanes)) {
    for (const lane of lanes) lane.data_provider = laneProvider(lane);
  }
  const roots = (data.agent_timeline && data.agent_timeline.roots) || [];

  for (let i = 0; i < lanes.length; i++) {
    const lane = lanes[i];
    const adapter = providerAdapter(laneProvider(lane));
    if (!adapter || adapter.children !== "agent_timeline") continue;
    const root = roots.find((candidate) => rootMatchesLane(candidate, lane));
    if (!root) continue;
    const existing = (lane.subagents || []).map((child) => ({ ...child }));
    const seen = new Set(existing.map(childSpanKey));
    const canonical = agentTimelineSpans(root, adapter.childNoun || "agent").filter((child) => {
      const key = childSpanKey(child);
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
    if (!canonical.length) continue;
    lane.subagents = [...existing, ...canonical];
  }
  return { ...data, lanes };
}

export function leadLabel(lane: MaybeLane): string {
  if (!lane) return "";
  if (lane.project_full) return lane.project_full;
  if (lane.project) return lane.project;
  const labels = lane.labels || [];
  const first = labels[0];
  if (labels.length && first && typeof first === "object" && first.label) return first.label;
  return "";
}

function parseSpan(s: NameSpan): { label: string | undefined; start: number; end: number } {
  return { label: s.label, start: Date.parse(s.start), end: Date.parse(s.end) };
}

export function nameSegments(lane: Lane): NameSegment[] {
  const laneStart = Date.parse(lane.start);
  const laneEnd = Date.parse(lane.end);
  const spans = (lane.names || [])
    .map(parseSpan)
    .filter((s) => isFinite(s.start) && isFinite(s.end) && s.end > s.start)
    .sort((a, b) => a.start - b.start);
  const lead = leadLabel(lane);

  if (!spans.length) {
    if (isFinite(laneStart) && isFinite(laneEnd) && laneEnd > laneStart) {
      return [{ label: lead, start: laneStart, end: laneEnd, kind: "lead" }];
    }
    return [];
  }

  const segs: NameSegment[] = [];
  if (isFinite(laneStart) && spans[0].start > laneStart) {
    segs.push({ label: lead, start: laneStart, end: spans[0].start, kind: "lead" });
  }
  for (const s of spans) {
    segs.push({ label: s.label, start: s.start, end: s.end, kind: "name" });
  }
  const lastEnd = spans[spans.length - 1].end;
  if (isFinite(laneEnd) && laneEnd > lastEnd) segs[segs.length - 1].end = laneEnd;
  return segs;
}

export function buildBar(lane: Lane): Bar {
  return {
    key: laneIdentity(lane),
    sessionId: lane.session_id || null,
    pid: lane.pid,
    project: lane.project || null,
    agent: lane.agent || null,
    start: Date.parse(lane.start),
    end: Date.parse(lane.end),
    segments: nameSegments(lane),
    lane: lane,
  };
}

export function buildBars(lanes: Lane[] | null | undefined): Bar[] {
  return (lanes || []).map(buildBar);
}

export function spanInefficiency(lane: Lane, segStartMs: number, segEndMs: number): number | null {
  const dur = segEndMs - segStartMs;
  if (!(dur > 0)) return null;
  const WAITING = new Set(["idle", "scheduled", "suspended"]);
  let waited = 0;
  for (const iv of (lane.intervals || [])) {
    if (!WAITING.has(iv.status)) continue;
    const s = Math.max(segStartMs, Date.parse(iv.start));
    const e = Math.min(segEndMs, Date.parse(iv.end));
    if (e > s) waited += e - s;
  }
  return waited / dur;
}

export const FLICKER_MS = 5000;

// The same set app.js gates the running union on.
const RUNNING_STATUSES = new Set(["working", "delegating", "dormant", "waiting"]);

export function deflickerIntervals(intervals: Interval[] | null | undefined, minMs?: number): Interval[] {
  const src = intervals || [];
  if (src.length < 3) return src.slice();
  const floor = Number.isFinite(minMs) ? minMs : FLICKER_MS;

  const ms = src.map((iv) => ({ s: Date.parse(iv.start), e: Date.parse(iv.end) }));
  const usable = (i: number) => Number.isFinite(ms[i].s) && Number.isFinite(ms[i].e) && ms[i].e >= ms[i].s;

  const out = [];
  for (let i = 0; i < src.length; i++) {
    const iv = src[i];
    const blip = iv.status === "idle"
      && i > 0 && i < src.length - 1
      && usable(i) && usable(i - 1) && usable(i + 1)
      && ms[i].e - ms[i].s < floor
      && RUNNING_STATUSES.has(src[i - 1].status)
      && RUNNING_STATUSES.has(src[i + 1].status);
    if (!blip) { out.push({ status: iv.status, start: iv.start, end: iv.end, ...(iv.underlying ? { underlying: iv.underlying } : {}) }); continue; }
    out[out.length - 1].end = iv.end;
  }

  const merged = [];
  for (const iv of out) {
    const prev = merged[merged.length - 1];
    if (prev && prev.status === iv.status && prev.underlying === iv.underlying && prev.end === iv.start) { prev.end = iv.end; continue; }
    merged.push(iv);
  }
  return merged;
}

export function shownStatus(iv: Interval): string {
  return iv.status === "suspended" && iv.underlying ? iv.underlying : iv.status;
}

export function collapsedStatus<T>(status: T, showSubagents: boolean): T | "working" {
  if (showSubagents) return status;
  return status === "delegating" || status === "dormant" ? "working" : status;
}

export function deflickerLanes<T extends Lane | null | undefined>(lanes: T[] | null | undefined, minMs?: number): T[] {
  return (lanes || []).map((lane) => {
    if (!lane || !lane.intervals || lane.intervals.length < 3) return lane;
    const intervals = deflickerIntervals(lane.intervals, minMs);
    return intervals.length === lane.intervals.length ? lane : { ...lane, intervals };
  });
}

// presentPairs must be sorted, disjoint [startMs, endMs] pairs.
export function presenceSplitMs(startMs: number, endMs: number, presentPairs: Pair[] | null | undefined): { s: number; e: number; away: boolean }[] {
  if (!(Number.isFinite(startMs) && Number.isFinite(endMs) && endMs > startMs)) return [];
  const pieces = [];
  let cursor = startMs;
  for (const [ps, pe] of presentPairs || []) {
    if (pe <= cursor) continue;
    if (ps >= endMs) break;
    if (ps > cursor) {
      pieces.push({ s: cursor, e: ps, away: true });
      cursor = ps;
    }
    const covered = Math.min(pe, endMs);
    if (covered > cursor) {
      pieces.push({ s: cursor, e: covered, away: false });
      cursor = covered;
    }
    if (cursor >= endMs) break;
  }
  if (cursor < endMs) pieces.push({ s: cursor, e: endMs, away: true });
  return pieces;
}

export function awayIdleMs(lane: MaybeLane, presentPairs: Pair[] | null | undefined): number {
  if (presentPairs == null) return 0;
  const cut = suspectSinceMs(lane);
  let total = 0;
  for (const iv of (lane && lane.intervals) || []) {
    if (iv.status !== "idle") continue;
    const span = clipSpanMs(Date.parse(iv.start), Date.parse(iv.end), cut);
    if (!span) continue;
    for (const p of presenceSplitMs(span[0], span[1], presentPairs)) {
      if (p.away) total += p.e - p.s;
    }
  }
  return total;
}

export function switchArrivals(focusSpans: TimeSpan[] | null | undefined, flickerMs: number): number[] {
  return (focusSpans || [])
    .map((f): Pair => [Date.parse(f.start), Date.parse(f.end)])
    .filter(([s, e]) => isFinite(s) && isFinite(e) && e - s >= flickerMs)
    .map(([s]) => s)
    .sort((a, b) => a - b);
}

// A visit engages when it is long enough or holds a submit; unengaged visits and gaps cost nothing.
export function contextSwitches(lanes: Lane[] | null | undefined, rules?: { switch_engage_ms?: number; excursion_limit_ms?: number } | null): Switch[] {
  const engageMs = rules && isFinite(rules.switch_engage_ms) ? rules.switch_engage_ms as number : 2000;
  const limitMs = rules && isFinite(rules.excursion_limit_ms) ? rules.excursion_limit_ms as number : 600000;
  const visits = [];
  for (const lane of lanes || []) {
    const key = laneIdentity(lane);
    const unblocks = laneUnblocks(lane && lane.intervals);
    const spans = ((lane && lane.focus) || [])
      .map((f): Pair => [Date.parse(f.start), Date.parse(f.end)])
      .filter(([s, e]) => isFinite(s) && isFinite(e) && e > s)
      .sort((a, b) => a[0] - b[0]);
    const merged: Pair[] = [];
    for (const [s, e] of spans) {
      const last = merged[merged.length - 1];
      if (last && s <= last[1]) last[1] = Math.max(last[1], e);
      else merged.push([s, e]);
    }
    for (const [s, e] of merged) {
      const engaged = e - s >= engageMs || unblocks.some((u) => u >= s && u < e);
      visits.push({ key, s, e, engaged });
    }
  }
  visits.sort((a, b) => a.s - b.s || a.e - b.e);

  const out = [];
  let anchor = null, anchorLastEnd = 0;
  for (const v of visits) {
    if (!v.engaged) {
      if (v.key === anchor) anchorLastEnd = Math.max(anchorLastEnd, v.e);
      continue;
    }
    if (anchor == null) {
      anchor = v.key;
    } else if (v.key !== anchor) {
      out.push({ at: v.s, fromLane: anchor, toLane: v.key, reason: "session" });
      anchor = v.key;
    } else if (v.s - anchorLastEnd > limitMs) {
      out.push({ at: v.s, fromLane: anchor, toLane: v.key, reason: "resumed" });
    }
    anchorLastEnd = v.e;
  }
  return out;
}

export function lastFocusSpanBefore(lane: MaybeLane, atMs: number): Pair | null {
  let best: Pair | null = null;
  for (const f of (lane && lane.focus) || []) {
    const s = Date.parse(f.start), e = Date.parse(f.end);
    if (!isFinite(s) || !isFinite(e) || e > atMs) continue;
    if (best == null || e > best[1]) best = [s, e];
  }
  return best;
}

const FOCUS_AT_TOLERANCE_MS = 1000;

export function focusSpanAt(lane: MaybeLane, atMs: number): Pair | null {
  let best: Pair | null = null;
  for (const f of (lane && lane.focus) || []) {
    const s = Date.parse(f.start), e = Date.parse(f.end);
    if (!isFinite(s) || !isFinite(e)) continue;
    if (atMs < s - FOCUS_AT_TOLERANCE_MS || atMs >= e + FOCUS_AT_TOLERANCE_MS) continue;
    if (best == null || Math.abs(s - atMs) < Math.abs(best[0] - atMs)) best = [s, e];
  }
  return best;
}

export function laneInstanceKey(lane: MaybeLane): string {
  return laneIdentity(lane) + "|" + (lane && lane.pid != null ? lane.pid : "") + "|" + (lane && lane.start != null ? lane.start : "");
}

export function incomingFocus(lanes: Lane[] | null | undefined, atMs: number): FocusHit | null {
  let best: FocusHit | null = null;
  for (const lane of lanes || []) {
    const span = focusSpanAt(lane, atMs);
    if (span && (best == null || Math.abs(span[0] - atMs) < Math.abs(best.span[0] - atMs))) best = { span, laneKey: laneInstanceKey(lane) };
  }
  return best;
}

export function outgoingFocus(lanes: Lane[] | null | undefined, atMs: number): FocusHit | null {
  let best: FocusHit | null = null;
  for (const lane of lanes || []) {
    const span = lastFocusSpanBefore(lane, atMs);
    if (span && (best == null || span[1] > best.span[1])) best = { span, laneKey: laneInstanceKey(lane) };
  }
  return best;
}

export function rulerSegments(y1: number, y2: number, covers: Pair[] | null | undefined): Pair[] {
  const sorted = (covers || []).filter((c) => isFinite(c[0]) && isFinite(c[1]) && c[1] > c[0]).sort((a, b) => a[0] - b[0]);
  const out: Pair[] = [];
  let cur = y1;
  for (const [a, b] of sorted) {
    if (b <= cur) continue;
    if (a >= y2) break;
    if (a > cur) out.push([cur, a]);
    cur = b;
  }
  if (cur < y2) out.push([cur, y2]);
  return out;
}

export function switchArrows(switches: Switch[] | null | undefined, ctx: ArrowContext): { arrows: Arrow[]; capped: boolean; total: number } {
  const { laneY, spanFrom, spanTo, x, t0, t1 } = ctx;
  const halfH = isFinite(ctx.halfH) ? ctx.halfH as number : 0;
  const cap = isFinite(ctx.cap) ? ctx.cap as number : 600;
  const head = 4;
  const arrows: Arrow[] = [];
  for (const s of switches || []) {
    if (s.reason === "resumed" || s.fromLane == null || s.toLane == null) continue;
    const fromHit = spanFrom(s.fromLane, s.at), toHit = spanTo(s.toLane, s.at);
    if (!fromHit || !toHit) continue;
    const from = Array.isArray(fromHit) ? fromHit : fromHit.span;
    const to = Array.isArray(toHit) ? toHit : toHit.span;
    const yFrom = laneY[Array.isArray(fromHit) ? s.fromLane : fromHit.laneKey];
    const yTo = laneY[Array.isArray(toHit) ? s.toLane : toHit.laneKey];
    if (!isFinite(yFrom) || !isFinite(yTo)) continue;
    if (isFinite(ctx.excursionLimitMs) && s.at - from[1] > (ctx.excursionLimitMs as number)) continue;
    const fromMs = (from[0] + from[1]) / 2, toMs = (to[0] + to[1]) / 2;
    if (!isFinite(fromMs) || !isFinite(toMs)) continue;
    const inView = (t: number) => t >= t0 && t <= t1;
    if (!inView(fromMs) && !inView(toMs)) continue;
    if (s.fromLane === s.toLane) continue;
    const x1 = x(fromMs), x2 = x(toMs);
    const kind = "line";
    const dir = yTo > yFrom ? "down" : "up";
    const sign = dir === "down" ? 1 : -1;
    const points: Pair[] = [[x1, yFrom + sign * halfH], [x2, yTo - sign * halfH]];
    const tip = points[points.length - 1];
    let tail = points[points.length - 2];
    for (let i = points.length - 2; i >= 0; i--) {
      tail = points[i];
      if (tail[0] !== tip[0] || tail[1] !== tip[1]) break;
    }
    let dx = tip[0] - tail[0], dy = tip[1] - tail[1];
    const len = Math.hypot(dx, dy);
    if (len === 0) { dx = 1; dy = 0; } else { dx /= len; dy /= len; }
    const bx = tip[0] - dx * head, by = tip[1] - dy * head;
    const arrowhead: Pair[] = [tip, [bx - dy * head / 2, by + dx * head / 2], [bx + dy * head / 2, by - dx * head / 2]];
    arrows.push({ at: s.at, kind, dir, reason: s.reason, points, head: arrowhead });
  }
  if (arrows.length > cap) return { arrows: [], capped: true, total: arrows.length };
  return { arrows, capped: false, total: arrows.length };
}

// A submit shows up as a lane going to working from a status that was not running.
export function laneUnblocks(intervals: Interval[] | null | undefined): number[] {
  const running = new Set(["working", "delegating", "dormant", "waiting"]);
  const out = [];
  let prev: string | null = null;
  for (const iv of intervals || []) {
    const t = Date.parse(iv.start);
    if (isFinite(t) && iv.status === "working" && !running.has(prev ?? "")) out.push(t);
    prev = iv.status;
  }
  return out.sort((a, b) => a - b);
}

// Recovery runs recoveryMs after each switch, or until the first submit to the focused lane.
export function switchRecoveries(arrivals: Arrival[] | null | undefined, recoveryMs: number): Pair[] {
  const sorted = [...(arrivals || [])].sort((a, b) => a.at - b.at);
  const out: Pair[] = [];
  for (const { at, until, unblocks } of sorted.slice(1)) {
    let end = at + recoveryMs;
    const submit = (unblocks || []).find((u) => u >= at && u < Math.min(end, until));
    if (submit != null) end = submit;
    if (end > at) out.push([at, end]);
  }
  return out;
}

export function spansToMs(spans: TimeSpan[] | null | undefined): Pair[] {
  return (spans || [])
    .map((s): Pair => [Date.parse(s.start), Date.parse(s.end)])
    .filter(([a, b]) => isFinite(a) && isFinite(b) && b > a);
}
export function unionMs(pairs: Pair[]): Pair[] {
  if (!pairs.length) return [];
  const a = pairs.slice().sort((x, y) => x[0] - y[0]);
  const out: Pair[] = [[a[0][0], a[0][1]]];
  for (let i = 1; i < a.length; i++) {
    const last = out[out.length - 1];
    if (a[i][0] > last[1]) out.push([a[i][0], a[i][1]]);
    else if (a[i][1] > last[1]) last[1] = a[i][1];
  }
  return out;
}
export function intersectMs(A: Pair[], B: Pair[]): Pair[] {
  const out: Pair[] = [];
  for (const [as, ae] of A) for (const [bs, be] of B) {
    const s = Math.max(as, bs), e = Math.min(ae, be);
    if (e > s) out.push([s, e]);
  }
  return unionMs(out);
}
export function subtractMs(A: Pair[], B: Pair[]): Pair[] {
  const a = unionMs(A), b = unionMs(B);
  if (!b.length) return a;
  const out: Pair[] = [];
  for (let [s, e] of a) {
    let cur = s;
    for (const [bs, be] of b) {
      if (be <= cur) continue;
      if (bs >= e) break;
      if (bs > cur) out.push([cur, Math.min(bs, e)]);
      cur = Math.max(cur, be);
      if (cur >= e) break;
    }
    if (cur < e) out.push([cur, e]);
  }
  return out;
}

const READER_MIN_MS = 1000;

function sumMs(pairs: Pair[]): number {
  return pairs.reduce((a, [s, e]) => a + (e - s), 0);
}

function processKey(lane: MaybeLane): string | null {
  return lane && lane.pid != null && lane.starttime != null ? `${lane.pid}:${lane.starttime}` : null;
}

// A process can hold several lanes, so the lane that held the time is the one whose span covers it.
function operatorLanesOf(ctx: OperatorCtx | null | undefined, lanes: Lane[] | null | undefined): Lane[] {
  if (!ctx || ctx.kind !== "session") return [];
  const mine = ctx.who ? (lanes || []).filter((lane) => processKey(lane) === ctx.who) : [];
  if (mine.length) return mine;
  return ctx.session_id ? (lanes || []).filter((lane) => laneIdentity(lane) === ctx.session_id) : [];
}

function laneHolding(group: Lane[], atMs: number): Lane {
  return group.find((lane) => Date.parse(lane.start) <= atMs && atMs < Date.parse(lane.end)) || group[group.length - 1];
}

// Only a session context with a matching lane has a lane; projects and strangers have none.
export function operatorSwitchList(rows: (OperatorSwitch | null | undefined)[] | null | undefined, lanes?: Lane[] | null): Switch[] {
  const side = (ctx: OperatorCtx | null | undefined, at: number) => {
    if (!ctx || ctx.kind !== "session") return null;
    const group = operatorLanesOf(ctx, lanes);
    return group.length ? laneIdentity(laneHolding(group, at)) : ctx.session_id || null;
  };
  return (Array.isArray(rows) ? rows : [])
    .map((row) => {
      const at = Date.parse(row && row.at);
      return { at, fromLane: side(row && row.from, at), toLane: side(row && row.to, at), reason: row && row.reason };
    })
    .filter((s) => isFinite(s.at))
    .sort((a, b) => a.at - b.at);
}

export function switchReasonCounts(list: ({ reason?: string | null } | null | undefined)[] | null | undefined): SwitchReasons {
  const out = { session: 0, project: 0, resumed: 0 };
  for (const s of list || []) {
    if (s && Object.prototype.hasOwnProperty.call(out, s.reason as keyof SwitchReasons)) out[s.reason as keyof SwitchReasons]++;
  }
  return out;
}

export function switchReasonsLabel(counts: Partial<SwitchReasons> | null | undefined): string {
  if (!counts) return "";
  const parts = [];
  if (counts.session) parts.push(`${counts.session} session${counts.session === 1 ? "" : "s"}`);
  if (counts.project) parts.push(`${counts.project} project${counts.project === 1 ? "" : "s"}`);
  if (counts.resumed) parts.push(`${counts.resumed} resumed`);
  return parts.join(" · ");
}

// Reader focus is session context time that the lane's own agent focus does not cover.
function operatorReaderFocus(contexts: OperatorRow[] | null | undefined, lanes: Lane[]): Map<string, Pair[]> {
  const out = new Map<string, Pair[]>();
  for (const row of contexts || []) {
    const group = operatorLanesOf(row.ctx, lanes);
    if (!group.length) continue;
    const own = unionMs(group.flatMap((lane) => spansToMs(lane.focus)));
    for (const piece of subtractMs(spansToMs([row]), own)) {
      if (piece[1] - piece[0] < READER_MIN_MS) continue;
      const key = laneInstanceKey(laneHolding(group, piece[0]));
      if (!out.has(key)) out.set(key, []);
      out.get(key)?.push(piece);
    }
  }
  for (const [key, pairs] of out) out.set(key, unionMs(pairs));
  return out;
}

export function readerLabel(reader: Reader | null | undefined): string {
  if (reader && reader.title) return reader.title;
  const path = (reader && reader.resource) || "";
  return path.split("/").filter(Boolean).pop() || "reader";
}

// Pages read during [s, e], one entry per page and window, longest first; sessionId narrows to one session.
export function readersDuring(readers: Reader[] | null | undefined, s: number, e: number, sessionId?: string | null): { label: string; window: number | undefined; ms: number }[] {
  const byPage = new Map<string, { label: string; window: number | undefined; ms: number }>();
  for (const r of readers || []) {
    if (sessionId != null && r.session_id !== sessionId) continue;
    const a = Math.max(s, Date.parse(r.start)), b = Math.min(e, Date.parse(r.end));
    if (!(b > a)) continue;
    const label = readerLabel(r), key = `${label}\u0000${r.window}`;
    const seen = byPage.get(key) || { label, window: r.window, ms: 0 };
    seen.ms += b - a;
    byPage.set(key, seen);
  }
  return [...byPage.values()].sort((p, q) => q.ms - p.ms);
}

export function laneReadingMs(lane: MaybeLane, readers: Reader[] | null | undefined): number {
  const id = lane && lane.session_id;
  if (!id) return 0;
  const pairs = (readers || []).filter((r) => r.session_id === id).map((r): Pair => [Date.parse(r.start), Date.parse(r.end)]);
  return sumMs(unionMs(pairs.filter(([s, e]) => isFinite(s) && isFinite(e) && e > s)));
}

// Labels sit under their segments unless any one is too narrow for its text.
export function splitLabelMode(labels: { needPx: number; havePx: number }[] | null | undefined): "row" | "inline" {
  return (labels || []).some((l) => !(l.needPx <= l.havePx)) ? "row" : "inline";
}

function operatorServedParts(served: Operator, lanes: Lane[], focusSpans: TimeSpan[]): OperatorParts {
  const switchList = operatorSwitchList(served.switches, lanes);
  const ctxRecovery = unionMs(spansToMs(served.recovery));
  const away = unionMs(spansToMs(served.away));
  const contexts = (served.contexts || []).filter((row) => row && row.ctx && (row.ctx.kind === "session" || row.ctx.kind === "project"));
  const engagedCtx = unionMs(spansToMs(contexts));
  const attending = subtractMs(engagedCtx, away);
  const edges = lanes.flatMap((lane) => [Date.parse(lane.start), Date.parse(lane.end)]).concat(away.flat()).filter(isFinite);
  const present = edges.length ? subtractMs([[Math.min(...edges), Math.max(...edges)]], away) : [];
  return {
    switchList, ctxRecovery, attending, present,
    hasActivity: true,
    hasAttention: focusSpans.length > 0 || engagedCtx.length > 0,
    readerFocus: operatorReaderFocus(contexts, lanes),
  };
}

function operatorFallbackParts(data: TimelineData | null | undefined, lanes: Lane[], rules: OperatorRules, focusPairs: Pair[], focusSpans: TimeSpan[]): OperatorParts {
  const engaged = unionMs(focusPairs);
  const switchStarts = switchArrivals(focusSpans, rules.switchFlickerMs);
  const switchList = contextSwitches(lanes, {
    switch_engage_ms: rules.switchEngageMs, excursion_limit_ms: rules.excursionLimitMs,
  });
  const lanesByKey = new Map<string | null, Lane[]>();
  for (const lane of lanes) {
    const key = laneIdentity(lane);
    if (!lanesByKey.has(key)) lanesByKey.set(key, []);
    lanesByKey.get(key)?.push(lane);
  }
  const arrivals = switchList.map(({ at, toLane }) => {
    const group = lanesByKey.get(toLane) || [];
    let until = Infinity;
    const unblocks: number[] = [];
    for (const lane of group) {
      const visit = (lane.focus || []).find((f) => Date.parse(f.start) <= at && at < Date.parse(f.end));
      if (visit) until = until === Infinity ? Date.parse(visit.end) : Math.max(until, Date.parse(visit.end));
      unblocks.push(...laneUnblocks(lane.intervals));
    }
    return { at, until, unblocks: unblocks.sort((p, q) => p - q) };
  });
  // switchRecoveries skips its first arrival, so a placeholder goes first.
  const ctxRecovery = unionMs(switchRecoveries([{ at: -Infinity, until: -Infinity, unblocks: [] }, ...arrivals], rules.switchRecoveryMs));

  const active = spansToMs(((data && data.activity) || []).filter((a) => a.state === "active"));
  const haveActivityStream = ((data && data.activity) || []).length > 0;
  const present = unionMs([
    ...active.map(([s, e]): Pair => [s, e + rules.awayAfterMs]),
    ...(haveActivityStream ? switchStarts.map((t): Pair => [t, t + rules.awayAfterMs]) : []),
  ]);
  const attending = present.length ? intersectMs(engaged, present) : engaged;
  return {
    switchList, ctxRecovery, attending, present,
    hasActivity: haveActivityStream,
    hasAttention: focusSpans.length > 0,
    readerFocus: new Map(),
  };
}

// Takes switches, recovery and away from data.operator from operator.since on, and from focus and activity before it.
export function operatorTime(data: TimelineData | null | undefined, lanes: Lane[], rules: OperatorRules): OperatorTime {
  const runPairs: Pair[] = [], focusPairs: Pair[] = [], focusSpans: TimeSpan[] = [];
  for (const lane of lanes) {
    const cut = suspectSinceMs(lane);
    for (const iv of lane.intervals || []) {
      if (!RUNNING_STATUSES.has(iv.status)) continue;
      const span = clipSpanMs(Date.parse(iv.start), Date.parse(iv.end), cut);
      if (span) runPairs.push(span);
    }
    for (const f of lane.focus || []) {
      const s = Date.parse(f.start), e = Date.parse(f.end);
      if (!(isFinite(s) && isFinite(e) && e > s)) continue;
      focusSpans.push(f);
      if (e - s >= rules.minEngageMs) focusPairs.push([s, e]);
    }
  }
  const running = unionMs(runPairs);
  const raw = data && data.operator;
  const served = raw && typeof raw === "object" && !Array.isArray(raw) ? raw : null;
  const since = served ? Date.parse(served.since) : NaN;
  const laneStarts = lanes.map((lane) => Date.parse(lane.start)).filter(isFinite);
  const laneEnds = lanes.map((lane) => Date.parse(lane.end)).filter(isFinite);
  const firstMs = laneStarts.length ? Math.min(...laneStarts) : Infinity;
  const lastMs = laneEnds.length ? Math.max(...laneEnds) : -Infinity;

  let parts: OperatorParts;
  if (!isFinite(since)) parts = operatorFallbackParts(data, lanes, rules, focusPairs, focusSpans);
  else if (since <= firstMs) parts = operatorServedParts(served as Operator, lanes, focusSpans);
  else if (since >= lastMs) parts = operatorFallbackParts(data, lanes, rules, focusPairs, focusSpans);
  else {
    // Rows cover only from since, so earlier time comes from focus and activity.
    const before: Pair[] = [[-Infinity, since]], after: Pair[] = [[since, Infinity]];
    const early = operatorFallbackParts(data, lanes, rules, focusPairs, focusSpans);
    const late = operatorServedParts(served as Operator, lanes, focusSpans);
    const readerFocus = new Map<string, Pair[]>();
    for (const [key, pairs] of late.readerFocus) {
      const kept = intersectMs(pairs, after);
      if (kept.length) readerFocus.set(key, kept);
    }
    parts = {
      switchList: [...early.switchList.filter((sw) => sw.at < since), ...late.switchList.filter((sw) => sw.at >= since)],
      ctxRecovery: unionMs([...intersectMs(early.ctxRecovery, before), ...intersectMs(late.ctxRecovery, after)]),
      attending: unionMs([...intersectMs(early.attending, before), ...intersectMs(late.attending, after)]),
      present: unionMs([
        ...(early.hasActivity ? intersectMs(early.present, before) : [[firstMs, since] as Pair]),
        ...intersectMs(late.present, after),
      ]),
      hasActivity: true,
      hasAttention: early.hasAttention || late.hasAttention,
      readerFocus,
    };
  }
  const { switchList, ctxRecovery, attending, present, hasActivity, hasAttention, readerFocus } = parts;

  const occupiedAll = unionMs([...ctxRecovery, ...attending]);
  const occupied = intersectMs(occupiedAll, running);
  const free = subtractMs(running, occupiedAll);
  const runningMs = sumMs(running);
  const freeMs = sumMs(free);

  // The three parts are disjoint and sum to runningMs; recovery wins its overlap with attending.
  const recoverSpans = intersectMs(ctxRecovery, running);
  const promptSpans = subtractMs(intersectMs(attending, running), ctxRecovery);
  const reading = unionMs([...readerFocus.values()].flat());
  return {
    running, occupied, free,
    runningMs, freeMs,
    occupiedMs: sumMs(occupied),
    // hasActivity false means no evidence you left, so consumers must fail open.
    present,
    hasActivity,
    hasAttention,
    switches: switchList.length,
    switchTimes: switchList.map((sw) => sw.at),
    switchList,
    switchReasons: switchReasonCounts(switchList),
    promptMs: sumMs(promptSpans),
    readMs: sumMs(intersectMs(reading, promptSpans)),
    refocusMs: sumMs(recoverSpans),
    readerFocus,
    freeFrac: runningMs > 0 ? freeMs / runningMs : null,
  };
}

function packRows(lanes: Lane[] | null | undefined): Lane[][] {
  const bounded = [], unbounded = [];
  for (const lane of lanes || []) {
    const s = Date.parse(lane.start), e = Date.parse(lane.end);
    if (isFinite(s) && isFinite(e)) bounded.push({ lane, s, e });
    else unbounded.push(lane);
  }
  bounded.sort((a, b) => a.s - b.s || a.e - b.e);

  const rows = [];
  const rowEnds = [];
  for (const { lane, s, e } of bounded) {
    let r = -1;
    for (let i = 0; i < rowEnds.length; i++) {
      if (rowEnds[i] <= s) { r = i; break; }
    }
    if (r === -1) { rows.push([lane]); rowEnds.push(e); }
    else { rows[r].push(lane); rowEnds[r] = e; }
  }
  for (const lane of unbounded) rows.push([lane]);
  return rows;
}

export function packLanes(lanes: Lane[] | null | undefined): Lane[][] {
  const own = (l: Lane) => (l.pid != null && l.starttime != null ? l.pid + ":" + l.starttime : null);
  const outer = (l: Lane) => (l.parent && l.parent.pid != null ? l.parent.pid + ":" + l.parent.starttime : null);
  const all = lanes || [];
  const present = new Set(all.map(own).filter(Boolean));
  const nested = (l: Lane) => outer(l) !== null && present.has(outer(l)) && outer(l) !== own(l);
  let waiting = all.filter(nested);
  const out: Lane[][] = [];
  const emit = (row: Lane[]) => {
    out.push(row);
    const keys = new Set(row.map(own).filter(Boolean));
    const kids = waiting.filter((l) => keys.has(outer(l)));
    if (kids.length === 0) return;
    waiting = waiting.filter((l) => !kids.includes(l));
    for (const kidRow of packRows(kids)) emit(kidRow);
  };
  for (const row of packRows(all.filter((l) => !nested(l)))) emit(row);
  for (const row of packRows(waiting)) out.push(row);
  return out;
}

function withoutWaitsMs(s: number, e: number, waits: TimeSpan[] | null | undefined): Pair[] {
  const cuts = (waits || [])
    .map((w): Pair => [Date.parse(w.start), Date.parse(w.end)])
    .filter(([a, b]) => isFinite(a) && isFinite(b) && b > a)
    .sort((x, y) => x[0] - y[0]);
  const out: Pair[] = [];
  let cur = s;
  for (const [a, b] of cuts) {
    if (b <= cur) continue;
    if (a >= e) break;
    if (a > cur) out.push([cur, a]);
    cur = Math.max(cur, b);
  }
  if (cur < e) out.push([cur, e]);
  return out;
}

export function workingSpans(lanes: Lane[] | null | undefined): FlightSpan[] {
  const out = [];
  for (const lane of lanes || []) {
    const cut = suspectSinceMs(lane);
    let laneLast = -Infinity;
    for (const iv of lane.intervals || []) {
      const e = Date.parse(iv.end);
      if (isFinite(e) && e > laneLast) laneLast = e;
    }
    for (const iv of lane.intervals || []) {
      if (iv.status !== "working") continue;
      const span = clipSpanMs(Date.parse(iv.start), Date.parse(iv.end), cut);
      if (!span) continue;
      for (const [s, e] of withoutWaitsMs(span[0], span[1], lane.tool_waits)) out.push({ s, e, open: e >= laneLast });
    }
    for (const sa of lane.subagents || []) {
      if (sa.suspect) continue;
      const span = clipSpanMs(Date.parse(sa.start), Date.parse(sa.end), cut);
      if (!span) continue;
      const held = [...(sa.tool_waits || []), ...(sa.attention || [])];
      for (const [s, e] of withoutWaitsMs(span[0], span[1], held)) out.push({ s, e, open: e >= laneLast });
    }
  }
  return out;
}

export function aloftFlightSpans(lanes: Lane[] | null | undefined): FlightSpan[] {
  const out = [];
  for (const lane of lanes || []) {
    const cut = suspectSinceMs(lane);
    let laneLast = -Infinity;
    for (const iv of lane.intervals || []) {
      const e = Date.parse(iv.end);
      if (isFinite(e) && e > laneLast) laneLast = e;
    }
    for (const iv of lane.intervals || []) {
      if (iv.status !== "working" && iv.status !== "waiting") continue;
      const span = clipSpanMs(Date.parse(iv.start), Date.parse(iv.end), cut);
      if (!span) continue;
      out.push({ s: span[0], e: span[1], open: span[1] >= laneLast });
    }
    for (const sa of lane.subagents || []) {
      if (sa.suspect) continue;
      const span = clipSpanMs(Date.parse(sa.start), Date.parse(sa.end), cut);
      if (!span) continue;
      for (const [s, e] of withoutWaitsMs(span[0], span[1], sa.attention)) out.push({ s, e, open: e >= laneLast });
    }
  }
  return out;
}

export function workIntervalsMs(lanes: Lane[] | null | undefined): Pair[] {
  return workingSpans(lanes).map((x): Pair => [x.s, x.e]);
}

export function agentUptimeMs(lanes: Lane[] | null | undefined): number {
  return concurrencyProfile(aloftFlightSpans(lanes).map((x): Pair => [x.s, x.e])).activeMs;
}

const LIVE_TAIL_MS = 60 * 1000;

export function alignLiveTail(spans: FlightSpan[] | null | undefined, nowMs: number, isLiveWindow: boolean): { intervals: Pair[]; tail: { t: number; n: number } | null } {
  const all = spans || [];
  const plain = all.map((x): Pair => [x.s, x.e]);
  if (!isLiveWindow) return { intervals: plain, tail: null };

  const fresh = (x: FlightSpan) => x.open && nowMs - x.e <= LIVE_TAIL_MS;
  let t = -Infinity;
  for (const x of all) if (fresh(x) && x.e > t) t = x.e;
  if (!isFinite(t)) return { intervals: plain, tail: null };

  const intervals = all.map((x): Pair => (fresh(x) ? [x.s, Math.max(x.e, t)] : [x.s, x.e]));
  let n = 0;
  for (const [s, e] of intervals) if (s <= t && e >= t) n++;
  return n > 0 ? { intervals, tail: { t, n } } : { intervals: plain, tail: null };
}

// points[k].n holds on [points[k].t, points[k + 1].t); integralMs is agent-ms, activeMs the union length.
export function concurrencyProfile(intervals: Pair[] | null | undefined): ConcurrencyProfile {
  const events: Pair[] = [];
  for (const [s, e] of (intervals || [])) { events.push([s, 1]); events.push([e, -1]); }
  events.sort((a, b) => a[0] - b[0]);

  const points = [];
  let level = 0, i = 0, maxN = 0;
  while (i < events.length) {
    const t = events[i][0];
    let delta = 0;
    while (i < events.length && events[i][0] === t) { delta += events[i][1]; i++; }
    level += delta;
    if (level > maxN) maxN = level;
    points.push({ t, n: level });
  }

  let integralMs = 0, activeMs = 0;
  for (let k = 0; k < points.length - 1; k++) {
    const dt = points[k + 1].t - points[k].t;
    integralMs += points[k].n * dt;
    if (points[k].n >= 1) activeMs += dt;
  }
  return {
    points, maxN, integralMs, activeMs,
    avgActive: activeMs > 0 ? integralMs / activeMs : null,
  };
}

export function graphAwareAttention(summary: Summary | null | undefined, lanes: Lane[] | null | undefined): { attention_union: number; attention_per_session: number; attention_fanout: number } {
  const base = summary || {};
  const hasCanonical = (lanes || []).some((lane) =>
    (lane.subagents || []).some((child) => child.canonical_agent));
  if (!hasCanonical) {
    return {
      attention_union: base.attention_union || 0,
      attention_per_session: base.attention_per_session || 0,
      attention_fanout: base.attention_fanout || 0,
    };
  }
  const profile = concurrencyProfile(workIntervalsMs(lanes));
  let perSessionMs = 0;
  for (const lane of lanes || []) {
    perSessionMs += concurrencyProfile(workIntervalsMs([lane])).activeMs;
  }
  return {
    attention_union: profile.activeMs * 1e6,
    attention_per_session: perSessionMs * 1e6,
    attention_fanout: profile.integralMs * 1e6,
  };
}

function sessionPartLabel(lane: MaybeLane): string {
  const names = (lane && lane.names) || [];
  for (let i = names.length - 1; i >= 0; i--) {
    const label = names[i] && names[i].label;
    if (label) return label;
  }
  return leadLabel(lane) || "session";
}

export function projectHoursMs(lanes: Lane[] | null | undefined): ProjectHours[] {
  const totals = new Map<string, { ms: number; cost: number; hasCost: boolean; parts: ProjectPart[] }>();
  for (const lane of lanes || []) {
    const cut = suspectSinceMs(lane);
    let laneMs = 0;
    for (const iv of lane.intervals || []) {
      if (iv.status !== "working") continue;
      const span = clipSpanMs(Date.parse(iv.start), Date.parse(iv.end), cut);
      if (!span) continue;
      for (const [s, e] of withoutWaitsMs(span[0], span[1], lane.tool_waits)) laneMs += e - s;
    }
    for (const sa of lane.subagents || []) {
      if (sa.suspect) continue;
      const span = clipSpanMs(Date.parse(sa.start), Date.parse(sa.end), cut);
      if (!span) continue;
      for (const [s, e] of withoutWaitsMs(span[0], span[1], sa.tool_waits)) laneMs += e - s;
    }
    if (laneMs <= 0) continue;
    const project = lane.project_full || lane.project || "(no project)";
    const start = Date.parse(lane.start);
    const cost = apiEquivalentCost(lane);
    const acc = totals.get(project) || { ms: 0, cost: 0, hasCost: false, parts: [] };
    acc.ms += laneMs;
    if (cost != null) { acc.cost += cost; acc.hasCost = true; }
    acc.parts.push({
      label: sessionPartLabel(lane), ms: laneMs,
      startMs: isFinite(start) ? start : null,
      costUsd: cost, sessionId: rawSessionId(lane),
    });
    totals.set(project, acc);
  }
  return [...totals]
    .map(([project, acc]) => ({
      project, ms: acc.ms, sessions: acc.parts.length,
      costUsd: acc.hasCost ? acc.cost : null,
      parts: acc.parts.sort((a, b) => {
        const as = a.startMs == null ? Infinity : a.startMs;
        const bs = b.startMs == null ? Infinity : b.startMs;
        return as - bs || a.label.localeCompare(b.label);
      }),
    }))
    .sort((a, b) => b.ms - a.ms || a.project.localeCompare(b.project));
}

export function suspectSinceMs(lane: MaybeLane): number | null {
  if (!lane || !lane.suspect || !lane.suspect_since) return null;
  const ms = Date.parse(lane.suspect_since);
  return Number.isFinite(ms) ? ms : null;
}

// Must agree with the server-side clip on every boundary.
export function clipSpanMs(startMs: number, endMs: number, cutMs: number | null | undefined): Pair | null {
  if (!Number.isFinite(startMs) || !Number.isFinite(endMs)) return null;
  let end = endMs;
  if (cutMs != null) {
    if (startMs >= cutMs) return null;
    if (end > cutMs) end = cutMs;
  }
  if (!(end > startMs)) return null;
  return [startMs, end];
}

export function laneActiveMs(lane: MaybeLane): number {
  const cut = suspectSinceMs(lane);
  let total = 0;
  for (const iv of (lane && lane.intervals) || []) {
    const span = clipSpanMs(Date.parse(iv.start), Date.parse(iv.end), cut);
    if (span) total += span[1] - span[0];
  }
  return total;
}

export function suspectTailMs(lane: Lane): Pair | null {
  const cut = suspectSinceMs(lane);
  if (cut == null) return null;
  const end = Date.parse(lane.end);
  if (!Number.isFinite(end) || end <= cut) return null;
  return [cut, end];
}

const FREE_BLOCK_EDGES = [0, 60e3, 5 * 60e3, 15 * 60e3, 30 * 60e3, 60 * 60e3, Infinity];
const FREE_BLOCK_LABELS = ["<1m", "1–5m", "5–15m", "15–30m", "30–60m", "1h+"];

export const FREE_BLOCK_DEEP_MS = 15 * 60e3;

export const FREE_BLOCK_FRAG_MS = 5 * 60e3;

export function freeBlockStats(pairs: (Pair | null | undefined)[] | null | undefined): FreeBlockStats {
  const blocks = [];
  for (const p of pairs || []) {
    if (!p) continue;
    const s = p[0], e = p[1];
    if (!Number.isFinite(s) || !Number.isFinite(e) || !(e > s)) continue;
    blocks.push(e - s);
  }
  const bins = FREE_BLOCK_LABELS.map((label, i) => ({
    label, fromMs: FREE_BLOCK_EDGES[i], toMs: FREE_BLOCK_EDGES[i + 1], count: 0, ms: 0,
  }));
  if (!blocks.length) {
    return {
      count: 0, totalMs: 0, medianMs: null, meanMs: null, longestMs: null,
      deepCount: 0, deepMs: 0, deepFrac: null, fragCount: 0, fragMs: 0,
      blocksMs: [], bins, maxBinCount: 0,
    };
  }
  blocks.sort((a, b) => a - b);
  let totalMs = 0, deepMs = 0, deepCount = 0, fragMs = 0, fragCount = 0, maxBinCount = 0;
  for (const ms of blocks) {
    totalMs += ms;
    if (ms >= FREE_BLOCK_DEEP_MS) { deepMs += ms; deepCount++; }
    if (ms < FREE_BLOCK_FRAG_MS) { fragMs += ms; fragCount++; }
    for (let i = 0; i < bins.length; i++) {
      if (ms >= bins[i].fromMs && ms < bins[i].toMs) { bins[i].count++; bins[i].ms += ms; break; }
    }
  }
  for (const b of bins) if (b.count > maxBinCount) maxBinCount = b.count;
  const mid = blocks.length >> 1;
  const medianMs = blocks.length % 2 ? blocks[mid] : (blocks[mid - 1] + blocks[mid]) / 2;
  return {
    count: blocks.length, totalMs, medianMs, meanMs: totalMs / blocks.length,
    longestMs: blocks[blocks.length - 1],
    deepCount, deepMs, deepFrac: totalMs > 0 ? deepMs / totalMs : null,
    fragCount, fragMs,
    blocksMs: blocks.slice().reverse(),
    bins, maxBinCount,
  };
}

export const FREE_BUCKETS = [
  { key: "clear", label: "1h+",    minMs: 60 * 60e3,    maxMs: Infinity,
    gloss: "a long run", note: "agents ran an hour or more without you" },
  { key: "block", label: "15m–1h", minMs: FREE_BLOCK_DEEP_MS, maxMs: 60 * 60e3,
    gloss: "a solid stretch", note: "agents ran a quarter hour or more without you" },
  { key: "look",  label: "5–15m",  minMs: FREE_BLOCK_FRAG_MS, maxMs: FREE_BLOCK_DEEP_MS,
    gloss: "a short stretch", note: "agents needed you again within a quarter hour" },
  { key: "gap",   label: "<5m",    minMs: 0,            maxMs: FREE_BLOCK_FRAG_MS,
    gloss: "a gap", note: "agents needed you again within minutes" },
];

export function freeBucketStats(blocksMs: (number | null | undefined)[] | null | undefined): { buckets: FreeBucketStat[]; totalMs: number } {
  const out: FreeBucketStat[] = FREE_BUCKETS.map((b) => ({ ...b, count: 0, ms: 0, frac: null, blocksMs: [] }));
  let totalMs = 0;
  for (const ms of blocksMs || []) {
    if (!Number.isFinite(ms) || !(ms > 0)) continue;
    const b = out.find((x) => ms >= x.minMs && ms < x.maxMs) || out[out.length - 1];
    b.count++;
    b.ms += ms;
    b.blocksMs.push(ms);
    totalMs += ms;
  }
  for (const b of out) {
    b.blocksMs.sort((x, y) => y - x);
    b.frac = totalMs > 0 ? b.ms / totalMs : null;
  }
  return { buckets: out, totalMs };
}

function finiteOrNull(v: unknown): number | null {
  return Number.isFinite(v) ? v : null;
}

export function fmtToplineDuration(ms: number | null | undefined): { hours: string | null; minutes: string } {
  if (ms == null || !Number.isFinite(ms)) return { hours: null, minutes: "—" };
  const total = Math.max(0, Math.round(ms / 60000));
  const h = Math.floor(total / 60);
  const m = total % 60;
  if (h === 0) return { hours: null, minutes: m + "m" };
  return { hours: h + "h", minutes: String(m).padStart(2, "0") + "m" };
}

export function toplineTermShown(ms: number | null | undefined): boolean {
  return Number.isFinite(ms) && Math.round(ms / 60000) > 0;
}

const BYTES_MB = 1024 * 1024;
const BYTES_GB = 1024 * BYTES_MB;
export function fmtBytes(bytes: number | null | undefined): string {
  if (!Number.isFinite(bytes)) return "—";
  if (bytes <= 0) return "0 MB";
  if (bytes >= BYTES_GB) return (bytes / BYTES_GB).toFixed(1).replace(/\.0$/, "") + " GB";
  if (bytes >= BYTES_MB) return Math.round(bytes / BYTES_MB) + " MB";
  return "<1 MB";
}

export function spawnedBytes(treeBytes: number | null | undefined, agentBytes: number | null | undefined): number | null {
  if (!Number.isFinite(treeBytes) || !Number.isFinite(agentBytes)) return null;
  return Math.max(0, treeBytes - agentBytes);
}

function memoryRecords(lane: MaybeLane, memory: MemoryPayload | null | undefined): MemoryClaim[] {
  const sessions = memory && memory.sessions;
  if (!lane || !sessions) return [];
  const bare = lane.pid != null ? "pid:" + lane.pid : null;
  const byPid = bare && lane.provider ? lane.provider + ":" + bare : null;
  const out: MemoryClaim[] = [];
  const seen = new Set();
  for (const key of [lane.session_id, rawSessionId(lane), byPid, bare]) {
    if (!key || seen.has(key)) continue;
    seen.add(key);
    const record = sessions[key];
    if (!record) continue;
    if (out.some((c) => c.record === record)) continue;
    const inferred = (key === byPid || key === bare) && key !== lane.session_id;
    out.push({ record, samples: claimedSamples(record, lane, inferred), inferred });
  }
  return out;
}

function claimedSamples(record: MemoryRecord, lane: MaybeLane, inferred: boolean): Sample[] {
  const samples = memSamples(record);
  if (!inferred) return samples;
  const from = Date.parse(lane && lane.start);
  const to = Date.parse(lane && lane.end);
  if (!Number.isFinite(from) || !Number.isFinite(to)) return samples;
  return samples.filter((s) => s.ts >= from && s.ts <= to);
}

function mergedSamples(claims: MemoryClaim[]): Sample[] {
  if (claims.length <= 1) return claims.length ? claims[0].samples : [];
  const all: Sample[] = [];
  for (const claim of claims) all.push(...claim.samples);
  return all.sort((a, b) => a.ts - b.ts);
}

function claimStat(claims: MemoryClaim[], peakKey: MemoryFigureKey, avgKey: MemoryFigureKey): Stat {
  let peak: number | null = null;
  let weighted = 0, span = 0;
  const flat = [];
  for (const claim of claims) {
    const stat = claimFigures(claim, peakKey, avgKey);
    if (stat.peak != null && (peak == null || stat.peak > peak)) peak = stat.peak;
    if (stat.avg == null) continue;
    flat.push(stat.avg);
    if (stat.span > 0) {
      weighted += stat.avg * stat.span;
      span += stat.span;
    }
  }
  let avg: number | null = null;
  if (span > 0) avg = Math.round(weighted / span);
  else if (flat.length) avg = Math.round(flat.reduce((x, y) => x + y, 0) / flat.length);
  return { peak, avg };
}

function claimFigures(claim: MemoryClaim, peakKey: MemoryFigureKey, avgKey: MemoryFigureKey): Stat & { span: number } {
  const { record, samples } = claim;
  const span = samples.length > 1 ? samples[samples.length - 1].ts - samples[0].ts : 0;
  const cut = samples.length !== memSamples(record).length;
  if (cut) {
    const key = avgKey.startsWith("avg_agent") ? "agent" : "tree";
    const stat = seriesStats(samples, key) || { peak: null, avg: null };
    return { peak: stat.peak, avg: stat.avg, span };
  }
  return { peak: finiteOrNull(record[peakKey]), avg: finiteOrNull(record[avgKey]), span };
}

function memSamples(record: MemoryRecord | null | undefined): Sample[] {
  const raw = record && record.mem;
  if (!Array.isArray(raw)) return [];
  return raw
    .map((s) => ({
      ts: Date.parse(s && s.ts),
      agent: finiteOrNull(s && s.agent),
      tree: finiteOrNull(s && s.tree),
    }))
    .filter((s) => Number.isFinite(s.ts))
    .sort((a, b) => a.ts - b.ts);
}

function seriesStats(samples: Sample[], key: "agent" | "tree"): Stat | null {
  let peak = null, weighted = 0, weight = 0, sum = 0, count = 0;
  for (let i = 0; i < samples.length; i++) {
    const v = samples[i][key];
    if (v == null) continue;
    if (peak == null || v > peak) peak = v;
    sum += v; count++;
    const gap = i + 1 < samples.length ? samples[i + 1].ts - samples[i].ts
      : i > 0 ? samples[i].ts - samples[i - 1].ts : 0;
    if (gap > 0) { weighted += v * gap; weight += gap; }
  }
  if (!count) return null;
  return { peak, avg: weight > 0 ? weighted / weight : sum / count };
}

export function laneMemory(lane: MaybeLane, memory: MemoryPayload | null | undefined): MemoryFigures | null {
  const records = memoryRecords(lane, memory);
  if (!records.length) return null;

  let agent = claimStat(records, "peak_agent_bytes", "avg_agent_bytes");
  let tree = claimStat(records, "peak_tree_bytes", "avg_tree_bytes");
  let samples = mergedSamples(records);

  const cut = suspectSinceMs(lane);
  const clipped = cut != null && samples.length > 0;
  if (clipped) {
    samples = samples.filter((s) => s.ts <= cut);
    agent = seriesStats(samples, "agent") || { peak: null, avg: null };
    tree = seriesStats(samples, "tree") || { peak: null, avg: null };
  }
  if (agent.peak == null && agent.avg == null && tree.peak == null && tree.avg == null) return null;

  return {
    peakAgentBytes: agent.peak,
    avgAgentBytes: agent.avg,
    peakTreeBytes: tree.peak,
    avgTreeBytes: tree.avg,
    peakSpawnedBytes: spawnedBytes(tree.peak, agent.peak),
    avgSpawnedBytes: spawnedBytes(tree.avg, agent.avg),
    samples,
    clipped,
  };
}

export function memoryWindow(lane: MaybeLane, memory: MemoryPayload | null | undefined, startMs: number, endMs: number): MemoryFigures | null {
  const records = memoryRecords(lane, memory);
  if (!records.length || !(endMs >= startMs)) return null;
  const cut = suspectSinceMs(lane);
  const bound = cut != null && cut < endMs ? cut : endMs;
  if (!(bound >= startMs)) return null;

  const samples = mergedSamples(records).filter((s) => s.ts >= startMs && s.ts <= bound);
  if (!samples.length) return null;
  const agent = seriesStats(samples, "agent") || { peak: null, avg: null };
  const tree = seriesStats(samples, "tree") || { peak: null, avg: null };
  if (agent.peak == null && tree.peak == null) return null;

  return {
    peakAgentBytes: agent.peak,
    avgAgentBytes: agent.avg,
    peakTreeBytes: tree.peak,
    avgTreeBytes: tree.avg,
    peakSpawnedBytes: spawnedBytes(tree.peak, agent.peak),
    avgSpawnedBytes: spawnedBytes(tree.avg, agent.avg),
    samples,
    clipped: bound !== endMs,
  };
}

// psi_stall_us is a per-sample delta, so it is summed, never maxed.
export function pressureWindow(memory: MemoryPayload | null | undefined, startMs: number, endMs: number): PressureFigures | null {
  const rows = memory && memory.pressure;
  if (!Array.isArray(rows) || !(endMs >= startMs)) return null;
  let totalStallUs = null, minAvailBytes = null, peakPsiAvg10 = null, samples = 0;
  for (const row of rows) {
    const ts = Date.parse(row && row.ts);
    if (!Number.isFinite(ts) || ts < startMs || ts > endMs) continue;
    samples++;
    const stall = finiteOrNull(row.psi_stall_us);
    if (stall != null) totalStallUs = (totalStallUs == null ? 0 : totalStallUs) + stall;
    const avail = finiteOrNull(row.avail_bytes);
    if (avail != null && (minAvailBytes == null || avail < minAvailBytes)) minAvailBytes = avail;
    const psi = finiteOrNull(row.psi_avg10);
    if (psi != null && (peakPsiAvg10 == null || psi > peakPsiAvg10)) peakPsiAvg10 = psi;
  }
  if (!samples) return null;

  const windowMs = endMs - startMs;
  const stallFraction = totalStallUs != null && windowMs > 0
    ? totalStallUs / (windowMs * 1000)
    : null;
  return { totalStallUs, stallFraction, minAvailBytes, peakPsiAvg10, samples, windowMs };
}

function escapeHTML(s: unknown): string {
  return String(s == null ? "" : s).replace(/[&<>"']/g, (c) =>
    ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" } as Record<string, string>)[c]);
}

export interface BoardSession {
  selector?: string;
  label?: string;
  status?: string;
  tone?: string;
  focused?: boolean;
  dim?: boolean;
  tooltip?: string;
}

export interface Board {
  up?: boolean;
  attention?: number;
  sessions?: (BoardSession | null)[];
}

const BOARD_TONES = ["working", "idle", "permission", "unknown"];

export function liveBoardHTML(board: Board | null | undefined): string {
  const sessions = board && Array.isArray(board.sessions) ? board.sessions : [];
  const attention = board && Number.isInteger(board.attention) ? board.attention as number : 0;
  const chips = sessions
    .filter((s): s is BoardSession & { selector: string } => !!s && typeof s.selector === "string" && !!s.selector)
    .map((s) => {
      const tone = BOARD_TONES.includes(s.tone || "") ? s.tone : "unknown";
      const cls = ["board-chip", `tone-${tone}`, s.focused ? "focused" : "", s.dim ? "dim" : ""].filter(Boolean).join(" ");
      return `<button type="button" class="${cls}" data-selector="${escapeHTML(s.selector)}" title="${escapeHTML(s.tooltip || s.label)}">`
        + `<span class="board-dot"></span><span class="board-label">${escapeHTML(s.label)}</span></button>`;
    })
    .join("");
  const empty = board && board.up === false ? "Switchboard down" : "No sessions";
  const attentionButton = `<button type="button" class="board-attention${attention ? " hot" : ""}" data-nav="attention" title="Focus the next session that needs you">`
    + `Attention${attention ? ` <span class="board-count">${attention}</span>` : ""}</button>`;
  return attentionButton + (chips || `<span class="board-empty">${empty}</span>`);
}

export function formulaRowsHTML(terms: FormulaTerm[] | null | undefined, result?: FormulaTerm | null): string {
  if (!Array.isArray(terms) || !terms.length) return "";
  const col = (name: string, value: string, bold?: boolean) =>
    `<span class="t-col"><span class="t-tn">${escapeHTML(name)}</span>`
    + `<span class="t-tv">${bold ? "<b>" : ""}${escapeHTML(value)}${bold ? "</b>" : ""}</span></span>`;
  const unit = (op: string, body: string) =>
    `<span class="t-term">${op ? `<span class="t-op">${escapeHTML(op)}</span>` : ""}${body}</span>`;
  let html = terms.map((t, i) => unit(i === 0 ? "" : (t.op || "+"), col(t.name, t.value))).join("");
  if (result) html += unit("=", col(result.name, result.value, true));
  return `<div class="t-eq">${html}</div>`;
}

export function summaryTasks(summary: SummaryLike | null | undefined): string[] {
  const tasks = summary && summary.tasks;
  if (!Array.isArray(tasks)) return [];
  return tasks
    .map((task) => String(task == null ? "" : task).trim())
    .filter((task) => task !== "");
}

export function summaryBodyHTML(summary: SummaryLike | null | undefined): string {
  if (!summary) return "";
  const tasks = summaryTasks(summary);
  let html = "";
  if (tasks.length) {
    html += `<ul class="po-tasks">`
      + tasks.map((task) => `<li>${escapeHTML(task)}</li>`).join("")
      + `</ul>`;
  }
  if (summary.summary) html += `<div class="po-summary">${escapeHTML(summary.summary)}</div>`;
  return html;
}

export function summaryHintText(summary: SummaryLike | null | undefined): string {
  const count = summaryTasks(summary).length;
  if (count > 1) return `click for ${count} steps`;
  if (count === 1 || (summary && summary.summary)) return "click for the session summary";
  return "click for details";
}

export function fmtTokens(n: number | null | undefined): string {
  if (!Number.isFinite(n)) return "—";
  if (n < 1e3) return String(Math.round(n));
  if (n < 1e6) return (n / 1e3).toFixed(n < 1e4 ? 1 : 0).replace(/\.0$/, "") + "k";
  if (n < 1e9) return (n / 1e6).toFixed(n < 1e7 ? 1 : 0).replace(/\.0$/, "") + "M";
  return (n / 1e9).toFixed(1).replace(/\.0$/, "") + "B";
}

export function shortModel(model: string | null | undefined): string {
  let name = String(model == null ? "" : model);
  const prefix = modelPrefixes().find((candidate) => name.startsWith(candidate));
  if (prefix) name = name.slice(prefix.length);
  return name.replace(/-\d{8}$/, "");
}

export function tokenBilled(counts: TokenCounts | null | undefined): number {
  if (!counts) return 0;
  return (counts.inputFresh || 0) + (counts.cacheCreation || 0) + (counts.cacheRead || 0);
}

export function tokenTotals(tokens: TokenReport | null | undefined): TokenTotals | null {
  const main = tokens && tokens.main;
  if (!main) return null;
  const side = (tokens && tokens.sidechain) || null;
  const responses = (main.responses || 0) + (side ? side.responses || 0 : 0);
  if (responses === 0) return null;

  const byModel = (tokens && tokens.byModel) || {};
  const models = Object.keys(byModel).map((model) => ({
    model,
    label: shortModel(model),
    output: byModel[model].output || 0,
    billedInput: tokenBilled(byModel[model]),
  })).sort((a, b) => b.output - a.output || (a.label < b.label ? -1 : 1));

  return {
    responses,
    output: (main.output || 0) + (side ? side.output || 0 : 0),
    billedInput: tokenBilled(main) + (side ? tokenBilled(side) : 0),
    cacheRead: (main.cacheRead || 0) + (side ? side.cacheRead || 0 : 0),
    cacheCreation: (main.cacheCreation || 0) + (side ? side.cacheCreation || 0 : 0),
    inputFresh: (main.inputFresh || 0) + (side ? side.inputFresh || 0 : 0),
    peakContext: main.peakTurnInput || 0,
    delegatedOutput: side ? side.output || 0 : 0,
    delegatedResponses: side ? side.responses || 0 : 0,
    models,
  };
}

export function tokenRowsHTML(tokens: TokenReport | null | undefined, rowClass?: string): string {
  const t = tokenTotals(tokens);
  if (!t) return "";
  const cls = rowClass || "t-row";
  const row = (html: string) => `<div class="${cls}">${html}</div>`;
  const turns = (n: number) => `${n} turn${n === 1 ? "" : "s"}`;

  let html = row(`tokens <b>${fmtTokens(t.output)}</b> out · <b>${fmtTokens(t.billedInput)}</b> in`);
  html += row(`<span class="dim">cache</span> ${fmtTokens(t.cacheRead)} read`
    + ` · ${fmtTokens(t.cacheCreation)} written`);
  html += row(`<span class="dim">peak ctx</span> ${fmtTokens(t.peakContext)}`
    + ` · <span class="dim">${turns(t.responses)}</span>`);
  if (t.delegatedOutput > 0) {
    html += row(`<span class="dim">delegated</span> ${fmtTokens(t.delegatedOutput)} out`
      + ` <span class="dim">over ${turns(t.delegatedResponses)}</span>`);
  }
  if (t.models.length > 1) {
    html += row(t.models
      .map((m) => `<span class="dim">${escapeHTML(m.label)}</span> ${fmtTokens(m.output)}`)
      .join(" · "));
  }
  return html;
}

export function normalizeView(view: unknown): View | null {
  if (view === "bars") return "sessions";
  if (view === "sessions" || view === "line" || view === "projects" || view === "tools") return view;
  return null;
}

// Calendar steps run in UTC so a DST transition cannot shift the day.
const DAY_MS = 86400e3;

export function parseISODate(iso: unknown): number {
  if (typeof iso !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(iso)) return NaN;
  const t = Date.parse(iso + "T00:00:00Z");
  // Date.parse rolls 2026-02-31 into March, so round-trip the parts.
  return Number.isFinite(t) && new Date(t).toISOString().slice(0, 10) === iso ? t : NaN;
}

export function localDayBoundsMs(iso: unknown): { t0: number; t1: number } {
  if (!Number.isFinite(parseISODate(iso))) return { t0: NaN, t1: NaN };
  const [y, m, d] = (iso as string).split("-").map(Number);
  return {
    t0: new Date(y, m - 1, d, 0, 0, 0, 0).getTime(),
    t1: new Date(y, m - 1, d + 1, 0, 0, 0, 0).getTime(),
  };
}

export function dayWindowMs(iso: string, dataT0: number, dataT1: number, nowMs?: number): { t0: number; t1: number } {
  const day = localDayBoundsMs(iso);
  if (!Number.isFinite(day.t0)) return { t0: dataT0, t1: dataT1 };
  if (Number.isFinite(dataT0) && Number.isFinite(dataT1)
      && (dataT1 < day.t0 || dataT0 > day.t1)) {
    return { t0: dataT0, t1: dataT1 };
  }
  const live = Number.isFinite(nowMs) && nowMs > day.t0 && nowMs < day.t1;
  const t0 = Number.isFinite(dataT0) ? Math.min(day.t0, dataT0) : day.t0;
  const end = live ? Math.max(day.t0, nowMs) : day.t1;
  const t1 = Number.isFinite(dataT1) ? Math.max(end, dataT1) : end;
  return { t0, t1: t1 > t0 ? t1 : t0 + 1 };
}

export function stepISODate(iso: string, days: number): string {
  const t = parseISODate(iso);
  if (!Number.isFinite(t)) return iso;
  return new Date(t + days * DAY_MS).toISOString().slice(0, 10);
}

export function clampISODate<T>(iso: T, max: string): T | string {
  if (!Number.isFinite(parseISODate(iso))) return iso;
  if (!Number.isFinite(parseISODate(max))) return iso;
  return iso > max ? max : iso;
}

export function stepISOMonth(iso: string, months: number): string {
  const t = parseISODate(iso);
  if (!Number.isFinite(t)) return iso;
  const d = new Date(t);
  const target = new Date(Date.UTC(d.getUTCFullYear(), d.getUTCMonth() + months, 1));
  const y = target.getUTCFullYear(), m = target.getUTCMonth();
  const lastDay = new Date(Date.UTC(y, m + 1, 0)).getUTCDate();
  return new Date(Date.UTC(y, m, Math.min(d.getUTCDate(), lastDay))).toISOString().slice(0, 10);
}

const MONTH_GRID_CELLS = 6 * 7;

// Keep the .cal-dow header in index.html in step with this Sunday-first grid.
export function monthGrid(iso: unknown): { year: number; month: number; cells: { iso: string; day: number; inMonth: boolean }[] } | null {
  const t = parseISODate(iso);
  if (!Number.isFinite(t)) return null;
  const anchor = new Date(t);
  const year = anchor.getUTCFullYear(), month = anchor.getUTCMonth();
  const first = Date.UTC(year, month, 1);
  const lead = new Date(first).getUTCDay();
  const cells = [];
  for (let i = 0; i < MONTH_GRID_CELLS; i++) {
    const d = new Date(first - lead * DAY_MS + i * DAY_MS);
    cells.push({
      iso: d.toISOString().slice(0, 10),
      day: d.getUTCDate(),
      inMonth: d.getUTCFullYear() === year && d.getUTCMonth() === month,
    });
  }
  return { year, month, cells };
}

// Keep in step with the view switcher buttons in index.html.
export const VIEW_ORDER: View[] = ["sessions", "line", "projects", "tools"];

export function stepView(view: unknown, delta: number): View {
  const from = VIEW_ORDER.indexOf(normalizeView(view) || "sessions");
  const n = VIEW_ORDER.length;
  return VIEW_ORDER[(((from + delta) % n) + n) % n];
}

export function scaleGeometry(spanMs: number, fitPlotW: number, pxPerHour: number, min: number, max: number): ScaleGeometry {
  const hours = spanMs > 0 ? spanMs / 3600e3 : 0;
  const fit = hours > 0 ? fitPlotW / hours : 0;
  const effective = Math.max(pxPerHour, fit);
  return {
    plotW: Math.max(fitPlotW, hours * pxPerHour),
    fit,
    effective,
    canZoomOut: effective > Math.max(min, fit) + 0.5,
    canZoomIn: effective < max - 0.5,
    atFit: fit > 0 && pxPerHour <= fit,
  };
}

export function visiblePlotCenter(scrollLeft: number, viewW: number, plotLeft: number, plotW: number): number {
  const left = Math.max(plotLeft, scrollLeft + (scrollLeft > 0 ? plotLeft : 0));
  const right = Math.min(plotLeft + plotW, scrollLeft + viewW);
  return right > left ? (left + right) / 2 : plotLeft + plotW / 2;
}

export function fitAloftSpan(spans: { s: number; e: number }[] | null | undefined, windowStartMs: number, windowEndMs: number, plotWidth: number, margin: number, min: number, max: number): { pxPerHour: number; scrollLeft: number } | null {
  let first = Infinity, last = -Infinity;
  for (const x of spans || []) {
    if (!(x.e > x.s)) continue;
    first = Math.min(first, x.s);
    last = Math.max(last, x.e);
  }
  if (!(last > first) || !(plotWidth > 0)) return null;
  const spanHours = (last - first) / 3600e3;
  const pxPerHour = Math.min(max, Math.max(min, (plotWidth * (1 - 2 * margin)) / spanHours));
  const windowHours = Math.max(0, windowEndMs - windowStartMs) / 3600e3;
  const drawnW = Math.max(plotWidth, windowHours * pxPerHour);
  const centre = (((first + last) / 2 - windowStartMs) / 3600e3) * pxPerHour;
  const scrollLeft = Math.min(drawnW - plotWidth, Math.max(0, centre - plotWidth / 2));
  return { pxPerHour, scrollLeft };
}

export function dayViewAction({ isNewDay, saved, hasAloft }: { isNewDay: boolean; saved: unknown; hasAloft: boolean }): "leave" | "restore" | "fit" {
  if (!isNewDay) return "leave";
  if (saved) return "restore";
  return hasAloft ? "fit" : "leave";
}

export function callsOverlappingMs<T extends TimeSpan>(calls: (T | null | undefined)[] | null | undefined, startMs: number, endMs: number, limit = 3): T[] {
  if (!Array.isArray(calls)) return [];
  const hits: { call: T; overlap: number }[] = [];
  for (const call of calls) {
    const a = Date.parse(call && call.start), b = Date.parse(call && call.end);
    if (!(Number.isFinite(a) && Number.isFinite(b) && b > a)) continue;
    const overlap = Math.min(b, endMs) - Math.max(a, startMs);
    if (overlap > 0) hits.push({ call: call as T, overlap });
  }
  hits.sort((x, y) => y.overlap - x.overlap);
  return hits.slice(0, limit).map((hit) => hit.call);
}

export function rankWaitCategories(summary: { categories?: unknown } | null | undefined): RankedWait[] {
  const categories = summary && Array.isArray(summary.categories) ? summary.categories : [];
  const rows = categories
    .filter((c) => c && Number.isFinite(c.ms) && c.ms > 0)
    .map((c) => ({ category: String(c.category || "other"), ms: c.ms, runs: Number.isFinite(c.runs) ? c.runs : 0,
      longest: Array.isArray(c.longest) ? c.longest : [] }))
    .sort((a, b) => b.ms - a.ms);
  const top = rows.length ? rows[0].ms : 0;
  return rows.map((row) => ({ ...row, pct: top > 0 ? (row.ms / top) * 100 : 0 }));
}

export function truncateText(text: unknown, max: number): string {
  const value = String(text == null ? "" : text);
  return value.length > max ? value.slice(0, max - 1) + "\u2026" : value;
}

export function resolveGuideTab(value: unknown, ids: string[] | null | undefined): string | null {
  if (!Array.isArray(ids) || !ids.length) return null;
  const raw = typeof value === "string" ? value.replace(/^#/, "") : "";
  return ids.includes(raw) ? raw : ids[0];
}

export function resolveEvidenceTab(value: unknown, ids: string[]): string {
  return typeof value === "string" && ids.includes(value) ? value : ids[0];
}

export function stepGuideTab(current: string, ids: string[], dir: number): string {
  const at = Math.max(0, ids.indexOf(current));
  return ids[(at + dir + ids.length) % ids.length];
}

export function restoreToggle(stored: unknown, fallback: boolean): boolean {
  if (stored === "true") return true;
  if (stored === "false") return false;
  return fallback;
}

export function guideKeyAction(key: unknown, open: boolean, shift?: boolean): "toggle" | "pass" | "prev" | "next" | "ignore" {
  if (key === "F1") return "toggle";
  if (!open) return "pass";
  if (key === "Tab") return shift ? "prev" : "next";
  return key === "Escape" ? "pass" : "ignore";
}
