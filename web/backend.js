"use strict";

(function (root) {
  const STATUS = ["", "working", "idle", "permission", "dormant", "suspended", "limited", "waiting", "scheduled"];
  const capabilities = { flags: false, summaries: true, memory: false, billing: false, plan: false };
  const iso = (ms) => new Date(ms).toISOString();

  function union(pairs) {
    const out = [];
    for (const [a, b] of pairs.filter(([a, b]) => b > a).sort((a, b) => a[0] - b[0])) {
      const last = out[out.length - 1];
      if (last && last[1] >= a) last[1] = Math.max(last[1], b);
      else out.push([a, b]);
    }
    return out;
  }

  function intersect(a, b) {
    a = union(a); b = union(b);
    const out = [];
    for (let i = 0, j = 0; i < a.length && j < b.length;) {
      const lo = Math.max(a[i][0], b[j][0]), hi = Math.min(a[i][1], b[j][1]);
      if (hi > lo) out.push([lo, hi]);
      if (a[i][1] < b[j][1]) i++; else j++;
    }
    return out;
  }

  function subtract(a, b) {
    b = union(b);
    const out = [];
    for (const [start, stop] of union(a)) {
      let at = start;
      for (const [lo, hi] of b) {
        if (hi <= at) continue;
        if (lo >= stop) break;
        if (lo > at) out.push([at, lo]);
        at = Math.max(at, hi);
      }
      if (at < stop) out.push([at, stop]);
    }
    return out;
  }

  function duration(pairs) { return pairs.reduce((sum, [a, b]) => sum + b - a, 0); }

  function adaptSwitchboardTimeline(data, now = Date.now()) {
    if (!data || data.v !== 1 || !Number.isFinite(data.t0)) return data;
    const t0 = data.t0;
    const limit = Math.max(t0, Math.min(now, data.window_end));
    const endAt = (offset, length) => length == null ? limit : Math.min(t0 + offset + length, data.window_end);
    const waitPairs = (spans) => union((spans || []).map(([offset, length]) => [Math.max(t0, t0 + offset), endAt(offset, length)]));
    const waitSpans = (pairs) => pairs.map(([a, b]) => ({ start: iso(a), end: iso(b) }));
    const callSpans = (calls) => (Array.isArray(calls) ? calls : []).map(([offset, length, category, command, description]) => ({
      start: iso(Math.max(t0, t0 + offset)), end: iso(endAt(offset, length)),
      category: category || "", command: command || "", description: description || "",
    })).filter((call) => Date.parse(call.end) > Date.parse(call.start));
    const details = data.detail || {};
    const byStatus = Object.fromEntries(STATUS.map((status) => [status, 0]));
    const allWork = [];
    let fanout = 0, perSession = 0, sessionMs = 0, toolMs = 0, permissionMs = 0;
    const lanes = [];
    for (const source of data.lanes || []) {
      const start = t0 + source.start;
      const end = source.end == null ? limit : Math.min(t0 + source.end, data.window_end);
      if (end <= start) continue;
      const detail = (details.sessions || {})[source.id] || {};
      const intervals = [];
      let offset = source.start;
      const work = [];
      const laneWaits = waitPairs(source.tool_waits);
      let previous = Number.isInteger(source.before) ? STATUS[source.before] || "" : "";
      for (const [length, code] of source.segments || []) {
        const a = Math.max(start, t0 + offset);
        const b = Math.min(end, endAt(offset, length));
        const status = STATUS[code] || "";
        if (b > a) {
          const interval = { start: iso(a), end: iso(b), status };
          if (status === "suspended" && previous && previous !== "suspended") interval.underlying = previous;
          intervals.push(interval);
          byStatus[status] += (b - a) * 1e6;
          if (status === "working") {
            work.push(...subtract([[a, b]], laneWaits));
            sessionMs += b - a;
            toolMs += duration(intersect(laneWaits, [[a, b]]));
          }
          if (status === "permission") {
            sessionMs += b - a;
            permissionMs += b - a;
          }
          if (status === "waiting") {
            sessionMs += b - a;
            toolMs += b - a;
          }
        }
        if (status !== "suspended") previous = status;
        if (length != null) offset += length;
      }
      const subagents = [];
      for (const child of source.children || []) {
        if (child.id.startsWith("wf_")) continue;
        const childDetail = (details.agents || {})[child.id] || {};
        const activity = union((child.activity || []).map(([offset, length]) => [Math.max(t0, t0 + offset), endAt(offset, length)]));
        const attention = (child.attention || []).map(([offset, length, reason]) => ({
          start: iso(t0 + offset), end: iso(endAt(offset, length)), reason: reason === 1 ? "user_input" : "approval",
        })).filter((span) => Date.parse(span.end) > Date.parse(span.start));
        const childWaits = waitPairs(child.tool_waits);
        const openActivity = (child.activity || []).some((span) => span[1] == null);
        const openAttention = (child.attention || []).find((span) => span[1] == null);
        const geometry = activity.length ? activity : union(attention.map((span) => [Date.parse(span.start), Date.parse(span.end)]));
        for (const [a, b] of geometry) {
          subagents.push({ tool_use_id: child.id, agent_type: child.type || childDetail.name || "subagent",
            description: child.description || childDetail.description || "", workflow_id: child.workflow_id || "",
            workflow_name: (source.workflows || []).find((run) => run.id === child.workflow_id)?.name || "",
            workflow_phase: child.phase || "", start: iso(a), end: iso(b), attention,
            runtime: openActivity ? "active" : "idle", lifecycle: openActivity ? "running" : "ended",
            attention_state: openAttention ? (openAttention[2] === 1 ? "user_input" : "approval") : "none",
            canonical_agent: source.agent === "codex", attention_only: !activity.length, suspect: !!child.suspect || !activity.length,
            suspect_reason: child.suspect_reason || "", tool_waits: waitSpans(intersect(childWaits, [[a, b]])),
            tool_calls: callSpans(child.tool_calls) });
          if (!child.suspect && activity.length) {
            const held = attention.map((span) => [Date.parse(span.start), Date.parse(span.end)]);
            work.push(...subtract(subtract([[a, b]], childWaits), held));
            sessionMs += b - a;
            permissionMs += duration(intersect([[a, b]], held));
            toolMs += duration(subtract(intersect(childWaits, [[a, b]]), held));
          }
        }
      }
      fanout += duration(work);
      perSession += duration(union(work));
      allWork.push(...work);
      let names = [];
      let nameOffset = source.start;
      if (source.names) {
        for (const [length, label] of source.names) {
          const stop = Math.min(end, endAt(nameOffset, length));
          if (stop > t0 + nameOffset) names.push({ label, start: iso(t0 + nameOffset), end: iso(stop) });
          if (length != null) nameOffset += length;
        }
      } else if (detail.name) names = [{ label: detail.name, start: iso(start), end: iso(end) }];
      const focus = (source.focus || []).map(([offset, length]) => ({ start: iso(t0 + offset), end: iso(endAt(offset, length)) }));
      const tasks = (source.tasks || []).map(([offset, length, kind, command, role, counts]) => ({
        start: iso(Math.max(t0, t0 + offset)), end: iso(endAt(offset, length)), kind, command: command || "", role, counts: counts !== false,
      })).filter((task) => Date.parse(task.end) > Date.parse(task.start));
      lanes.push({ ...source, tasks, session_id: source.id, start: iso(start), end: iso(end), intervals, names,
        workflows: (source.workflows || []).map((run) => ({ ...run, start: iso(t0 + run.start),
          end: run.end == null ? iso(limit) : iso(t0 + run.end) })),
        labels: detail.name ? [detail.name] : [], subagents, focus, tool_waits: waitSpans(laneWaits), tool_calls: callSpans(source.tool_calls),
        suspect_since: Number.isFinite(source.suspect_since) ? iso(t0 + source.suspect_since) : undefined,
        model: (detail.usage || []).length === 1 ? detail.usage[0].model : undefined,
        switchboard_usage: detail.usage || [], reported_cost_usd: reportedCost(detail.usage || []),
        billed_cost: estimatedCost(detail.usage || [], "metered"), plan_cost: estimatedCost(detail.usage || [], "plan"),
        plan_share: detail.plan_share || null });
    }
    const activity = (data.activity || []).map(([offset, length, state]) => ({
      start: iso(t0 + offset), end: iso(endAt(offset, length)), state: state === 1 ? "active" : "idle",
    }));
    const focusRemote = (data.focus_remote || []).map(([offset, length, selector]) => ({
      start: iso(t0 + offset), end: iso(endAt(offset, length)), selector,
    }));
    const operatorCtx = (value) => {
      const [kind, id] = Array.isArray(value) ? value : [];
      if (kind === "session") {
        const lane = lanes.find((candidate) => `${candidate.pid}:${candidate.starttime}` === id);
        return { kind, who: id, session_id: lane ? lane.session_id : null };
      }
      if (kind === "project") return { kind, project: id };
      return { kind: "elsewhere" };
    };
    const operatorSpan = ([offset, length]) => ({ start: iso(t0 + offset), end: iso(endAt(offset, length)) });
    const raw = data.operator;
    const operator = raw && typeof raw === "object" ? {
      contexts: (raw.contexts || []).map((row) => ({ ...operatorSpan(row), ctx: operatorCtx(row[2]) })),
      switches: (raw.switches || []).map(([offset, from, to, reason]) => ({ at: iso(t0 + offset), from: operatorCtx(from), to: operatorCtx(to), reason })),
      recovery: (raw.recovery || []).map(operatorSpan),
      away: (raw.away || []).map(operatorSpan),
      since: Number.isFinite(raw.since) ? iso(t0 + raw.since) : null,
    } : undefined;
    const readers = (Array.isArray(data.readers) ? data.readers : []).map((r) => ({
      ...r, start: iso(t0 + r.start), end: iso(r.end == null ? limit : Math.min(t0 + r.end, data.window_end)),
    })).filter((r) => Date.parse(r.end) > Date.parse(r.start));
    const from = lanes.length ? Math.min(...lanes.map((lane) => Date.parse(lane.start))) : t0;
    const to = lanes.length ? Math.max(...lanes.map((lane) => Date.parse(lane.end))) : limit;
    return { ...data, ...(operator ? { operator } : {}), ...(data.readers ? { readers } : {}), switchboard: true, lanes, activity, focus_remote: focusRemote, summary: {
      from: iso(from), to: iso(Math.max(from + 1, to)), sessions: data.summary && data.summary.sessions || lanes.length,
      by_status: byStatus, attention_union: duration(union(allWork)) * 1e6,
      attention_per_session: perSession * 1e6, attention_fanout: fanout * 1e6,
      agent_session: sessionMs * 1e6, tool_wait: toolMs * 1e6, permission_wait: permissionMs * 1e6,
      suspect_lanes: (data.summary || {}).suspect_lanes || 0,
      suspect_duration: ((data.summary || {}).suspect || 0) * 1e6,
    } };
  }

  function reportedCost(reports) {
    if (!reports.length || reports.some((report) => !Number.isFinite(report.cost_usd))) return null;
    return reports.reduce((total, report) => total + report.cost_usd, 0);
  }

  function estimatedCost(reports, route) {
    const routed = reports.filter((report) => report.route === route);
    const priced = routed.filter((report) => Number.isFinite(report.estimated_usd));
    if (!priced.length) return null;
    return { usd: priced.reduce((total, report) => total + report.estimated_usd, 0), partial: priced.length < routed.length };
  }

  function switchboardSessionSummary(data, lane, record) {
    if (!data || !data.switchboard) return null;
    const detail = ((data.detail || {}).sessions || {})[lane.session_id] || {};
    const written = record || {};
    return { name: detail.name || written.name || lane.project || lane.agent, description: written.description || "",
      tasks: Array.isArray(written.tasks) ? written.tasks : [], summary: written.summary || "", switchboard_usage: detail.usage || [] };
  }

  function switchboardTokenTotals(summary) {
    if (!summary || !summary.switchboard_usage || !summary.switchboard_usage.length) return null;
    const out = { output: 0, billedInput: 0, cacheRead: 0, cacheCreation: 0, inputFresh: 0, models: [] };
    for (const report of summary.switchboard_usage) {
      const tokens = report.tokens || {};
      const input = (tokens.input || 0) + (tokens.cache_read || 0) + (tokens.cache_create || 0);
      out.output += tokens.output || 0; out.billedInput += input; out.cacheRead += tokens.cache_read || 0;
      out.cacheCreation += tokens.cache_create || 0; out.inputFresh += tokens.input || 0;
      out.models.push({ label: report.model, output: tokens.output || 0, billedInput: input });
    }
    return out;
  }

  function costCaption(totals, route) {
    const unpriced = ((totals.unpriced_models || {})[route]) || [];
    const base = route === "plan" ? "plan usage at API prices" : "billed per token";
    if (totals.prices_fetched_at == null && route === "plan") return `${base} · no price list yet`;
    return unpriced.length ? `${base} · excludes ${unpriced.map((m) => m || "unknown model").join(", ")}` : base;
  }

  function resetIn(at, now) {
    if (!Number.isFinite(at)) return "";
    const minutes = Math.max(0, Math.round((at - now) / 60000));
    const days = Math.floor(minutes / 1440), hours = Math.floor((minutes % 1440) / 60);
    return days ? `${days}d ${hours}h` : hours ? `${hours}h ${minutes % 60}m` : `${minutes}m`;
  }

  function planLimitLines(totals, now) {
    const limits = ((totals.plan || {}).limits) || [];
    const name = { claude: "Claude", codex: "Codex" };
    return limits.map((limit) => {
      const reset = resetIn(limit.resets_at, now);
      return { text: `${name[limit.provider] || limit.provider} ${limit.label} ${Math.round(limit.percent)}%${reset ? ` · resets in ${reset}` : ""}`,
        high: limit.percent >= 80 };
    });
  }

  function planShareLines(share, totals) {
    const labels = new Map((((totals || {}).plan || {}).limits || []).map((limit) => [limit.id, limit.label]));
    return Object.entries(share || {}).filter(([, points]) => points >= 0.05)
      .map(([id, points]) => `${labels.get(id) || id} ${points.toFixed(1)} pts`);
  }

  function serviceChip(services) {
    const open = (Array.isArray(services) ? services : []).filter((s) => s && typeof s.name === "string" && s.name);
    if (!open.length) return "";
    const [first] = open;
    const verb = first.state === "ready" ? "serving" : first.state === "stopping" ? "stopping" : "starting";
    const port = Number.isInteger(first.port) ? ` :${first.port}` : "";
    return `${verb} ${first.name}${port}${open.length > 1 ? ` +${open.length - 1}` : ""}`;
  }

  const api = { adaptSwitchboardTimeline, serviceChip, intersect, subtract, switchboardSessionSummary, switchboardTokenTotals, reportedCost, estimatedCost, costCaption, planLimitLines, planShareLines, switchboardCapabilities: capabilities };
  if (typeof module !== "undefined" && module.exports) { module.exports = api; return; }
  Object.assign(root, api);
  const cache = new Map();
  root.switchboardFetchTimeline = async function (url, options) {
    const cached = cache.get(url);
    const headers = new Headers(options && options.headers);
    if (cached && cached.etag) headers.set("If-None-Match", cached.etag);
    const response = await fetch(url, { ...options, headers });
    if (!response.ok && response.status !== 304) return response;
    const payload = response.status === 304 && cached ? cached.payload : await response.json();
    cache.delete(url);
    cache.set(url, { payload, etag: response.headers.get("ETag") || (cached && cached.etag) });
    while (cache.size > 12) cache.delete(cache.keys().next().value);
    return new Response(JSON.stringify(adaptSwitchboardTimeline(payload)), { status: 200, headers: { "Content-Type": "application/json" } });
  };

  root.renderSwitchboardCostCard = function (data) {
    const totals = data.totals || {};
    const figure = (amount, route) => `<div class="headline"><div class="hv">${Number.isFinite(amount) ? fmtUSD(amount) : "—"}</div><div class="hk">${escapeHTML(costCaption(totals, route))}</div></div>`;
    const limits = planLimitLines(totals, Date.now()).map((line) => `<div class="plan-limit${line.high ? " high" : ""}">${escapeHTML(line.text)}</div>`).join("");
    document.getElementById("card-cost").innerHTML = `<div class="card-label">cost</div><div class="headline-row">${figure(totals.spend_usd, "metered")}${figure(totals.plan_usd, "plan")}</div>${limits ? `<div class="plan-limits">${limits}</div>` : ""}`;
    document.getElementById("card-tokens").innerHTML = tokensBlockHTML(data.totals || {});
    attachFormulaTips(document.getElementById("card-tokens"));
  };

  root.switchboardSessionPopoutHTML = function (data, lane, record) {
    const summary = switchboardSessionSummary(data, lane, record);
    const body = summaryBodyHTML(summary);
    const tokens = switchboardTokenTotals(summary);
    const figures = [];
    if (Number.isFinite(lane.reported_cost_usd)) figures.push(["Reported cost", fmtUSD(lane.reported_cost_usd)]);
    const cost = (estimate) => fmtUSD(estimate.usd) + (estimate.partial ? " (partial)" : "");
    if (lane.billed_cost) figures.push(["Billed", cost(lane.billed_cost)]);
    if (lane.plan_cost) figures.push(["Plan usage (API price)", cost(lane.plan_cost)]);
    const shares = planShareLines(lane.plan_share, data.totals);
    if (shares.length) figures.push(["Plan share", shares.map(escapeHTML).join(" · ")]);
    if (tokens) {
      figures.push(["Tokens", `${fmtTokens(tokens.output)} out · ${fmtTokens(tokens.billedInput)} in`]);
      figures.push(["Cache", `${fmtTokens(tokens.cacheRead)} read · ${fmtTokens(tokens.cacheCreation)} written`]);
      figures.push(["Fresh input", fmtTokens(tokens.inputFresh)]);
      figures.push(["Models", tokens.models.map((m) => `${escapeHTML(m.label)} ${fmtTokens(m.output)} out`).join(" · ")]);
    }
    return `<div class="po-head">${escapeHTML(summary.name || "(unnamed)")}</div>`
      + (summary.description ? `<div class="po-desc">${escapeHTML(summary.description)}</div>` : "")
      + `<div class="po-headline"><span class="po-dur">${humanDurationMs(Date.parse(lane.end) - Date.parse(lane.start))}</span><span class="po-span">${fmtClock(lane.start)} → ${fmtClock(lane.end)}</span></div>`
      + (body ? poSection(summaryTasks(summary).length ? "what it did" : "narrative") + body : "")
      + (figures.length ? poSection("figures") + figGridHTML(figures) : "")
      + ((lane.workflows || []).length ? poSection("workflows") + lane.workflows.map((run) =>
        `<div class="po-row">${escapeHTML(run.name || "workflow")} <span class="dim">${escapeHTML(run.status)}</span></div>`).join("") : "")
      + poSection("identity") + `<div class="po-id">${escapeHTML([providerLabel(lane.agent), lane.project, `pid ${lane.pid}`].filter(Boolean).join(" · "))}</div>`
      + `<div class="po-id">${escapeHTML(lane.session_id)}</div>`;
  };
})(typeof globalThis !== "undefined" ? globalThis : this);
