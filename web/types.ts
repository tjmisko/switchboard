// Wire payloads mirror the json! built in src/view.rs, src/config.rs, src/summary.rs and
// src/waits.rs; fixtures/payloads.ts holds samples from those serializers. Offsets and
// lengths are milliseconds from t0, and a null length is an open span.

export type WireSpan = [offset: number, length: number | null];

export interface WireUsage {
  model: string;
  tokens: { input: number; output: number; cache_read: number; cache_create: number };
  cost_usd?: number | null;
  estimated_usd?: number | null;
  route?: "plan" | "metered";
}

export interface WireSessionDetail {
  name: string;
  usage: WireUsage[];
  plan_share?: Record<string, number> | null;
}

export interface WireChild {
  id: string;
  type: string;
  activity: WireSpan[];
  attention: [offset: number, length: number | null, userInput: 0 | 1][];
  suspect: boolean;
  suspect_reason?: string;
  tool_waits: WireSpan[];
  tool_calls: WireCall[];
  workflow_id?: string;
  description?: string;
  phase?: string;
}

export type WireCall = [offset: number, length: number, category: string, command: string, description: string];

export type WireTask = [
  offset: number,
  length: number | null,
  kind: "agent" | "process" | "timer" | "external",
  command: string,
  role: "service" | "work",
  counts: boolean,
];

export interface WireService {
  source: string;
  name: string;
  port: number | null;
  state: "starting" | "ready" | "stopping" | "exited" | "failed";
}

export interface WireWorkflow {
  id: string;
  name: string;
  status: string;
  start: number;
  end: number | null;
}

export interface WireLane {
  id: string;
  pid: number;
  starttime: number;
  agent: string;
  source: "local";
  project: string;
  start: number;
  end: number | null;
  segments: [length: number | null, status: number][];
  children: WireChild[];
  workflows: WireWorkflow[];
  focus: WireSpan[];
  suspect: boolean;
  tool_waits: WireSpan[];
  tool_calls: WireCall[];
  tasks: WireTask[];
  services: WireService[];
  before?: number;
  parent?: { pid: number; starttime: number };
  names?: [length: number | null, label: string][];
  suspect_since?: number;
}

export interface WirePlanLimit {
  id: string;
  provider: string;
  label: string;
  percent: number;
  resets_at: number | null;
  at: number;
}

export interface WireTotals {
  tok_in: number;
  tok_out: number;
  tok_cache_read: number;
  tok_cache_create: number;
  // The cost fields are absent when pricing is off.
  cost_usd?: number | null;
  spend_usd?: number | null;
  plan_usd?: number | null;
  unpriced_models?: { plan: string[]; metered: string[] };
  plan: { limits: WirePlanLimit[]; unattributed?: Record<string, number> };
  prices_fetched_at?: number | null;
}

export type WireCtx = ["session", string] | ["project", string] | ["elsewhere"];

export interface WireOperator {
  contexts: [offset: number, length: number, ctx: WireCtx][];
  switches: [offset: number, from: WireCtx, to: WireCtx, reason: "session" | "project" | "resumed"][];
  recovery: [offset: number, length: number][];
  away: [offset: number, length: number][];
  since: number | null;
}

export interface WireReader {
  start: number;
  end: number | null;
  pid: number;
  window: number;
  resource: string;
  title: string;
  session_id: string;
}

export interface TimelineEnvelope {
  v: 1;
  version: number;
  window: string;
  t0: number;
  window_end: number;
  generated_at: number;
  summary: {
    from: number;
    to: number;
    sessions: number;
    by_status: Record<string, number>;
    attention_union: number;
    attention_fanout: number;
    suspect_lanes: number;
    suspect: number;
  };
  lanes: WireLane[];
  activity: [offset: number, length: number | null, active: 0 | 1][];
  focus_remote: [offset: number, length: number | null, selector: string][];
  totals: WireTotals;
  detail: { sessions: Record<string, WireSessionDetail>; agents: Record<string, { name: string; description?: string }> };
  operator?: WireOperator;
  readers?: WireReader[];
}

export interface SettingsPayload {
  away_after_ms: number;
  switch_recovery_ms: number;
  switch_flicker_ms: number;
  min_engage_ms: number;
  switch_engage_ms: number;
  excursion_limit_ms: number;
}

export interface SummaryRecord {
  name?: string;
  description?: string;
  tasks?: string[];
  summary?: string;
  generated_at?: number;
}

export interface SummariesPayload {
  sessions: Record<string, SummaryRecord>;
}

export interface WaitCategory {
  category: string;
  ms: number;
  runs: number;
  projects: { project: string; ms: number }[];
  longest: { session: string; writer: string; start: number; ms: number; command: string }[];
}

export interface WaitsPayload {
  window: { day: string; start: number; end: number };
  total_ms: number;
  categories: WaitCategory[];
}

// These endpoints have no route in the daemon; the dashboard keeps reading them behind
// switchboardCapabilities, so their shapes come from that reading code.

export interface FlagRecord {
  status?: string;
  note?: string;
  blocked?: string;
  root_cause?: string;
  verdict?: string;
  confidence?: string;
  action?: { type?: string };
  evidence?: string[];
  upstream?: { title?: string; repo?: string };
  agent?: { error?: string };
}

export interface FlagsPayload {
  flags?: Record<string, FlagRecord>;
}

export interface BillingExpectation {
  expected_route?: string;
}

export type BillingPayload = Record<string, BillingExpectation>;

export interface MemorySample {
  ts?: string;
  agent?: number | null;
  tree?: number | null;
}

export interface MemoryRecord {
  mem?: MemorySample[];
  peak_agent_bytes?: number | null;
  avg_agent_bytes?: number | null;
  peak_tree_bytes?: number | null;
  avg_tree_bytes?: number | null;
}

export interface PressureRow {
  ts?: string;
  psi_stall_us?: number | null;
  avail_bytes?: number | null;
  psi_avg10?: number | null;
}

export interface MemoryPayload {
  sessions?: Record<string, MemoryRecord>;
  pressure?: PressureRow[];
}

export interface PlanBucket {
  utilization?: number | null;
  resets_at?: string | null;
}

export interface PlanPayload {
  available?: boolean;
  five_hour?: PlanBucket | null;
  seven_day?: PlanBucket | null;
  mtime?: string;
  stale?: boolean;
}

// The render model: what adaptSwitchboardTimeline and adaptProviderTimeline hand the
// dashboard. Every field is optional because the model functions accept partial lanes.

export interface TimeSpan {
  start?: string;
  end?: string;
}

export interface Interval extends TimeSpan {
  status: string;
  underlying?: string;
  subagents?: number;
}

export interface AttentionSpan extends TimeSpan {
  reason?: string;
  suspect?: boolean;
}

export interface CallSpan extends TimeSpan {
  category?: string;
  command?: string;
  description?: string;
}

export interface TaskSpan extends TimeSpan {
  kind?: string;
  command?: string;
  role?: string;
  counts?: boolean;
}

export interface Subagent extends TimeSpan {
  tool_use_id?: string;
  agent_type?: string;
  description?: string;
  workflow_id?: string;
  workflow_name?: string;
  workflow_phase?: string;
  attention?: AttentionSpan[];
  runtime?: string;
  lifecycle?: string;
  attention_state?: string;
  canonical_agent?: boolean;
  attention_only?: boolean;
  suspect?: boolean;
  suspect_reason?: string;
  tool_waits?: TimeSpan[];
  tool_calls?: CallSpan[];
  nickname?: string;
  role?: string;
  parent_thread_id?: string;
  depth?: number;
}

export interface NameSpan extends TimeSpan {
  label?: string;
}

export interface Workflow extends TimeSpan {
  id?: string;
  name?: string;
  status?: string;
}

export interface CostEstimate {
  usd: number;
  partial: boolean;
}

export interface CostRecord {
  legacy?: boolean;
  api_equivalent_usd?: number | null;
  status?: string;
  cost_status?: string;
  pricing_sources?: unknown[];
  pricing_source?: string;
  pricing_versions?: unknown[];
  pricing_version?: string;
  vendor_estimated_usd?: number | null;
  plan_credits?: number | null;
  estimated_billed_usd?: number | null;
  coverage?: number | null;
  pricing_kind?: string;
  price_kind?: string;
  pricing_provider?: string;
  pricing_retrieved_at?: string;
  pricing_effective_at?: string;
  pricing_as_of?: string;
  mixed_pricing_versions?: boolean;
  priced_tokens?: number;
  unpriced_tokens?: number;
  priced_tool_units?: number;
  unpriced_tool_units?: number;
  unpriced_events?: number;
  unpriced_usage_events?: number;
  unpriced_reasons?: unknown[];
}

export interface BillingIdentity {
  gateway?: string;
  execution_provider?: string;
  billing_route?: string;
}

export interface CostedRecord {
  cost?: CostRecord | null;
  cost_estimate?: CostRecord | null;
  vendor_usage?: { cost?: (CostRecord & { status?: string }) | null; scope?: string } | null;
  identity?: BillingIdentity;
}

export interface Lane extends TimeSpan, CostedRecord {
  session_id?: string | null;
  pid?: number | null;
  starttime?: number | null;
  agent?: string | null;
  provider?: string | null;
  data_provider?: string;
  source?: string;
  project?: string | null;
  project_full?: string | null;
  name?: string;
  model?: string;
  labels?: (string | { label?: string })[];
  names?: NameSpan[] | null;
  intervals?: Interval[];
  subagents?: Subagent[];
  focus?: TimeSpan[];
  workflows?: Workflow[];
  tool_waits?: TimeSpan[];
  tool_calls?: CallSpan[];
  tasks?: TaskSpan[];
  services?: WireService[];
  suspect?: boolean;
  suspect_since?: string;
  suspect_reason?: string;
  parent?: { pid?: number | null; starttime?: number | null } | null;
  gateway?: string;
  execution_provider?: string;
  billing_route?: string;
  billing_identity?: BillingIdentity;
  pricing_groups?: CostedRecord[];
  speed?: string;
  service_tier?: string;
  switchboard_usage?: WireUsage[];
  reported_cost_usd?: number | null;
  billed_cost?: CostEstimate | null;
  plan_cost?: CostEstimate | null;
  plan_share?: Record<string, number> | null;
}

export interface OperatorCtx {
  kind: string;
  who?: string;
  session_id?: string | null;
  project?: string;
}

export interface OperatorSwitch {
  at?: string;
  from?: OperatorCtx | null;
  to?: OperatorCtx | null;
  reason?: string;
}

export interface OperatorRow extends TimeSpan {
  ctx?: OperatorCtx;
}

export interface Operator {
  contexts?: OperatorRow[];
  switches?: OperatorSwitch[];
  recovery?: TimeSpan[];
  away?: TimeSpan[];
  since?: string | null;
}

export interface Reader extends TimeSpan {
  pid?: number;
  window?: number;
  resource?: string;
  title?: string;
  session_id?: string;
}

export interface ActivitySpan extends TimeSpan {
  state?: string;
}

export interface Summary {
  from?: string;
  to?: string;
  sessions?: number;
  by_status?: Record<string, number>;
  attention_union?: number;
  attention_per_session?: number;
  attention_fanout?: number;
  agent_session?: number;
  tool_wait?: number;
  permission_wait?: number;
  suspect_lanes?: number;
  suspect_duration?: number;
}

export interface AgentTimelineNode {
  thread_id?: string;
  nickname?: string;
  role?: string;
  parent_thread_id?: string;
  depth?: number;
  runtime?: string;
  attention_state?: string;
  lifecycle?: string;
  attention?: AttentionSpan[];
  activity?: (TimeSpan & { suspect?: boolean; suspect_reason?: string })[];
}

export interface AgentTimelineRoot {
  provider?: string;
  session_id?: string | null;
  pid?: number | null;
  nodes?: AgentTimelineNode[];
}

export interface TimelineData {
  v?: number;
  t0?: number;
  window_end?: number;
  switchboard?: boolean;
  lanes?: Lane[];
  activity?: ActivitySpan[];
  focus_remote?: (TimeSpan & { selector?: string })[];
  summary?: Summary;
  totals?: Partial<WireTotals> & CostedRecord;
  detail?: { sessions?: Record<string, Partial<WireSessionDetail>>; agents?: Record<string, { name?: string }> };
  operator?: Operator | null;
  readers?: Reader[];
  agent_timeline?: { roots?: AgentTimelineRoot[] };
  provider_errors?: { provider?: string; error?: string }[];
  plan_window?: CostedRecord | null;
}
