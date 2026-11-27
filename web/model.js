"use strict";

// ---------------------------------------------------------------------------
// dashboard render model — pure, DOM-free helpers.
//
// Shared by the browser frontend (app.js, via globals) and the node test suite
// (model.test.js, via require). It turns a v2 `switchboard-ctl timeline` lane
// into a render-ready *bar* model:
//   - bars are keyed by STABLE SESSION IDENTITY (session_id, falling back to
//     pid) — never by name, so a /name rename never splits or re-labels a
//     session's existing history.
//   - the session's name is attached to the bar as ordered SPANS drawn along
//     its lifespan: one segment per names[] entry, preceded by a synthesized
//     "lead" segment covering the pre-/name stretch (labeled by project_full,
//     else project, else the first raw labels[] entry, else unlabeled).
//
// Contract reminders (see Switchboard docs/history-schema.md):
//   - names[] is slug-only span history: [{label,start,end}, …] in order,
//     empty/absent until the first /name. Spans need not start at lane.start.
//   - labels[] is the full raw name history (incl. the "Claude Code" default
//     and auto-generated titles) — used only as a lead-label fallback.
//   - project_full is an OPTIONAL pretty project name; treat as may-be-absent.
//   - lane.agent identifies the semantic agent provider (Claude or Codex), while
//     lane.provider is the adapter namespace used by merged dashboard sources.
//   - agent_timeline is the provider-neutral child-thread graph. Codex children
//     are projected into lane.subagents at the provider boundary so every
//     existing chart can consume them without learning Codex's wire format.
//   - timestamps are RFC3339; segment start/end here are epoch ms.
// ---------------------------------------------------------------------------

(function (root, factory) {
  const api = factory();
  if (typeof module !== "undefined" && module.exports) {
    module.exports = api; // node test
  } else {
    Object.assign(root, api); // browser: expose as globals for app.js
  }
})(typeof globalThis !== "undefined" ? globalThis : this, function () {
  // laneIdentity is the stable key for a session's bar: session_id when present,
  // else "pid:<pid>". Renaming a session never changes this, so the bar (and its
  // already-drawn history) is never split or relabeled by a /name.
  function laneIdentity(lane) {
    if (lane && lane.session_id) return lane.session_id;
    if (lane && lane.pid != null) return "pid:" + lane.pid;
    return "?";
  }

  // laneFlagKey identifies one LANE, where laneIdentity identifies one session's
  // bar. The two differ precisely when a session owns several lanes — which is
  // the shape a data-quality flag most often points at, since a reader that
  // splits a session in two is one of the ways the timeline goes wrong. Flagging
  // the bad half must not touch the good one, so the lane's own start is part of
  // the key.
  //
  // This MUST agree with the server's flag key: the browser
  // computes the key it POSTs and the key it looks a flag up by, and the server
  // computes the key it files under. The start is normalized to epoch
  // milliseconds because the same instant reaches the two sides spelled
  // differently (offset, fractional digits), and every character outside
  // [A-Za-z0-9.-] becomes '-' because the key is also a filename.
  function laneFlagKey(lane) {
    if (!lane) return "";
    const stem = sanitizeKey(lane.session_id || "") || "session";
    const ms = Date.parse(lane.start);
    return stem + "__" + (isFinite(ms) ? ms : 0);
  }

  function sanitizeKey(s) {
    return String(s).replace(/[^A-Za-z0-9.-]/g, "-").replace(/^-+|-+$/g, "");
  }

  // rawSessionId is the provider-agnostic session id, for joining a lane to
  // stores keyed by the bare Claude session UUID (e.g. /api/summaries). The
  // merged multi-provider view namespaces lane.session_id as
  // "<provider>:<id>", so the lane's own provider prefix is stripped; a
  // single-provider id passes through unchanged. Null when the lane has none.
  function rawSessionId(lane) {
    if (!lane || !lane.session_id) return null;
    const id = lane.session_id;
    if (lane.provider && id.startsWith(lane.provider + ":")) {
      return id.slice(lane.provider.length + 1);
    }
    return id;
  }

  // Providers share the lane envelope but not necessarily the same child-agent
  // surface. Claude's historical adapter writes lane.subagents[] directly;
  // Codex records provider-neutral child threads under agent_timeline. Keeping
  // that distinction explicit prevents a Codex lane from being mistaken for a
  // Claude lane merely because both arrived through switchboard-ctl (or because
  // an older merged config still calls that subprocess provider "claude").
  const PROVIDER_ADAPTERS = Object.freeze({
    claude: Object.freeze({ children: "lane.subagents", label: "Claude" }),
    codex: Object.freeze({ children: "agent_timeline", label: "Codex" }),
    pi: Object.freeze({ children: "lane.subagents", label: "Pi" }),
  });

  const EXECUTION_PROVIDER_LABELS = Object.freeze({
    anthropic: "Anthropic",
    openai: "OpenAI",
    openrouter: "OpenRouter",
    "aws-bedrock": "Amazon Bedrock",
    bedrock: "Amazon Bedrock",
    "google-vertex": "Google Vertex AI",
    vertex: "Google Vertex AI",
    azure: "Microsoft Azure",
    "azure-openai": "Azure OpenAI",
    custom: "custom provider",
  });

  // laneProvider is the semantic agent-data provider shown by the dashboard.
  // lane.provider remains the adapter namespace used for merged ids and memory
  // joins; lane.agent wins only when it names a provider with a first-class
  // adapter. Thus a custom provider lane whose agent is "opus" keeps its provider, while a
  // Codex lane arriving through a legacy provider="claude" config reads Codex.
  function laneProvider(lane) {
    if (!lane) return "";
    const agent = String(lane.agent || "").toLowerCase();
    if (PROVIDER_ADAPTERS[agent]) return agent;
    return String(lane.provider || agent || "").toLowerCase();
  }

  // providerLabel is presentation metadata for a semantic provider id. Keep it
  // here, beside the adapter registry, so the legend, lane hover, and session
  // identity card cannot drift into three different names for the same source.
  function providerLabel(provider) {
    const id = String(provider || "").toLowerCase();
    if (!id) return "";
    const adapter = PROVIDER_ADAPTERS[id];
    if (adapter && adapter.label) return adapter.label;
    return id.charAt(0).toUpperCase() + id.slice(1);
  }

  // billingProviderLabel separates the agent client from the company/service
  // that executed the request. "Codex" alone is not evidence of OpenAI API
  // billing, just as "Claude" alone does not prove a direct Anthropic route.
  function billingProviderLabel(lane) {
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
        .filter((provider) => typeof provider === "string" && provider)
        .map((provider) => provider.toLowerCase()))];
      if (providers.length > 1) return client ? `${client} via multiple providers` : "Multiple providers";
      if (providers.length === 1) raw = providers[0];
    }
    if (!raw) return client;
    const execution = EXECUTION_PROVIDER_LABELS[raw] || providerLabel(raw);
    if (!client || client.toLowerCase() === execution.toLowerCase()) return execution;
    return `${client} via ${execution}`;
  }

  // Preserve unknown routes as unknown. A client name or model prefix does not
  // establish who paid, and a missing amount must never become a $0.00 row.
  function routeCosts(lanes) {
    const rows = new Map();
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

  function billingMismatches(lanes, expectations) {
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

  // normalizedCost accepts only structured cost data. Legacy cost_usd aliases
  // and estimates explicitly marked legacy lack billing semantics and pricing
  // provenance, so the dashboard treats them as unknown. Missing remains null,
  // while an explicit zero in a supported structured estimate remains zero.
  function normalizedCost(record) {
    const obj = record || {};
    const raw = [obj.cost, obj.cost_estimate]
      .find((candidate) => candidate && typeof candidate === "object" && candidate.legacy !== true) || null;
    const vendorCandidate = obj.vendor_usage && obj.vendor_usage.cost && typeof obj.vendor_usage.cost === "object"
      ? obj.vendor_usage.cost
      : null;
    const vendor = vendorCandidate && vendorCandidate.legacy !== true ? vendorCandidate : null;
    const finite = (v) => Number.isFinite(v) ? v : null;
    const apiEquivalentUsd = raw ? finite(raw.api_equivalent_usd) : null;
    const status = String(
      (raw && (raw.status || raw.cost_status)) || "unknown"
    ).toLowerCase();
    const sources = raw && Array.isArray(raw.pricing_sources)
      ? raw.pricing_sources.filter((v) => typeof v === "string" && v)
      : [];
    if (raw && typeof raw.pricing_source === "string" && raw.pricing_source && !sources.includes(raw.pricing_source)) {
      sources.push(raw.pricing_source);
    }
    const versions = raw && Array.isArray(raw.pricing_versions)
      ? raw.pricing_versions.filter((v) => typeof v === "string" && v)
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
        ? raw.unpriced_reasons.filter((v) => typeof v === "string" && v)
        : [],
    };
  }

  function apiEquivalentCost(record) {
    return normalizedCost(record).apiEquivalentUsd;
  }

  // costCoveragePercent converts the canonical 0..1 coverage fraction into the
  // compact whole-number percentage used by the cost card. Producers should
  // already stay in range, but clamping keeps a malformed value from turning a
  // small display qualification into a believable negative or >100% claim.
  function costCoveragePercent(cost) {
    if (!cost || !Number.isFinite(cost.coverage)) return null;
    return Math.round(Math.max(0, Math.min(1, cost.coverage)) * 100);
  }

  // providerLegend returns the semantic provider key the UI should render.
  // An adapter namespace or data_provider marker opts a single-provider feed
  // into the key; a completely untagged single Claude feed stays compact.
  function providerLegend(lanes) {
    const list = lanes || [];
    const counts = new Map();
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
      count: counts.get(provider),
    }));
  }

  function rootMatchesLane(root, lane) {
    if (!root || !lane) return false;
    const rootProvider = String(root.provider || "").toLowerCase();
    if (rootProvider && rootProvider !== laneProvider(lane)) return false;

    const rootID = root.session_id || null;
    const laneID = lane.session_id || null;
    if (rootID && laneID) {
      if (rootID === laneID || rootID === rawSessionId(lane)) return true;
      // A merged lane and a pre-merge canonical root can meet at this seam when
      // reading an envelope written by a dashboard version that did not yet
      // namespace agent_timeline roots.
      if (lane.provider && laneID === lane.provider + ":" + rootID) return true;
      return false;
    }
    return !rootID && !laneID && root.pid != null && lane.pid != null && root.pid === lane.pid;
  }

  function codexChildSpans(root) {
    const out = [];
    for (const node of (root && root.nodes) || []) {
      if (!node || !node.thread_id) continue;
      for (const span of node.activity || []) {
        const start = Date.parse(span && span.start), end = Date.parse(span && span.end);
        if (!(Number.isFinite(start) && Number.isFinite(end) && end > start)) continue;
        out.push({
          agent_type: node.nickname || node.role || "Codex agent",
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

  function childSpanKey(span) {
    return [span && span.tool_use_id, span && span.start, span && span.end].join("\u0000");
  }

  // adaptProviderTimeline is the provider boundary used when a payload lands.
  // Claude needs no conversion. Codex roots are joined by stable session id
  // (pid only before identification) and projected as sub-bars. The canonical
  // graph is additive evidence: projecting it must not rewrite the root lane's
  // status or Switchboard's established summary/totals.
  function adaptProviderTimeline(data) {
    if (!data || typeof data !== "object") return data;
    const lanes = (data.lanes || []).map((lane) => ({ ...lane }));
    const providerKinds = new Set(lanes.map(laneProvider).filter(Boolean));
    // A lone Claude feed keeps the historical unadorned lane treatment. Codex
    // is always identified, including when it is the only live provider; mixed
    // semantic feeds identify every lane so the accent key is complete.
    if (providerKinds.size > 1 || providerKinds.has("codex")) {
      for (const lane of lanes) lane.data_provider = laneProvider(lane);
    }
    const roots = (data.agent_timeline && data.agent_timeline.roots) || [];

    for (let i = 0; i < lanes.length; i++) {
      const lane = lanes[i];
      const adapter = PROVIDER_ADAPTERS[laneProvider(lane)];
      if (!adapter || adapter.children !== "agent_timeline") continue;
      const root = roots.find((candidate) => rootMatchesLane(candidate, lane));
      if (!root) continue;
      const existing = (lane.subagents || []).map((child) => ({ ...child }));
      const seen = new Set(existing.map(childSpanKey));
      const canonical = codexChildSpans(root).filter((child) => {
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

  // leadLabel is the name shown for the pre-/name stretch: project_full if the
  // (optional) field is present, else the project abbreviation, else the first
  // raw labels[] entry, else "" (unlabeled).
  function leadLabel(lane) {
    if (!lane) return "";
    if (lane.project_full) return lane.project_full;
    if (lane.project) return lane.project;
    const labels = lane.labels || [];
    if (labels.length && labels[0] && labels[0].label) return labels[0].label;
    return "";
  }

  function parseSpan(s) {
    return { label: s.label, start: Date.parse(s.start), end: Date.parse(s.end) };
  }

  // nameSegments turns a lane's slug-only names[] history into ordered,
  // contiguous label segments (epoch-ms pairs) spanning the session's life:
  //   - a leading {kind:"lead"} segment covers lane.start → first names[].start
  //     when there is a gap (or the whole lane when names[] is empty);
  //   - one {kind:"name"} segment per names[] span, in order;
  //   - the final name extends to lane.end if the session kept running past the
  //     last recorded span, so the bar is fully labeled.
  // A renamed session therefore yields a SINGLE bar with ≥2 name segments.
  function nameSegments(lane) {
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

    const segs = [];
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

  // buildBar projects one lane into a render-ready bar keyed by session identity.
  function buildBar(lane) {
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

  // buildBars projects every lane into its own bar. Each session (one lane from
  // ctl) becomes exactly one bar; concurrent sessions are never merged, so
  // parallel work renders as separate bars even when they share a name.
  function buildBars(lanes) {
    return (lanes || []).map(buildBar);
  }

  // spanInefficiency: fraction of [segStartMs, segEndMs] (epoch ms) that was
  // genuinely non-productive — idle or suspended. Time spent DELEGATING is NOT
  // inefficient: dormant/delegating means the parent is waiting on a subagent
  // that is itself actively working, so that time is productive and excluded
  // (this is the whole point of running agents in parallel). The denominator is
  // the FULL span duration. Returns null when the span is non-positive. Pure:
  // reads only lane.intervals (each {status, start, end} with RFC3339 start/end).
  function spanInefficiency(lane, segStartMs, segEndMs) {
    const dur = segEndMs - segStartMs;
    if (!(dur > 0)) return null;
    // dormant/delegating deliberately excluded — a subagent is working then.
    const WAITING = new Set(["idle", "suspended"]);
    let waited = 0;
    for (const iv of (lane.intervals || [])) {
      if (!WAITING.has(iv.status)) continue;
      const s = Math.max(segStartMs, Date.parse(iv.start));
      const e = Math.min(segEndMs, Date.parse(iv.end));
      if (e > s) waited += e - s;
    }
    return waited / dur;
  }

  // -------------------------------------------------------------------------
  // deflicker
  //
  // A lane's status stream blips. An agent mid-run drops to `idle` for a second
  // or two crossing a transition or handing off to a subagent, then goes
  // straight back to running. On the swimlane that is an orange hairline through
  // a green bar; everywhere downstream it is worse than cosmetic, because
  // `idle` is not a RUNNING status, so a two-second blip SPLITS the running
  // union — and free blocks are carved out of that union. One flicker turns an
  // unbroken forty-minute stretch into two nineteen-minute ones, doubling the
  // block count and moving time from the ≥15m column into the fringe.
  //
  // FLICKER_MS is the floor on a real pause. Under five seconds there is no
  // circumstance in which the operator read the screen, decided, and reprompted;
  // an idle that short is the state machine catching its breath, not the agent
  // waiting on anyone. Above it we keep every idle exactly as reported, because
  // that is a pause someone could have acted in.
  const FLICKER_MS = 5000;

  // Statuses that mean the agent is doing something. Kept here rather than
  // imported from the renderer so this stays DOM-free and testable; it is the
  // same set app.js gates the running union on.
  const RUNNING_STATUSES = new Set(["working", "delegating", "dormant"]);

  // deflickerIntervals absorbs sub-threshold `idle` blips that sit BETWEEN two
  // running intervals, then merges the neighbours that are now adjacent and
  // alike. Both conditions matter:
  //
  //   - only between two running intervals. A short idle at the head or tail of
  //     a lane is not interrupting anything, and one next to a `permission` or
  //     `suspended` stretch is part of a real stop, not a blip in a run.
  //   - only `idle`. A one-second `permission` is a genuine event that happened
  //     and was answered fast; erasing it would hide the thing the red is for.
  //
  // Returns a NEW array of {status, start, end} with RFC3339 strings, so it can
  // stand in for lane.intervals anywhere. Unparseable intervals are passed
  // through untouched rather than dropped — this is a smoothing pass, and it is
  // not entitled to delete data it does not understand. Pure.
  function deflickerIntervals(intervals, minMs) {
    const src = intervals || [];
    if (src.length < 3) return src.slice();
    const floor = Number.isFinite(minMs) ? minMs : FLICKER_MS;

    const ms = src.map((iv) => ({ s: Date.parse(iv.start), e: Date.parse(iv.end) }));
    const usable = (i) => Number.isFinite(ms[i].s) && Number.isFinite(ms[i].e) && ms[i].e >= ms[i].s;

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
      // absorbed into whatever ran before it: the agent never stopped, so the
      // time belongs to the run it interrupted.
      out[out.length - 1].end = iv.end;
    }

    // An absorbed blip usually leaves `working | working` back to back. Merging
    // them is what actually restores the unbroken stretch — without this the
    // union is repaired but the BAR is still drawn as two, and the two disagree.
    const merged = [];
    for (const iv of out) {
      const prev = merged[merged.length - 1];
      if (prev && prev.status === iv.status && prev.underlying === iv.underlying && prev.end === iv.start) { prev.end = iv.end; continue; }
      merged.push(iv);
    }
    return merged;
  }

  function shownStatus(iv) {
    return iv.status === "suspended" && iv.underlying ? iv.underlying : iv.status;
  }

  // deflickerLanes maps deflickerIntervals over a lane list, leaving every other
  // field alone. Applied once where the payload lands, so the swimlanes, the
  // running union, the free blocks and every tooltip are all reading the same
  // deflickered stream rather than each deciding for itself.
  function deflickerLanes(lanes, minMs) {
    return (lanes || []).map((lane) => {
      if (!lane || !lane.intervals || lane.intervals.length < 3) return lane;
      const intervals = deflickerIntervals(lane.intervals, minMs);
      return intervals.length === lane.intervals.length ? lane : { ...lane, intervals };
    });
  }

  // presenceSplitMs tiles one [startMs, endMs] span against the operator's
  // presence: it returns ordered, contiguous pieces [{s, e, away}] covering the
  // whole span, where `away: true` marks the parts no presence interval covers.
  // presentPairs must be sorted, disjoint ms pairs (a unionMs result — the
  // activity-active spans extended by the away decay). An empty array means the
  // operator was never present, so the whole span is one away piece; callers
  // with NO activity evidence at all must not call this (no stream ≠ "you were
  // gone all day"). Returns [] for a non-positive or unparseable span. Pure.
  function presenceSplitMs(startMs, endMs, presentPairs) {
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

  // awayIdleMs is the lane's idle time while the operator was away — a session
  // parked overnight, not one waiting on you. This is the time the timeline
  // draws as darkened orange and the cumulative-time card excludes, so both
  // must derive it from this one function. presentPairs carries the same
  // semantics as presenceSplitMs, with one addition: null/undefined means "no
  // activity stream was recorded", which fails open to 0 — with no evidence the
  // operator ever left, no idle time may be written off as unattended. Idle
  // spans are clipped to the lane's evidence bound (clipSpanMs) so the figure
  // subtracts cleanly from a by_status total that already excluded the
  // synthesized tail.
  function awayIdleMs(lane, presentPairs) {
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

  // switchArrivals identifies the operator's real context switches from focus
  // spans. A context switch is a focus ARRIVAL you actually landed on — the span's
  // dwell (end − start) ≥ flickerMs — which filters ONLY sub-flicker focus noise
  // (a notification or focus-follows-mouse stealing focus for a few hundred ms is
  // not a switch). It deliberately does NOT gate on long dwell: rapid thrash
  // (many short-but-real spans) is the most disruptive pattern and must count.
  //
  // Returns the qualifying arrival start times (epoch ms), sorted. This is the
  // SINGLE source of truth for switches: the displayed COUNT, the overlay, and the
  // recovery-time subtraction all derive from it, so what you see is exactly what
  // is charged against free time. (The prior split — count every arrival but
  // charge recovery only for ≥15s dwells — is what made free time overcounted.)
  // Pure; reads raw focus spans ({start,end} RFC3339) and Date.parses internally.
  function switchArrivals(focusSpans, flickerMs) {
    return (focusSpans || [])
      .map((f) => [Date.parse(f.start), Date.parse(f.end)])
      .filter(([s, e]) => isFinite(s) && isFinite(e) && e - s >= flickerMs)
      .map(([s]) => s)
      .sort((a, b) => a - b);
  }

  // packLanes performs greedy interval partitioning on a group's lanes: it
  // returns an array of ROWS, each row an array of lanes sorted by start, with no
  // two lanes on a row overlapping in time. Time-serializable sessions (one ends
  // before the next begins) therefore share a row, so the number of rows equals
  // the group's MAX simultaneous overlap.
  //
  // Algorithm: sort the time-bounded lanes by start (then end, for determinism);
  // for each, assign it to the FIRST row whose last lane ends at or before this
  // lane's start (any non-overlap, nextStart >= prevEnd, is packable); else open a
  // new row. Lanes whose start/end can't be parsed each get their own row,
  // appended at the end — we never drop or merge what we can't measure. Pure and
  // DOM-free; reads only lane.start / lane.end (RFC3339, via Date.parse).
  function packLanes(lanes) {
    const bounded = [], unbounded = [];
    for (const lane of lanes || []) {
      const s = Date.parse(lane.start), e = Date.parse(lane.end);
      if (isFinite(s) && isFinite(e)) bounded.push({ lane, s, e });
      else unbounded.push(lane);
    }
    bounded.sort((a, b) => a.s - b.s || a.e - b.e);

    const rows = [];     // array of arrays of lanes
    const rowEnds = [];  // end ms of each row's last (latest-starting) lane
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

  // -------------------------------------------------------------------------
  // concurrency ("agents aloft") — the instantaneous fanout series.
  //
  // "aloft" at instant t = # sessions actively WORKING at t + # subagents
  // running at t. A delegating/dormant parent is deliberately NOT counted: while
  // it waits, its subagent is the one doing the work, so parent+subagent are
  // never double-counted. A parent that keeps working WHILE a background subagent
  // runs counts as BOTH — correctly, since they are two independent work streams.
  // This is the force-multiplier numerator, measured instantaneously.
  //
  // Measuring it instantaneously is also why this series and the attention card
  // can disagree. timeline.Merge counts working||delegating toward
  // attention_union, matching the producer's isActive, and workIntervalsMs was
  // deliberately NOT widened to match: crediting a delegating parent alongside
  // the subagent it waits on reads here as two agents aloft, while a union is
  // free to count both because it cannot double-count. The residual is real —
  // for a LEGACY stream carrying delegating time that no subagent span covers,
  // the chart's activeMs reads LOWER than the card's attention_union — but it
  // is legacy-only, since modern producers emit dormant. Revisit only if the
  // two figures visibly disagree on a real day.
  // -------------------------------------------------------------------------

  // aloftSpans collects the aloft spans as {s, e, open}: every 'working' status
  // interval plus every non-phantom subagent span across all lanes, each held to
  // its lane's evidence bound (see clipSpanMs).
  //
  // `open` marks a span its lane has not yet superseded — it runs to the lane's
  // newest sample, so as far as this lane has reported, it is STILL RUNNING. A
  // working interval followed by an idle one is closed; the last working
  // interval of a lane that is still working is open, because the producer ends
  // an in-flight interval at the instant it sampled. Callers that only want the
  // geometry use workIntervalsMs; the live-tail alignment needs the flag.
  //
  // Pure; reads only lane.intervals[].status/start/end, lane.subagents[], and
  // the lane's suspect fields.
  function withoutWaitsMs(s, e, waits) {
    const cuts = (waits || [])
      .map((w) => [Date.parse(w.start), Date.parse(w.end)])
      .filter(([a, b]) => isFinite(a) && isFinite(b) && b > a)
      .sort((x, y) => x[0] - y[0]);
    const out = [];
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

  function aloftSpans(lanes) {
    const out = [];
    for (const lane of lanes || []) {
      const cut = suspectSinceMs(lane);
      // the lane's newest observed instant — whatever is still in flight ends
      // exactly here, because that is when the producer last looked.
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
        if (sa.suspect) continue; // a phantom span is drawn, never credited
        const span = clipSpanMs(Date.parse(sa.start), Date.parse(sa.end), cut);
        if (!span) continue;
        const held = [...(sa.tool_waits || []), ...(sa.attention || [])];
        for (const [s, e] of withoutWaitsMs(span[0], span[1], held)) out.push({ s, e, open: e >= laneLast });
      }
    }
    return out;
  }

  // workIntervalsMs is aloftSpans as plain epoch-ms [start, end] pairs — the
  // input concurrencyProfile takes.
  function workIntervalsMs(lanes) {
    return aloftSpans(lanes).map((x) => [x.s, x.e]);
  }

  // LIVE_TAIL_MS: how recent a lane's newest sample must be for its open spans
  // to count as still running. Providers sample on their own cadence and the
  // frontend re-polls every few seconds, so a live lane's sample is seconds old;
  // a minute of slack absorbs a slow provider without ever calling a stalled
  // feed live.
  const LIVE_TAIL_MS = 60 * 1000;

  // alignLiveTail squares off the trailing edge of a LIVE window's aloft spans.
  //
  // Each provider stamps its open spans with the moment IT last sampled, and
  // those samples are staggered by tens of seconds, so a plain sweep decays
  // step-by-step to zero at the right edge — drawn, it reads as the agents
  // landing one after another when in fact they are all still up. Every span
  // still open as of the newest sample is therefore extended to that sample, so
  // the tail is one flat run at the live level.
  //
  // Returns {intervals, tail}: `intervals` are ms-pairs for concurrencyProfile
  // (the spans untouched when there is no live tail), and `tail` is {t, n} —
  // n agents aloft as of t — or null for a historical window, a stale feed, or
  // nothing running.
  //
  // Pure; `nowMs` and `isLiveWindow` are passed in rather than read from the
  // clock and the day picker.
  function alignLiveTail(spans, nowMs, isLiveWindow) {
    const all = spans || [];
    const plain = all.map((x) => [x.s, x.e]);
    if (!isLiveWindow) return { intervals: plain, tail: null };

    const fresh = (x) => x.open && nowMs - x.e <= LIVE_TAIL_MS;
    let t = -Infinity;
    for (const x of all) if (fresh(x) && x.e > t) t = x.e;
    if (!isFinite(t)) return { intervals: plain, tail: null };

    const intervals = all.map((x) => (fresh(x) ? [x.s, Math.max(x.e, t)] : [x.s, x.e]));
    // the level the step function holds at t — what the tail marker sits on
    let n = 0;
    for (const [s, e] of intervals) if (s <= t && e >= t) n++;
    return n > 0 ? { intervals, tail: { t, n } } : { intervals: plain, tail: null };
  }

  // concurrencyProfile sweeps aloft intervals into the instantaneous step
  // function and its summary stats:
  //   points     — breakpoints [{t, n}]: the level is n on [t, nextT); the final
  //                point is the drop back to 0. Empty when there are no intervals.
  //   maxN       — peak simultaneous agents aloft.
  //   integralMs — ∫ n dt over all time (= Σ interval durations = agent-ms).
  //   activeMs   — |{t : n ≥ 1}| (union length of the intervals).
  //   avgActive  — integralMs / activeMs: the mean number aloft over ACTIVE time
  //                (the force-multiplier figure), or null when activeMs = 0.
  // Pure; input is the ms-pair array from workIntervalsMs.
  function concurrencyProfile(intervals) {
    const events = [];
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

  // graphAwareAttention keeps the canonical Codex surface additive on the wire
  // while letting graph-aware views report what they actually draw. The legacy
  // summary remains authoritative until at least one projected canonical child
  // is present. Then agent-hours and wall-clock are derived from the same root
  // + child intervals as the aloft chart, and per-session remains a union within
  // each root lane rather than double-counting parallel children.
  function graphAwareAttention(summary, lanes) {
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

  // sessionPartLabel names one session inside a project's stacked bar: the most
  // recent names[] slug (what the session is called NOW), else leadLabel's
  // fallbacks, else "session". Private to projectHoursMs.
  function sessionPartLabel(lane) {
    const names = (lane && lane.names) || [];
    for (let i = names.length - 1; i >= 0; i--) {
      if (names[i] && names[i].label) return names[i].label;
    }
    return leadLabel(lane) || "session";
  }

  // projectHoursMs totals AGENT-TIME per project:
  //   [{project, ms, sessions, costUsd, parts}] sorted by ms descending, ties
  //   broken by project name ascending.
  //
  // A lane's contribution is the sum of its 'working' interval durations plus the
  // sum of its subagent span durations — the same aloft spans workIntervalsMs
  // collects, and with the same hygiene (unparseable or end <= start is dropped,
  // phantom subagents are skipped, and a suspect lane is held to its evidence
  // bound so this view agrees with the producer's fanout).
  // Overlapping spans within a project SUM rather than union: two agents working
  // the same wall-clock minute is two agent-minutes, which is exactly the fanout
  // this chart is meant to show.
  //
  // parts breaks the total down per contributing SESSION for stacked rendering:
  // [{label, ms, startMs, costUsd, sessionId}] ordered by lane start (roughly
  // temporal; unparseable starts carry startMs null and sort last, ties by
  // label). label comes from sessionPartLabel above; sessions === parts.length.
  // sessionId is rawSessionId — the join key for /api/summaries, so a renderer
  // can hang "what this session actually did" off a bar segment without being
  // handed the lane.
  //
  // costUsd is the project's API-equivalent subtotal from structured lane.cost
  // objects over the SAME lanes that contributed the time, so the row's total
  // always equals the sum of its parts. Legacy cost_usd aliases are ignored.
  // Null (not 0) when no contributing lane reported a supported cost at all —
  // "not recorded" and "free" are different claims, and a provider that omits
  // cost must not be shown spending nothing. Unlike the time it sits next to,
  // cost is NOT clipped at a suspect lane's evidence bound: the tokens were
  // really bought whether or not the tail that spent them was ever observed
  // closing.
  //
  // Grouping is by project_full (the pretty name) else project else "(no
  // project)" — deliberately NOT leadLabel, whose labels[] fallback would leak
  // per-session titles in as if they were projects. A lane that did no work
  // contributes no part, and a project with no work at all is dropped. Pure and
  // DOM-free; tolerant of an absent lanes array.
  function projectHoursMs(lanes) {
    const totals = new Map(); // project -> {ms, parts}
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
        if (sa.suspect) continue; // a phantom span is drawn, never credited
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

  // ---- plausibility post-check (producer side: src/view.rs) --
  // A lane nothing ever closed is drawn out to the window bound, so its tail is
  // synthesized rather than observed. The producer flags it instead of truncating
  // it — the operator has to be able to see that something was flagged — and
  // excludes the tail from every figure in `summary`.

  // suspectSinceMs is the last instant of a lane there is evidence for, or null
  // when the lane is unflagged or its timestamp is unusable. Null means "trust
  // the whole lane": a producer that does not run the check must never have its
  // lanes silently clipped, and a malformed timestamp must not erase real time.
  function suspectSinceMs(lane) {
    if (!lane || !lane.suspect || !lane.suspect_since) return null;
    const ms = Date.parse(lane.suspect_since);
    return Number.isFinite(ms) ? ms : null;
  }

  // clipSpanMs trims one [startMs, endMs] span to the part backed by evidence and
  // returns it as a fresh pair, or null when nothing survives. cutMs is a
  // suspectSinceMs() result: null means "trust the whole span".
  //
  // This is the SINGLE clip used by every client-side re-derivation of agent time
  // (laneActiveMs, workIntervalsMs, projectHoursMs, and app.js's operator lane),
  // so they cannot drift apart from each other or from the producer. It is the
  // twin of the server-side clip and agrees with it on
  // every boundary: a span starting exactly at the cut yields nothing, one ending
  // exactly at the cut is kept whole, and a zero-length or inverted span yields
  // nothing whether or not a cut applies.
  function clipSpanMs(startMs, endMs, cutMs) {
    if (!Number.isFinite(startMs) || !Number.isFinite(endMs)) return null;
    let end = endMs;
    if (cutMs != null) {
      if (startMs >= cutMs) return null;
      if (end > cutMs) end = cutMs;
    }
    if (!(end > startMs)) return null;
    return [startMs, end];
  }

  // laneActiveMs sums a lane's status intervals, held to the evidence bound so a
  // client-side "active" figure agrees with the producer's summary rather than
  // re-crediting the phantom tail the summary already subtracted.
  function laneActiveMs(lane) {
    const cut = suspectSinceMs(lane);
    let total = 0;
    for (const iv of (lane && lane.intervals) || []) {
      const span = clipSpanMs(Date.parse(iv.start), Date.parse(iv.end), cut);
      if (span) total += span[1] - span[0];
    }
    return total;
  }

  // suspectTailMs is the [start, end] of the synthesized stretch to draw as
  // untrusted, or null when there is nothing to mark.
  function suspectTailMs(lane) {
    const cut = suspectSinceMs(lane);
    if (cut == null) return null;
    const end = Date.parse(lane.end);
    if (!Number.isFinite(end) || end <= cut) return null;
    return [cut, end];
  }

  // -------------------------------------------------------------------------
  // free-time SHAPE (the histogram behind "what did the AI cost you
  // attentionally")
  //
  // A day's free-time total answers "how much", and answers it misleadingly: an
  // hour handed back as sixty one-minute gaps between interruptions is not the
  // hour that arrives as four fifteen-minute blocks. Only one of them is time
  // you could have STARTED something in. So the total gets a companion — the
  // distribution of the operator's UNINTERRUPTED free blocks (app.js's op.free:
  // stretches where agents were running and you were neither attending a window
  // nor recovering from a switch).
  // -------------------------------------------------------------------------

  // Bucket floors, in ms. Log-ish rather than linear because the interesting
  // spread is at the short end — the difference between a 30-second gap and a
  // 10-minute one is the whole question, while 70 vs 80 minutes is not.
  const FREE_BLOCK_EDGES = [0, 60e3, 5 * 60e3, 15 * 60e3, 30 * 60e3, 60 * 60e3, Infinity];
  const FREE_BLOCK_LABELS = ["<1m", "1–5m", "5–15m", "15–30m", "30–60m", "1h+"];

  // The floor for a block long enough to actually start something in. Fifteen
  // minutes is the conventional floor for a unit of focused work, and it is the
  // boundary this dashboard already draws elsewhere between a look-in and a
  // stretch of work.
  const FREE_BLOCK_DEEP_MS = 15 * 60e3;

  // The ceiling on a block that was never really free. Five minutes is not
  // enough to start anything in; it is the length of an interruption you were
  // handed back from, and counting it as free time is what lets a shredded day
  // report the same free-time total as a whole one.
  const FREE_BLOCK_FRAG_MS = 5 * 60e3;

  // freeBlockStats folds [startMs, endMs] free intervals into the distribution
  // and the figures that summarize it:
  //
  //   count/totalMs        how many blocks, and how much time in them
  //   medianMs/meanMs      the typical block (median leads: one 3-hour block
  //                        drags the mean past every block actually lived)
  //   longestMs            the best single run the day gave you
  //   deepCount/deepMs     blocks ≥ FREE_BLOCK_DEEP_MS and the time they carry
  //   deepFrac             deepMs ÷ totalMs — the share of free time that
  //                        arrived usable. THE headline: 90% and 9% can sit
  //                        under identical free-time totals.
  //   bins                 [{label, fromMs, toMs, count, ms}] for the plot
  //   maxBinCount          the tallest bin, so a renderer can scale without
  //                        walking the bins again
  //
  // Pure and DOM-free. Malformed or non-positive pairs are dropped rather than
  // counted as zero-length blocks, which would pile up a phantom "<1m" spike.
  function freeBlockStats(pairs) {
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
      // the last bin's ceiling is Infinity, so every block lands somewhere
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
      // DESCENDING, because every consumer ranks them longest-first: the shape
      // of a day is a few whole blocks and then a fringe, and that reads left to
      // right. The ascending copy above is an implementation detail of the
      // median, not something to hand out.
      blocksMs: blocks.slice().reverse(),
      bins, maxBinCount,
    };
  }

  // The four buckets the card reads its work blocks off in. The six-bin histogram
  // above describes a distribution; this answers the question actually being
  // asked, which is "how much of it came back in a form I could use" — and four
  // is the most a legend can carry while still being readable at a glance.
  //
  // The edges are not new numbers. 5m is FREE_BLOCK_FRAG_MS (the interruption
  // gap that was never really free) and 15m is FREE_BLOCK_DEEP_MS (the floor for
  // starting something), so buckets 1+2 are exactly the "usable" share the card
  // brackets, and 4 is exactly the fringe. The hour on top splits the usable
  // half into "a clear run" and "a work block", which is the distinction between
  // a day you could take a project into and one you could only take a task into.
  //
  // Ordered LONGEST FIRST, matching the ranked plot's left-to-right. `gloss` is
  // the bucket in three words (it goes in a tooltip title beside the label);
  // `note` is the clause that says what that length is good for, kept separate
  // so a renderer can join the two without ending up with two dashes in one
  // sentence.
  const FREE_BUCKETS = [
    { key: "clear", label: "1h+",    minMs: 60 * 60e3,    maxMs: Infinity,
      gloss: "a long run", note: "agents ran an hour or more without you" },
    { key: "block", label: "15m–1h", minMs: FREE_BLOCK_DEEP_MS, maxMs: 60 * 60e3,
      gloss: "a solid stretch", note: "agents ran a quarter hour or more without you" },
    { key: "look",  label: "5–15m",  minMs: FREE_BLOCK_FRAG_MS, maxMs: FREE_BLOCK_DEEP_MS,
      gloss: "a short stretch", note: "agents needed you again within a quarter hour" },
    { key: "gap",   label: "<5m",    minMs: 0,            maxMs: FREE_BLOCK_FRAG_MS,
      gloss: "a gap", note: "agents needed you again within minutes" },
  ];

  // freeBucketStats folds block LENGTHS (ms, any order) into those four buckets.
  // Each bucket carries its own blocks, longest first, so a renderer can draw
  // them per bucket without re-sorting; frac is the bucket's share of total time
  // back, which is the figure the card exists to print. Pure and DOM-free.
  function freeBucketStats(blocksMs) {
    const out = FREE_BUCKETS.map((b) => ({ ...b, count: 0, ms: 0, frac: null, blocksMs: [] }));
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

  // -------------------------------------------------------------------------
  // memory (/api/memory — its own surface, deliberately NOT the timeline
  // envelope; see README "Memory"). Shape:
  //
  //   {sessions: {"<session_id>": {peak_agent_bytes, avg_agent_bytes,
  //                                peak_tree_bytes, avg_tree_bytes,
  //                                mem: [{ts, agent, tree}]}},
  //    pressure: [{ts, avail_bytes, psi_avg10, psi_stall_us}]}
  //
  // Bytes are Pss + SwapPss; averages are TIME-WEIGHTED by the producer. The
  // agent/tree split is what matters: subagents have no PIDs, so `tree − agent`
  // is the only figure that captures what spawned work cost. Container
  // providers report the tree only — no agent split, because a
  // container total has no meaningful inner boundary — so the agent-side
  // figures are ABSENT there rather than zero, and every accessor below keeps
  // absent distinguishable from zero all the way to the caller.
  // -------------------------------------------------------------------------

  // finiteOrNull normalizes a maybe-missing numeric field. Absent, null, and
  // non-numeric all collapse to null, which reads as "no data" downstream;
  // a real 0 survives as 0.
  function finiteOrNull(v) {
    return Number.isFinite(v) ? v : null;
  }

  // fmtBytes renders a memory figure at the scale an operator reads memory in.
  // Terse like fmtUSD: null/absent is "—" (no data), a real zero is "0 MB", and
  // anything under a megabyte is "<1 MB" rather than a run of decimal noise.
  // Units are binary (MiB/GiB) with the customary MB/GB labels, matching what
  // `free -h` and htop show for the same process on the same machine.
  const BYTES_MB = 1024 * 1024;
  const BYTES_GB = 1024 * BYTES_MB;
  function fmtBytes(bytes) {
    if (!Number.isFinite(bytes)) return "—";
    if (bytes <= 0) return "0 MB";
    if (bytes >= BYTES_GB) return (bytes / BYTES_GB).toFixed(1).replace(/\.0$/, "") + " GB";
    if (bytes >= BYTES_MB) return Math.round(bytes / BYTES_MB) + " MB";
    return "<1 MB";
  }

  // spawnedBytes is what the spawned work cost: the process tree minus the agent
  // process itself. FLOORED AT 0 — agent and tree are read a moment apart, so a
  // shrinking tree can sample below its own agent and a raw subtraction would
  // render a negative "spawned" figure that is pure sampling skew. Null when
  // either side is missing, so a tree-only (container) provider reads as "no
  // split available" rather than falsely attributing the whole tree to subagents.
  function spawnedBytes(treeBytes, agentBytes) {
    if (!Number.isFinite(treeBytes) || !Number.isFinite(agentBytes)) return null;
    return Math.max(0, treeBytes - agentBytes);
  }

  // memoryRecords joins a lane to its /api/memory entries. The merged endpoint
  // namespaces session keys by provider exactly as lane.session_id is, so the
  // lane's own id is the primary key; rawSessionId is tried for a single-provider
  // payload that was never namespaced, and laneIdentity's "pid:<n>" for the
  // stretch a session spends unidentified — it emits samples from the moment its
  // process is discovered but receives its id only at its first agent hook, and a
  // lane that has not been identified either is keyed the same way.
  //
  // ALL matching records, not the first — one session can hold two of them at
  // once. The id arrives at an agent hook and does not survive a daemon restart,
  // so a session running across one emits samples under its real id, then under
  // "pid:<n>" until its next hook, then under its id again. Taking the first
  // match reported whichever stretch happened to be looked up first: measured on
  // a live machine after a restart, an idle session had 1 sample under its id and
  // 18 under its pid, and the hover showed the 1.
  //
  // A claim is one record plus the samples of it this lane is entitled to. The
  // id-keyed record names this session and nothing else, so the lane takes it
  // whole. The pid bucket is claimed by inference and is bounded to the lane's
  // own span: a pid outlives the session wearing it, so over a long enough window
  // one bucket can hold the unidentified stretches of two sessions that ran on
  // that pid in turn, and only the overlap is this lane's.
  function memoryRecords(lane, memory) {
    const sessions = memory && memory.sessions;
    if (!lane || !sessions) return [];
    // The pid key is built here rather than taken from laneIdentity, which yields
    // the session id whenever there is one — the very case that has to reach for
    // the pid bucket as well. Both spellings are tried: the merged endpoint
    // namespaces EVERY key by provider, "pid:<n>" included, so a lane in a
    // multi-provider view is looking for "claude:pid:<n>"; a single-provider
    // payload is not namespaced at all and carries the bare form.
    const bare = lane.pid != null ? "pid:" + lane.pid : null;
    const byPid = bare && lane.provider ? lane.provider + ":" + bare : null;
    const out = [];
    const seen = new Set();
    for (const key of [lane.session_id, rawSessionId(lane), byPid, bare]) {
      if (!key || seen.has(key)) continue;
      seen.add(key);
      const record = sessions[key];
      if (!record) continue;
      // A record reached by two keys is one claim, not two: an unidentified
      // lane's identity IS its pid key.
      if (out.some((c) => c.record === record)) continue;
      const inferred = (key === byPid || key === bare) && key !== lane.session_id;
      out.push({ record, samples: claimedSamples(record, lane, inferred), inferred });
    }
    return out;
  }

  // claimedSamples is a record's series as this lane may read it — whole for a
  // record it owns by id, bounded to the lane's span for one it claims by pid.
  // An unusable lane bound fails open rather than dropping the series.
  function claimedSamples(record, lane, inferred) {
    const samples = memSamples(record);
    if (!inferred) return samples;
    const from = Date.parse(lane && lane.start);
    const to = Date.parse(lane && lane.end);
    if (!Number.isFinite(from) || !Number.isFinite(to)) return samples;
    return samples.filter((s) => s.ts >= from && s.ts <= to);
  }

  // mergedSamples is the union of the claims' series in time order.
  function mergedSamples(claims) {
    if (claims.length <= 1) return claims.length ? claims[0].samples : [];
    const all = [];
    for (const claim of claims) all.push(...claim.samples);
    return all.sort((a, b) => a.ts - b.ts);
  }

  // claimStat combines one figure across the claims describing a single session.
  // Peaks take the maximum, which is exact. Averages are re-weighted by each
  // claim's span, which is what time-weighted averages compose to. A claim taken
  // whole reports the producer's scalars, keeping the pre-thinning accuracy that
  // reading them off a bounded series would lose; a claim the span actually cut
  // has to be re-derived from what survived, since the producer's figures then
  // describe more than this lane may count. Where nothing spans any time, a plain
  // mean is the only thing left to say.
  function claimStat(claims, peakKey, avgKey) {
    let peak = null;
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
    let avg = null;
    if (span > 0) avg = Math.round(weighted / span);
    else if (flat.length) avg = Math.round(flat.reduce((x, y) => x + y, 0) / flat.length);
    return { peak, avg };
  }

  // claimFigures is one claim's {peak, avg, span}: the producer's scalars when
  // the claim is whole, re-derived over the surviving samples when it was cut.
  function claimFigures(claim, peakKey, avgKey) {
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

  // memSamples parses a record's mem[] series into sorted epoch-ms samples,
  // dropping any whose timestamp is unusable. Missing agent/tree values survive
  // as null (a container sample has no agent side) rather than as 0.
  function memSamples(record) {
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

  // seriesStats re-derives {peak, avg} for one key over an already-clipped
  // sample series, or null when no sample carries that key. The average is
  // TIME-WEIGHTED to match how the producer computes its avg_* scalars: each
  // sample is weighted by the gap to the next one, and the last sample inherits
  // the preceding gap so a single-sample series still averages to its own value.
  function seriesStats(samples, key) {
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

  // laneMemory is the per-session memory readout for a lane, or NULL when that
  // session has no memory data at all. Null is the whole point: it lets the UI
  // say "not measured" (a provider without memory support, a non-Linux host, a
  // session that predates sampling) instead of drawing a confident 0 MB.
  //
  //   {peakAgentBytes, avgAgentBytes, peakTreeBytes, avgTreeBytes,
  //    peakSpawnedBytes, avgSpawnedBytes, samples, clipped}
  //
  // The producer's scalars are used as-is — they are the authority, and their
  // averages are time-weighted over the real sample cadence. The ONE exception
  // is the laneActiveMs precedent: a SUSPECT lane's tail is synthesized, so any
  // figure re-derived client-side has to stop at suspect_since or it disagrees
  // with the producer. When such a lane ships its mem[] series we recompute
  // peak/avg over the trusted prefix and flag `clipped`; with no series to clip
  // we fail open and keep the scalars, exactly as suspectSinceMs fails open on
  // an unusable timestamp. A lane whose every sample lands in the synthesized
  // tail has nothing evidenced left and returns null.
  function laneMemory(lane, memory) {
    const records = memoryRecords(lane, memory);
    if (!records.length) return null;

    let agent = claimStat(records, "peak_agent_bytes", "avg_agent_bytes");
    let tree = claimStat(records, "peak_tree_bytes", "avg_tree_bytes");
    let samples = mergedSamples(records);

    const cut = suspectSinceMs(lane);
    const clipped = cut != null && samples.length > 0;
    if (clipped) {
      samples = samples.filter((s) => s.ts <= cut); // the bound is itself evidence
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

  // memoryWindow is laneMemory narrowed to [startMs, endMs] — what a lane's
  // memory did during ONE interval, for the interval tooltip. Same result shape
  // minus the scalars' provenance: everything here is re-derived from the
  // samples, because the producer's scalars describe the whole session and
  // there is nothing per-interval to fall back on.
  //
  // NULL when the session has no series covering the window. That is the common
  // case for a short interval and it must stay silent rather than borrowing the
  // session-wide figure, which would quietly attribute a later balloon to an
  // earlier interval — precisely the misreading this view exists to prevent.
  //
  // The window is clipped to the lane's trusted span for the same reason
  // laneMemory clips: samples inside a synthesized tail are not evidence.
  function memoryWindow(lane, memory, startMs, endMs) {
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

  // pressureWindow summarizes machine-wide memory pressure over [startMs,
  // endMs] (inclusive both ends) for an interval tooltip:
  //
  //   {totalStallUs, stallFraction, minAvailBytes, peakPsiAvg10, samples, windowMs}
  //
  // psi_stall_us is a DELTA over ONE SAMPLE'S INTERVAL — microseconds the
  // machine spent stalled since the previous sample. The deltas TILE the
  // window, so the fold is a SUM, never a peak. A peak of raw deltas is only
  // comparable while every interval is the same length: a 30-second gap's delta
  // dwarfs a 5-second tick's because it covers six times the wall clock, not
  // because the machine was worse. And cadence goes irregular exactly when the
  // daemon is starved, restarted, or the box is thrashing — the OOM
  // neighbourhood this surface exists to explain — so a peak would spike on a
  // MISSED TICK and read as "the machine stalled hard here" when the truth is
  // "we stopped looking here". That is the one lie this surface must not tell.
  //
  // stallFraction (totalStallUs over the window's wall clock) is the share of
  // the window spent stalled, comparable across windows of any length, and the
  // figure to lead with. avail_bytes is a level rather than a delta, hence its
  // MINIMUM: the tightest the headroom got. peakPsiAvg10 is likewise a level —
  // the decaying average at its worst — kept as the human-readable glance.
  //
  // Known, accepted edge: the delta on the window's FIRST sample partially
  // covers time before startMs, so a short window can over-attribute slightly
  // (and stallFraction can exceed 1). Deliberately not corrected for — clamping
  // would hide the tiling rather than fix it, and a renderer showing a percent
  // can cap it at display time.
  //
  // NULL when no sample falls in the window: the series does not cover every
  // interval the timeline can show (it starts when sampling started, and older
  // samples age out). Absent stays absent inside the result too — a window whose
  // samples carry no PSI reports totalStallUs null, never 0, because "not
  // measured" and "never stalled" are different claims and the tooltip trades on
  // the difference. Pressure is machine-wide and never clipped per lane: it
  // belongs to the host, not to any one session.
  function pressureWindow(memory, startMs, endMs) {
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

  // -------------------------------------------------------------------------
  // session summary rendering (session-digest records from /api/summaries)
  //
  // A record is {name, description, tasks?, summary}: tasks carries the
  // session's DISTINCT work items and summary the framing prose. Pre-v2 records
  // (and genuinely single-task sessions) have no tasks and must keep rendering
  // exactly as prose alone. These helpers return HTML STRINGS — no DOM — so the
  // node suite can assert on them.
  // -------------------------------------------------------------------------

  // escapeHTML is private to this module: summary text is model-written and is
  // interpolated into innerHTML, so every field is escaped on the way out.
  // (app.js keeps its own copy for the rest of the UI.)
  function escapeHTML(s) {
    return String(s == null ? "" : s).replace(/[&<>"']/g, (c) =>
      ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  }

  // summaryTasks is a record's task bullets, trimmed and with empties dropped.
  // A tasks field that is not an array yields none: the shipped endpoint always
  // sends an array, but the helper must not throw on a record it did not write.
  function summaryTasks(summary) {
    const tasks = summary && summary.tasks;
    if (!Array.isArray(tasks)) return [];
    return tasks
      .map((task) => String(task == null ? "" : task).trim())
      .filter((task) => task !== "");
  }

  // summaryBodyHTML renders the body of the pinned session card: the task
  // bullets first, then the framing prose beneath them. With no tasks it is the
  // prose-only body the card has always shown.
  function summaryBodyHTML(summary) {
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

  // summaryHintText is the hover tooltip's click affordance.
  //
  // It never comes back empty. The hover is a GLANCE now — name, span,
  // one-liner, three figures — and every session bar pins a card holding what
  // the glance leaves out: identity, the token breakdown, the machine's
  // readings, and (when the digest reached this session) its steps and
  // narrative. So there is always something behind the click, and the only
  // question left for this function is how precisely it can promise it. A step
  // count is the sharpest promise available; "details" is the floor.
  //
  // The description stays on the hover and the bullets stay off it: bullets are
  // the reason to click, not a second tooltip.
  function summaryHintText(summary) {
    const count = summaryTasks(summary).length;
    if (count > 1) return `click for ${count} steps`;
    if (count === 1 || (summary && summary.summary)) return "click for the session summary";
    return "click for details";
  }

  // -------------------------------------------------------------------------
  // token spend rendering (digest.tokens from /api/summaries)
  //
  // A record is {main, sidechain?, byModel?}, each bucket carrying raw counts:
  // inputFresh (the UNCACHED REMAINDER of the prompt, not the prompt),
  // cacheCreation, cacheRead, output, peakTurnInput, responses. The components
  // are raw on purpose,
  // so forming the two figures a reader wants is this layer's job.
  // -------------------------------------------------------------------------

  // fmtTokens renders a count compactly. A busy session reads tens of millions
  // of cached tokens, so the raw integer is unscannable and the exact digits
  // carry no decision.
  function fmtTokens(n) {
    if (!Number.isFinite(n)) return "—";
    if (n < 1e3) return String(Math.round(n));
    if (n < 1e6) return (n / 1e3).toFixed(n < 1e4 ? 1 : 0).replace(/\.0$/, "") + "k";
    if (n < 1e9) return (n / 1e6).toFixed(n < 1e7 ? 1 : 0).replace(/\.0$/, "") + "M";
    return (n / 1e9).toFixed(1).replace(/\.0$/, "") + "B";
  }

  // shortModel drops the parts of a model id that are constant across the whole
  // breakdown: every model here is a Claude one, and the dated suffix
  // distinguishes releases nobody is comparing in a tooltip.
  function shortModel(model) {
    return String(model == null ? "" : model).replace(/^claude-/, "").replace(/-\d{8}$/, "");
  }

  // tokenBilled is what a bucket actually paid for on the input side: the
  // uncached remainder PLUS the cache write PLUS the cache read, because every
  // turn genuinely resends the whole conversation. Reporting inputFresh as
  // "input" would be off by three orders of magnitude — it is frequently 2.
  function tokenBilled(counts) {
    if (!counts) return 0;
    return (counts.inputFresh || 0) + (counts.cacheCreation || 0) + (counts.cacheRead || 0);
  }

  // tokenTotals folds a record into the figures the UI shows, or null when
  // there is nothing to show. Main and sidechain are summed for the headline —
  // a subagent's tokens are still this session's spend — with the delegated
  // share kept separately so the split stays visible.
  function tokenTotals(tokens) {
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
      // Peak context is the MAIN chain's high-water mark alone. A subagent runs
      // its own conversation in its own window, so folding its peak in here
      // would report a context size that never existed.
      peakContext: main.peakTurnInput || 0,
      delegatedOutput: side ? side.output || 0 : 0,
      delegatedResponses: side ? side.responses || 0 : 0,
      models,
    };
  }

  // tokenRowsHTML renders a record as rows. Output leads because it is the
  // expensive half; billed input follows with the cache split beneath it, since
  // cache reads are roughly a tenth the price and dominate the raw input number
  // — one undifferentiated "input" figure would read as a bill ten times the
  // real one. Returns "" for no data, so a session that never called the API
  // renders exactly as before.
  //
  // rowClass is the caller's row style: the tooltip and the pinned card scope
  // their row rules separately (.tooltip .t-row, .popout .po-row), so an
  // unstyled row is what a hardcoded class would buy on the other surface.
  function tokenRowsHTML(tokens, rowClass) {
    const t = tokenTotals(tokens);
    if (!t) return "";
    const cls = rowClass || "t-row";
    const row = (html) => `<div class="${cls}">${html}</div>`;
    const turns = (n) => `${n} turn${n === 1 ? "" : "s"}`;

    // Three short rows rather than two long ones: the tooltip is ~44 monospace
    // columns wide, and a row that wraps reads as two ragged half-facts. Each
    // row is a pair that belongs together — volume, then the cache split that
    // explains it, then the shape of the session.
    let html = row(`tokens <b>${fmtTokens(t.output)}</b> out · <b>${fmtTokens(t.billedInput)}</b> in`);
    html += row(`<span class="dim">cache</span> ${fmtTokens(t.cacheRead)} read`
      + ` · ${fmtTokens(t.cacheCreation)} written`);
    html += row(`<span class="dim">peak ctx</span> ${fmtTokens(t.peakContext)}`
      + ` · <span class="dim">${turns(t.responses)}</span>`);
    if (t.delegatedOutput > 0) {
      html += row(`<span class="dim">delegated</span> ${fmtTokens(t.delegatedOutput)} out`
        + ` <span class="dim">over ${turns(t.delegatedResponses)}</span>`);
    }
    // One model needs no breakdown; several do, because a session total is not
    // convertible to a cost figure without knowing which model spent what.
    if (t.models.length > 1) {
      html += row(t.models
        .map((m) => `<span class="dim">${escapeHTML(m.label)}</span> ${fmtTokens(m.output)}`)
        .join(" · "));
    }
    return html;
  }

  // normalizeView validates a chart-view name, resolving "bars" — the sessions
  // view's pre-rename spelling — so persisted `sb-view` choices and old ?view=
  // links keep working. Returns null for anything that isn't a view, which both
  // call sites treat as "fall back to the default".
  function normalizeView(view) {
    if (view === "bars") return "sessions";
    if (view === "sessions" || view === "line" || view === "projects" || view === "tools") return view;
    return null;
  }

  // ---------------------------------------------------------------------------
  // ISO calendar arithmetic (the date popover)
  //
  // A day here is a plain YYYY-MM-DD string, and the string is the truth — not
  // an instant. So every step below runs in UTC on the parsed parts: local
  // midnight plus setDate() lands on the wrong day in any zone whose DST
  // transition falls at midnight, and there is no clock in a calendar grid to
  // absorb the hour. UTC has no transitions, so day arithmetic is exact ms.
  // ---------------------------------------------------------------------------

  const DAY_MS = 86400e3;

  // parseISODate returns the UTC epoch ms of a YYYY-MM-DD day, or NaN. Strict
  // about shape: Date.parse would happily take "2026" or an RFC3339 instant,
  // and either would silently move the grid to a day the caller never named.
  function parseISODate(iso) {
    if (typeof iso !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(iso)) return NaN;
    const t = Date.parse(iso + "T00:00:00Z");
    // round-trip check: Date.parse accepts 2026-02-31 and rolls it into March
    return Number.isFinite(t) && new Date(t).toISOString().slice(0, 10) === iso ? t : NaN;
  }

  // localDayBoundsMs turns a YYYY-MM-DD into the LOCAL calendar day it names:
  // [midnight, next midnight) in epoch ms. The date arithmetic ABOVE is UTC
  // because it walks a calendar grid; this is the other job — locating a named
  // day on the wall clock — and it has to be local, because switchboard-ctl's
  // --day is a local day and the
  // window we draw must be the window we asked for. Built by handing day+1 to
  // the Date constructor rather than adding 24h, so the two DST days of the year
  // come out 23h and 25h wide, exactly like the data inside them. NaN bounds for
  // anything that is not a date.
  function localDayBoundsMs(iso) {
    if (!Number.isFinite(parseISODate(iso))) return { t0: NaN, t1: NaN };
    const [y, m, d] = iso.split("-").map(Number);
    return {
      t0: new Date(y, m - 1, d, 0, 0, 0, 0).getTime(),
      t1: new Date(y, m - 1, d + 1, 0, 0, 0, 0).getTime(),
    };
  }

  // dayWindowMs frames the plot on the whole DAY rather than on the stretch that
  // happened to be busy. An empty morning is a fact about the day — a window
  // that starts at the first session cannot show it, and two days drawn at the
  // same scale are not the same width, so nothing is comparable across a day
  // step either.
  //
  // `nowMs` is the live edge: the day in progress runs midnight → now, since a
  // day still being written has no future to draw, while a closed day runs the
  // full midnight → midnight. Data always widens the window and never narrows
  // it — a session that started before midnight, or a live tail that has run
  // past a sample of `now`, is drawn whole rather than clipped to the calendar.
  //
  // Falls back to the data's own bounds when `iso` is not a date, which is what
  // a caller with no committed day (or a range) gets.
  function dayWindowMs(iso, dataT0, dataT1, nowMs) {
    const day = localDayBoundsMs(iso);
    if (!Number.isFinite(day.t0)) return { t0: dataT0, t1: dataT1 };
    // Data that does not touch the named day at all is not that day's data — a
    // mislabeled payload, or the dev stub, which serves one fixture whatever day
    // is asked of it. Uniting the two would draw a window weeks wide with two
    // specks in it, so the data's own bounds win outright.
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

  // stepISODate walks a day forward or back. Returns the input unchanged when
  // it isn't a date, so a caller stepping a blank field can't manufacture one.
  function stepISODate(iso, days) {
    const t = parseISODate(iso);
    if (!Number.isFinite(t)) return iso;
    return new Date(t + days * DAY_MS).toISOString().slice(0, 10);
  }

  // clampISODate holds a day at or below `max` — the dashboard reports what has
  // already happened, so every path that names a day passes through here and
  // none of them can reach past today. Fixed-width ISO days sort as strings, so
  // the comparison is the whole job. Returns the input unchanged when either
  // side isn't a date, matching stepISODate: clamping a blank field must not
  // manufacture a day the caller never named.
  function clampISODate(iso, max) {
    if (!Number.isFinite(parseISODate(iso))) return iso;
    if (!Number.isFinite(parseISODate(max))) return iso;
    return iso > max ? max : iso;
  }

  // stepISOMonth pages a month at a time, holding the day of the month where it
  // fits and CLAMPING where it doesn't: 31 Mar back a month is 28 Feb, not 3
  // Mar. Rolling over instead would make paging non-reversible — page back then
  // forward and you would land in a different month than you started in.
  function stepISOMonth(iso, months) {
    const t = parseISODate(iso);
    if (!Number.isFinite(t)) return iso;
    const d = new Date(t);
    const target = new Date(Date.UTC(d.getUTCFullYear(), d.getUTCMonth() + months, 1));
    const y = target.getUTCFullYear(), m = target.getUTCMonth();
    const lastDay = new Date(Date.UTC(y, m + 1, 0)).getUTCDate();
    return new Date(Date.UTC(y, m, Math.min(d.getUTCDate(), lastDay))).toISOString().slice(0, 10);
  }

  // monthGrid lays out the month containing `iso` the way a calendar draws it:
  // 42 cells, SUNDAY-first — the page speaks ISO dates everywhere, but the week
  // it draws is the one the reader keeps, and this reader's week starts on
  // Sunday. Always six rows, even when five would hold the month, so the
  // popover never changes height (and never moves the day under the cursor)
  // as the user pages through months. Returns null for a non-date.
  //
  // Keep the .cal-dow header row in index.html in step with this: the grid says
  // which weekday each column IS, and that row is the only thing that says so
  // on screen.
  function monthGrid(iso) {
    const t = parseISODate(iso);
    if (!Number.isFinite(t)) return null;
    const anchor = new Date(t);
    const year = anchor.getUTCFullYear(), month = anchor.getUTCMonth();
    const first = Date.UTC(year, month, 1);
    // getUTCDay is already Sunday-based (0=Sun), so the lead is the day itself.
    const lead = new Date(first).getUTCDay();
    const cells = [];
    for (let i = 0; i < 42; i++) {
      const d = new Date(first - lead * DAY_MS + i * DAY_MS);
      cells.push({
        iso: d.toISOString().slice(0, 10),
        day: d.getUTCDate(),
        inMonth: d.getUTCFullYear() === year && d.getUTCMonth() === month,
      });
    }
    return { year, month, cells };
  }

  // VIEW_ORDER is the left-to-right order of the footer's view switcher, and so
  // the order Tab / Shift+Tab walk. Keep it in step with the buttons in
  // index.html: the keyboard must land where the eye expects the glider to go.
  const VIEW_ORDER = ["sessions", "line", "projects", "tools"];

  // stepView returns the view `delta` places along VIEW_ORDER, wrapping at both
  // ends so the cycle has no dead key — Tab past projects lands back on
  // sessions, Shift+Tab off sessions lands on projects. An unrecognized current
  // view is treated as the default (sessions), so a corrupted `sb-view` costs
  // one keypress rather than wedging the cycle.
  function stepView(view, delta) {
    const from = VIEW_ORDER.indexOf(normalizeView(view) || "sessions");
    const n = VIEW_ORDER.length;
    return VIEW_ORDER[(((from + delta) % n) + n) % n];
  }

  // scaleGeometry resolves the footer's px/hour setting against the window on
  // screen. The plot never draws narrower than its container — a short window
  // would otherwise shrink into a corner and leave dead space — so the density
  // actually drawn is the setting FLOORED at "the window exactly fills the
  // width" (fit). The two are not the same number, and the gap is the whole
  // reason this is a shared function: a 100-minute window in a 1100px plot fits
  // at ~670 px/h, so every setting below that draws identically. Reporting or
  // stepping the raw setting there moves a label while the chart holds still.
  // Callers read `effective` for the readout, step off `effective`, and bound
  // the buttons with canZoomIn/canZoomOut.
  function scaleGeometry(spanMs, fitPlotW, pxPerHour, min, max) {
    const hours = spanMs > 0 ? spanMs / 3600e3 : 0;
    // a zero-length window has no density to speak of: no floor, draw to fit
    const fit = hours > 0 ? fitPlotW / hours : 0;
    const effective = Math.max(pxPerHour, fit);
    return {
      plotW: Math.max(fitPlotW, hours * pxPerHour),
      fit,
      effective,
      // a step that lands under the floor redraws the same pixels, so the
      // button that can only do that is spent — floor and ceiling both bound.
      canZoomOut: effective > Math.max(min, fit) + 0.5,
      canZoomIn: effective < max - 0.5,
      // at the floor the chart is showing the whole window with nothing to
      // scroll; the readout is fit's number, not the setting's.
      atFit: fit > 0 && pxPerHour <= fit,
    };
  }

  function callsOverlappingMs(calls, startMs, endMs, limit = 3) {
    if (!Array.isArray(calls)) return [];
    const hits = [];
    for (const call of calls) {
      const a = Date.parse(call && call.start), b = Date.parse(call && call.end);
      if (!(Number.isFinite(a) && Number.isFinite(b) && b > a)) continue;
      const overlap = Math.min(b, endMs) - Math.max(a, startMs);
      if (overlap > 0) hits.push({ call, overlap });
    }
    hits.sort((x, y) => y.overlap - x.overlap);
    return hits.slice(0, limit).map((hit) => hit.call);
  }

  function rankWaitCategories(summary) {
    const categories = summary && Array.isArray(summary.categories) ? summary.categories : [];
    const rows = categories
      .filter((c) => c && Number.isFinite(c.ms) && c.ms > 0)
      .map((c) => ({ category: String(c.category || "other"), ms: c.ms, runs: Number.isFinite(c.runs) ? c.runs : 0,
        longest: Array.isArray(c.longest) ? c.longest : [] }))
      .sort((a, b) => b.ms - a.ms);
    const top = rows.length ? rows[0].ms : 0;
    return rows.map((row) => ({ ...row, pct: top > 0 ? (row.ms / top) * 100 : 0 }));
  }

  function truncateText(text, max) {
    const value = String(text == null ? "" : text);
    return value.length > max ? value.slice(0, max - 1) + "\u2026" : value;
  }

  return {
    callsOverlappingMs, rankWaitCategories, truncateText,
    scaleGeometry,
    laneIdentity, laneFlagKey, rawSessionId, laneProvider, providerLabel, billingProviderLabel, providerLegend, adaptProviderTimeline,
    normalizedCost, apiEquivalentCost, costCoveragePercent, routeCosts, billingMismatches,
    leadLabel, nameSegments, buildBar, buildBars,
    spanInefficiency, switchArrivals, presenceSplitMs, awayIdleMs,
    deflickerIntervals, deflickerLanes, shownStatus, FLICKER_MS,
    packLanes, aloftSpans, workIntervalsMs, concurrencyProfile, graphAwareAttention,
    alignLiveTail,
    projectHoursMs, suspectSinceMs, clipSpanMs, laneActiveMs, suspectTailMs,
    freeBlockStats, FREE_BLOCK_DEEP_MS, FREE_BLOCK_FRAG_MS,
    freeBucketStats, FREE_BUCKETS,
    fmtBytes, spawnedBytes, laneMemory, memoryWindow, pressureWindow,
    summaryTasks, summaryBodyHTML, summaryHintText, normalizeView,
    fmtTokens, shortModel, tokenBilled, tokenTotals, tokenRowsHTML,
    VIEW_ORDER, stepView,
    parseISODate, stepISODate, stepISOMonth, clampISODate, monthGrid,
    localDayBoundsMs, dayWindowMs,
  };
});
