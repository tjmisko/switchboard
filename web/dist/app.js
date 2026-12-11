import { costCaption, planLimitLines, planShareLines, pricingShown, serviceChip, switchboardCapabilities, switchboardFetchTimeline, switchboardSessionSummary, switchboardTokenTotals, } from "./backend.js";
import { adaptProviderTimeline, agentUptimeMs, alignLiveTail, aloftFlightSpans, apiEquivalentCost, awayIdleMs, billingMismatches, billingProviderLabel, callsOverlappingMs, clampISODate, collapsedStatus, concurrencyProfile, costCoveragePercent, dayViewAction, dayWindowMs, deflickerLanes, fitAloftSpan, fmtBytes, fmtTokens, fmtToplineDuration, formulaRowsHTML, liveBoardHTML, freeBlockStats, freeBucketStats, graphAwareAttention, guideKeyAction, incomingFocus, intersectMs, laneActiveMs, laneFlagKey, laneIdentity, laneInstanceKey, laneMemory, laneProvider, laneReadingMs, localDayBoundsMs, memoryWindow, monthGrid, nameSegments, normalizedCost, normalizeView, operatorTime, outgoingFocus, packLanes, parseISODate, presenceSplitMs, pressureWindow, projectHoursMs, providerLabel, providerLegend, rankWaitCategories, rawSessionId, readersDuring, resolveEvidenceTab, resolveGuideTab, restoreToggle, routeCosts, rulerSegments, scaleGeometry, shownStatus, spanInefficiency, spansToMs, splitLabelMode, stepGuideTab, stepISODate, stepISOMonth, stepView, summaryBodyHTML, summaryHintText, summaryTasks, suspectTailMs, switchArrows, switchReasonsLabel, tokenTotals, toplineTermShown, truncateText, unionMs, visiblePlotCenter, workingSpans, workIntervalsMs, } from "./model.js";
import { providerAdapter } from "./providers.js";
// Timeline durations are nanoseconds, costs are nullable dollars, and every v2 field is optional.
const SVGNS = "http://www.w3.org/2000/svg";
const POLL_MS = 3000;
const PLAN_POLL_MS = 15000;
const SUMMARIES_POLL_MS = 120000;
const MEMORY_POLL_MS = 30000;
const OP_FREE_COLOR = "#3fb950";
const OP_OCCUPIED_COLOR = "#8c4a4c";
// These fallbacks must match dashboard_settings() in src/config.rs.
const OP = {
    awayAfterMs: 2 * 60 * 1000,
    switchRecoveryMs: 60000,
    switchFlickerMs: 500,
    minEngageMs: 15000,
    switchEngageMs: 2000,
    excursionLimitMs: 600000,
};
const STATUS_COLORS = {
    working: "#3fb950",
    delegating: "#3fb950",
    dormant: "#3fb950",
    idle: "#d29922",
    permission: "#f85149",
    suspended: "#6e7681",
    limited: "#d29922",
    waiting: "#3fb950",
    scheduled: "#d29922",
    "": "#3a414c",
};
const DELEGATING_OPACITY = 0.4;
const WAITING_OPACITY = 0.6;
const SUSPENDED_OPACITY = 0.4;
const DORMANT_OPACITY = 0.3;
const IDLE_AWAY_OPACITY = 0.35;
const SUBAGENT_COLOR = "#3fb950";
const STATUS_ORDER = ["working", "dormant", "waiting", "idle", "scheduled", "limited", "permission", "suspended", ""];
const STATUS_MEANING = {
    working: "An agent was actively producing work.",
    dormant: "A parent agent was waiting on a subagent.",
    waiting: "The turn ended while background work the agent will wake for was running.",
    idle: "A session was alive but doing nothing.",
    scheduled: "The turn ended and only a timer or cron was due to wake the agent.",
    permission: "Blocked waiting for your approval.",
    suspended: "A session was paused; drawn dimmed in the status it paused in.",
    limited: "The session hit a usage limit and can't work until it resets.",
    "": "Status not reported.",
    delegating: "Legacy: parent delegating to a subagent.",
};
function displayName(s) {
    return String(s).charAt(0).toUpperCase() + String(s).slice(1);
}
function statusLabel(s) {
    return displayName(s === "" ? "unknown" : s);
}
function statusColor(s) {
    return STATUS_COLORS[s] !== undefined ? STATUS_COLORS[s] : "#8957e5";
}
function provColor(p) {
    if (!p)
        return "#6e7681";
    const color = providerAdapter(p)?.color;
    if (color)
        return color;
    let h = 0;
    for (let i = 0; i < p.length; i++)
        h = (h * 31 + p.charCodeAt(i)) % 360;
    return `hsl(${h}, 55%, 62%)`;
}
function humanDuration(ns) {
    if (ns == null)
        return "—";
    if (ns <= 0)
        return "0s";
    const totalSec = ns / 1e9;
    if (totalSec < 1)
        return Math.round(ns / 1e6) + "ms";
    let s = Math.floor(totalSec);
    const h = Math.floor(s / 3600);
    s -= h * 3600;
    const m = Math.floor(s / 60);
    s -= m * 60;
    const parts = [];
    const unit = (v, suffix) => (parts.length ? String(v).padStart(2, "0") : String(v)) + suffix;
    if (h)
        parts.push(unit(h, "h"));
    if (m || (h && s))
        parts.push(unit(m, "m"));
    if (s || parts.length === 0)
        parts.push(unit(s, "s"));
    return parts.join(" ");
}
function humanDurationMs(ms) { return humanDuration(ms * 1e6); }
function humanDurationCoarse(ns) {
    if (ns == null)
        return "—";
    if (ns <= 0)
        return "0m";
    const totalMin = Math.round(ns / 60e9);
    if (totalMin < 1)
        return "<1m";
    const h = Math.floor(totalMin / 60);
    const m = totalMin - h * 60;
    const parts = [];
    if (h)
        parts.push(h + "h");
    if (m || !h)
        parts.push(m + "m");
    return parts.join(" ");
}
function humanDurationCoarseMs(ms) { return humanDurationCoarse(ms * 1e6); }
function humanCount(n) {
    if (n == null)
        return "0";
    const abs = Math.abs(n);
    const fmt = (v, suffix) => v.toFixed(1).replace(/\.0$/, "") + suffix;
    if (abs >= 1e9)
        return fmt(n / 1e9, "B");
    if (abs >= 1e6)
        return fmt(n / 1e6, "M");
    if (abs >= 1e3)
        return fmt(n / 1e3, "K");
    return String(n);
}
function fmtUSD(v) {
    if (v == null)
        return "—";
    if (v === 0)
        return "$0.00";
    if (v < 0.01)
        return "<$0.01";
    return "$" + v.toFixed(2);
}
function fmtCredits(v) {
    if (v == null)
        return "—";
    return v.toLocaleString(undefined, { maximumFractionDigits: 2 }) + " credits";
}
function costStatusText(cost) {
    if (!cost)
        return "Unknown";
    if (cost.status === "included")
        return "Included plan";
    if (cost.status === "partial") {
        if (cost.unpricedUsageEvents > 0 && cost.unpricedTokens + cost.unpricedToolUnits === 0) {
            return "Partial · unresolved gap";
        }
        return cost.coverage != null ? `Partial · ${Math.round(cost.coverage * 100)}% covered` : "Partial coverage";
    }
    if (cost.status === "stale")
        return "Stale prices";
    if (cost.status === "unknown")
        return "Unknown";
    return "Estimated";
}
function costSourceText(cost) {
    if (!cost || !cost.pricingSources.length)
        return "Price source unavailable";
    const names = cost.pricingSources.map((source) => {
        try {
            return new URL(source).hostname;
        }
        catch (_) {
            return source;
        }
    });
    const stamp = cost.pricingAsOf || cost.pricingRetrievedAt;
    const parsed = stamp ? new Date(stamp) : null;
    const asOf = parsed && !Number.isNaN(parsed.getTime()) ? parsed.toLocaleString() : stamp;
    return `${names.join(" + ")}${asOf ? ` · as of ${asOf}` : ""}`;
}
function fmtClock(dateStr) {
    const d = new Date(dateStr);
    return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
}
function fmtPct(v) { return v == null ? "—" : Math.round(v) + "%"; }
function agoString(ms) {
    if (ms == null)
        return "—";
    const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
    if (s < 2)
        return "just now";
    if (s < 60)
        return s + "s ago";
    const m = Math.floor(s / 60);
    if (m < 60)
        return m + "m ago";
    const h = Math.floor(m / 60);
    return h + "h ago";
}
function resetCountdown(iso) {
    if (!iso)
        return "";
    const t = Date.parse(iso);
    if (!isFinite(t))
        return "";
    const ms = t - Date.now();
    if (ms <= 0)
        return "Resetting…";
    return "Resets in " + humanDurationMs(ms);
}
function escapeHTML(s) {
    return String(s == null ? "" : s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}
function byId(id, kind) {
    const node = document.getElementById(id);
    if (!(node instanceof kind))
        throw new Error(`index.html has no ${kind.name} #${id}`);
    return node;
}
const el = {
    day: byId("day", HTMLInputElement),
    dayDisplay: byId("day-display", HTMLElement),
    dateField: byId("date-field", HTMLButtonElement),
    prevDay: byId("prev-day", HTMLButtonElement),
    nextDay: byId("next-day", HTMLButtonElement),
    calendar: byId("calendar", HTMLElement),
    calGrid: byId("cal-grid", HTMLElement),
    calYm: byId("cal-ym", HTMLElement),
    calMonthName: byId("cal-monthname", HTMLElement),
    calPrev: byId("cal-prev", HTMLButtonElement),
    calNext: byId("cal-next", HTMLButtonElement),
    calToday: byId("cal-today", HTMLButtonElement),
    stale: byId("stale", HTMLElement),
    updated: byId("updated", HTMLElement),
    error: byId("error", HTMLElement),
    topline: byId("topline", HTMLElement),
    statusKey: byId("status-key", HTMLElement),
    providerKey: byId("provider-key", HTMLElement),
    svg: byId("timeline", SVGSVGElement),
    gutterSvg: byId("timeline-gutter", SVGSVGElement),
    canvas: byId("concurrency", HTMLCanvasElement),
    projects: byId("projects", HTMLElement),
    waitingOn: byId("waiting-on", HTMLElement),
    wrap: byId("timeline-wrap", HTMLElement),
    section: byId("timeline-section", HTMLElement),
    chartCaption: byId("chart-caption", HTMLElement),
    empty: byId("empty", HTMLElement),
    tooltip: byId("tooltip", HTMLElement),
    popout: byId("popout", HTMLElement),
    ctxmenu: byId("ctxmenu", HTMLElement),
    cardAttention: byId("card-attention", HTMLElement),
    cardCost: byId("card-cost", HTMLElement),
    cardTokens: byId("card-tokens", HTMLElement),
    optCtxSwitches: byId("opt-ctx-switches", HTMLInputElement),
    optFocus: byId("opt-focus", HTMLInputElement),
    optSubagents: byId("opt-subagents", HTMLInputElement),
    optSmooth: byId("opt-smooth", HTMLInputElement),
    optWorking: byId("opt-working", HTMLInputElement),
    viewSessions: byId("view-sessions", HTMLButtonElement),
    viewLine: byId("view-line", HTMLButtonElement),
    viewProjects: byId("view-projects", HTMLButtonElement),
    viewTools: byId("view-tools", HTMLButtonElement),
    viewseg: byId("viewseg", HTMLElement),
    viewGlider: byId("viewseg-glider", HTMLElement),
    themeToggle: byId("theme-toggle", HTMLButtonElement),
    zoomIn: byId("zoom-in", HTMLButtonElement),
    zoomOut: byId("zoom-out", HTMLButtonElement),
    zoomReset: byId("zoom-reset", HTMLButtonElement),
    zoomVal: byId("zoom-val", HTMLElement),
};
const TOGGLE_KEYS = [
    [el.optFocus, "switchboard.showFocus"],
    [el.optCtxSwitches, "switchboard.showSwitches"],
    [el.optSubagents, "switchboard.showSubagents"],
    [el.optWorking, "switchboard.showWorking"],
];
for (const [input, key] of TOGGLE_KEYS) {
    if (!input)
        continue;
    try {
        input.checked = restoreToggle(localStorage.getItem(key), input.checked);
    }
    catch (e) { }
    input.addEventListener("change", () => {
        try {
            localStorage.setItem(key, String(input.checked));
        }
        catch (e) { }
    });
}
function focusEnabled() {
    return !el.optFocus || el.optFocus.checked;
}
function subagentsShown() {
    return !el.optSubagents || el.optSubagents.checked;
}
let lastData = null;
let billingExpectations = {};
let lastTimelineText = "";
let lastPlan = null;
let lastPlanText = "";
let lastSummaries = {};
let lastMemory = null;
let lastFlags = {};
let lastFlagsText = "";
let lastUpdatedAt = null;
let fetchOK = false;
let timelineTimer = null;
let planTimer = null;
const DAY_FETCH_DEBOUNCE_MS = 120;
const PREFETCH_IDLE_MS = 400;
const DAY_CACHE_MAX = 12;
const PREFETCH_DEPTH = 3;
const win = {
    seq: 0, // responses carrying an older seq are dropped
    pending: false,
};
let dataDay = null;
let dayFetchTimer = null;
let prefetchTimer = null;
let lastStepDir = -1;
const dayCache = new Map();
let lastPlotShape = null;
let lastAloftW = 0;
const VIEW_KEY = "sb-view";
// ?view= is applied later by applyUrlParams and never persisted.
let currentView = (function () {
    try {
        const stored = localStorage.getItem(VIEW_KEY);
        const v = normalizeView(stored);
        if (v) {
            if (v !== stored)
                localStorage.setItem(VIEW_KEY, v);
            return v;
        }
    }
    catch (e) { }
    return "sessions";
})();
function smoothEnabled() { return !el.optSmooth || el.optSmooth.checked; }
function workingEnabled() { return !!el.optWorking && el.optWorking.checked; }
function syncSmoothLegend() {
    el.chartCaption.classList.toggle("smooth-off", !smoothEnabled());
    el.chartCaption.classList.toggle("working-off", !workingEnabled());
}
function cacheableDay(day) {
    return !!day && day < todayLocal();
}
function rememberDay(day, text) {
    if (!cacheableDay(day))
        return;
    dayCache.delete(day); // re-insert so Map order is true LRU
    dayCache.set(day, text);
    while (dayCache.size > DAY_CACHE_MAX)
        dayCache.delete(dayCache.keys().next().value);
}
const daysInFlight = new Map();
function fetchDay(day, opts) {
    const speculative = !!(opts && opts.speculative);
    const open = daysInFlight.get(day);
    if (open) {
        if (!speculative)
            open.speculative = false;
        return open.promise;
    }
    const entry = { ctl: new AbortController(), speculative, promise: null };
    daysInFlight.set(day, entry);
    const bounds = localDayBoundsMs(day);
    const query = Number.isFinite(bounds.t0)
        ? "start=" + bounds.t0 + "&end=" + bounds.t1
        : "day=" + encodeURIComponent(day);
    entry.promise = switchboardFetchTimeline("/api/timeline?" + query, {
        cache: "no-store",
        signal: entry.ctl.signal,
    })
        .then(async (res) => {
        const text = await res.text();
        if (!res.ok)
            throw Object.assign(new Error("timeline " + res.status), { body: text });
        return text;
    })
        .finally(() => { if (daysInFlight.get(day) === entry)
        daysInFlight.delete(day); });
    return entry.promise;
}
function committedRequestOut() {
    for (const entry of daysInFlight.values())
        if (!entry.speculative)
            return true;
    return false;
}
function abortStaleDays(keep) {
    for (const [day, entry] of daysInFlight) {
        if (day === keep)
            continue;
        entry.ctl.abort();
    }
}
// A poll yields to committed work instead of aborting it, or a slow provider would starve every poll.
async function loadTimeline(opts) {
    const reason = (opts && opts.reason) || "poll";
    const day = el.day.value;
    const cached = dayCache.get(day);
    if (cached !== undefined && reason !== "poll" && reason !== "revalidate") {
        win.seq++;
        settleTimeline(day, cached, { fromCache: true });
        return;
    }
    if (reason === "poll" && committedRequestOut())
        return;
    if (reason !== "poll")
        abortStaleDays(day);
    const seq = ++win.seq;
    try {
        const [text, flagsText] = await Promise.all([fetchDay(day), fetchFlags()]);
        if (seq !== win.seq)
            return;
        hideError();
        fetchOK = true;
        lastUpdatedAt = Date.now();
        rememberDay(day, text);
        settleTimeline(day, text, { fromCache: false, flagsText });
        schedulePrefetch(day);
    }
    catch (caught) {
        const e = caught;
        if (e && e.name === "AbortError")
            return;
        if (seq !== win.seq)
            return;
        let msg = e && e.body !== undefined ? e.body : String(e);
        if (e && e.body !== undefined) {
            try {
                const j = JSON.parse(e.body);
                msg = j.error + (j.stderr ? "\n" + j.stderr : "");
            }
            catch (_) { }
        }
        showError(msg);
        fetchOK = false;
        failPendingWindow();
    }
}
function settleTimeline(day, text, opts) {
    const wasPending = win.pending;
    const flagsText = opts && opts.flagsText !== undefined ? opts.flagsText : lastFlagsText;
    if (!wasPending && day === dataDay && text === lastTimelineText && flagsText === lastFlagsText) {
        tickLive();
        return;
    }
    lastTimelineText = text;
    lastFlagsText = flagsText;
    const isNewDay = day !== dataDay;
    dataDay = day;
    lastData = adaptProviderTimeline(JSON.parse(text));
    const providerErrors = Array.isArray(lastData.provider_errors) ? lastData.provider_errors : [];
    if (providerErrors.length) {
        showError(providerErrors.map((item) => `${item.provider || "Provider"}: ${item.error || "unavailable"}`).join("\n"));
    }
    else {
        hideError();
    }
    if (lastData && lastData.lanes)
        lastData.lanes = deflickerLanes(lastData.lanes);
    if (wasPending || (opts && opts.entering)) {
        exitPendingWindow();
        armChartEnter(currentView);
        render(lastData);
        if (currentView === "projects")
            startProjectsEnter();
    }
    else {
        render(lastData);
    }
    applyDayView(isNewDay);
    tickLive();
    if (opts && opts.fromCache) {
        schedulePrefetch(day);
        queueMicrotask(() => {
            if (el.day.value === day)
                loadTimeline({ reason: "revalidate" });
        });
    }
}
function commitWindow(iso) {
    if (!Number.isFinite(parseISODate(iso)))
        return;
    if (iso > todayLocal())
        return;
    if (iso === el.day.value)
        return;
    el.day.value = iso;
    syncDayDisplay();
    hidePopout();
    hideTip();
    if (dayFetchTimer) {
        clearTimeout(dayFetchTimer);
        dayFetchTimer = null;
    }
    if (prefetchTimer) {
        clearTimeout(prefetchTimer);
        prefetchTimer = null;
    }
    abortStaleDays(iso);
    const held = dayCache.get(iso);
    if (held !== undefined) {
        win.seq++; // no request will answer for this day; supersede anything that would
        schedulePoll();
        settleTimeline(iso, held, { fromCache: true, entering: true });
        return;
    }
    enterPendingWindow();
    schedulePoll();
    dayFetchTimer = setTimeout(() => {
        dayFetchTimer = null;
        loadTimeline({ reason: "day" });
    }, DAY_FETCH_DEBOUNCE_MS);
}
function enterPendingWindow() {
    win.pending = true;
    cancelSweep();
    el.section.classList.add("pending");
    document.body.classList.add("window-pending");
    el.empty.hidden = true;
    hideTip();
    renderSkeleton();
    renderFiguresSkeleton();
}
function exitPendingWindow() {
    win.pending = false;
    el.section.classList.remove("pending");
    document.body.classList.remove("window-pending");
}
function failPendingWindow() {
    if (!win.pending)
        return;
    exitPendingWindow();
    el.section.classList.add("window-failed");
    setTimeout(() => el.section.classList.remove("window-failed"), 0);
}
const GHOST_WIDTHS = [0.92, 0.64, 0.81, 0.47, 0.73, 0.55, 0.88, 0.38];
const GHOST_ROWS_DEFAULT = 6;
const GHOST_ROWS_MAX = 10;
function ghostRowCount() {
    const prev = lastPlotShape ? lastPlotShape.rows.length : 0;
    if (!prev)
        return GHOST_ROWS_DEFAULT;
    return Math.min(GHOST_ROWS_MAX, Math.max(3, prev));
}
function renderSkeleton() {
    if (currentView === "line")
        renderAloftSkeleton();
    else if (currentView === "projects" || currentView === "tools")
        renderProjectsSkeleton();
    else
        renderSessionsSkeleton();
}
function renderSessionsSkeleton() {
    for (const node of [...el.svg.childNodes])
        if (node.nodeName !== "defs")
            node.remove();
    clearGutter();
    const n = ghostRowCount();
    const rowH = GEO.PAD_TOP + GEO.NAME_H + GEO.BAR_H + GEO.PAD_BOTTOM + GEO.GAP;
    const W = Math.max(620, el.wrap.clientWidth);
    const plotW = Math.max(160, W - GEO.GUTTER - GEO.RIGHT);
    const H = GEO.PLOT_TOP + GEO.OP_LANE_H + n * rowH + GEO.AXIS_BOTTOM_H;
    el.svg.setAttribute("width", W);
    el.svg.setAttribute("height", H);
    el.svg.style.width = W + "px";
    el.svg.style.height = H + "px";
    const g = document.createElementNS(SVGNS, "g");
    g.setAttribute("class", "skeleton");
    g.appendChild(ghostRect(GEO.GUTTER, GEO.PLOT_TOP + 12, plotW * 0.97, GEO.OP_BAR_H, 0));
    for (let i = 0; i < n; i++) {
        const barTop = GEO.PLOT_TOP + GEO.OP_LANE_H + i * rowH + GEO.PAD_TOP + GEO.NAME_H;
        g.appendChild(ghostRect(GEO.GUTTER - 148, barTop + GEO.BAR_H / 2 - 5, 120, 10, i));
        g.appendChild(ghostRect(GEO.GUTTER, barTop, plotW * GHOST_WIDTHS[i % GHOST_WIDTHS.length], GEO.BAR_H, i));
    }
    el.svg.appendChild(g);
}
function renderFiguresSkeleton() {
    const block = (cls, w) => `<div class="${cls} ghost-text" style="width:${w}px"></div>`;
    const ghost = (sizes, from) => sizes.map(([vw, kw], i) => `<div class="th-block" style="--ghost-i:${from + i}">${block("th-val", vw)}${block("th-key", kw)}</div>`)
        .join("");
    el.topline.innerHTML = `<div class="th-group">${ghost([[150, 130], [110, 70], [110, 100], [150, 120]], 0)}</div>`
        + `<div class="th-group">${ghost([[110, 80], [110, 150]], 4)}</div>`
        + `<div class="th-group">${ghost([[110, 140], [110, 110]], 6)}</div>`;
    el.statusKey.innerHTML = STATUS_ORDER.map((_, i) => `<span class="sk" style="--ghost-i:${i}">`
        + `<span class="sk-left">${block("sk-name", 62)}</span>${block("sk-val", 48)}</span>`).join("");
    if (el.providerKey)
        el.providerKey.hidden = true;
    for (const card of [el.cardAttention, el.cardCost, el.cardTokens]) {
        card.innerHTML = `<div class="box-label ghost-text" style="width:112px"></div>`
            + [172, 140, 156, 120].map((w, i) => block("card-ghost-line", w)).join("");
    }
}
function ghostRect(x, y, w, h, i) {
    const r = document.createElementNS(SVGNS, "rect");
    r.setAttribute("class", "ghost");
    r.setAttribute("x", x);
    r.setAttribute("y", y);
    r.setAttribute("width", Math.max(0, w));
    r.setAttribute("height", h);
    r.setAttribute("rx", Math.min(3, h / 2));
    r.style.setProperty("--ghost-i", String(i));
    return r;
}
function renderAloftSkeleton() {
    const canvas = el.canvas;
    const containerW = Math.max(620, el.wrap.clientWidth);
    const W = lastAloftW || containerW;
    const H = CGEO.HEIGHT;
    const dpr = window.devicePixelRatio || 1;
    canvas.style.width = W + "px";
    canvas.style.height = H + "px";
    canvas.width = Math.round(W * dpr);
    canvas.height = Math.round(H * dpr);
    const ctx = canvas.getContext("2d");
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, W, H);
    const plotTop = CGEO.TOP, plotBottom = H - CGEO.BOTTOM;
    ctx.strokeStyle = cssVar("--border-soft", "#21262d");
    ctx.lineWidth = 1;
    for (let i = 0; i <= 4; i++) {
        const y = Math.round(plotTop + ((plotBottom - plotTop) * i) / 4) + 0.5;
        ctx.beginPath();
        ctx.moveTo(CGEO.LEFT, y);
        ctx.lineTo(W - CGEO.RIGHT, y);
        ctx.stroke();
    }
    ctx.strokeStyle = cssVar("--border", "#2b3240");
    ctx.beginPath();
    ctx.moveTo(CGEO.LEFT, plotBottom + 0.5);
    ctx.lineTo(W - CGEO.RIGHT, plotBottom + 0.5);
    ctx.stroke();
}
function renderProjectsSkeleton() {
    lastProjectKeys = null;
    const n = Math.min(GHOST_WIDTHS.length, Math.max(3, (lastPlotShape && lastPlotShape.rows.length) || GHOST_ROWS_DEFAULT));
    let html = "";
    for (let i = 0; i < n; i++) {
        html += `<div class="proj-row ghost-row" style="--ghost-i:${i}">`
            + `<span class="proj-name ghost-text"></span>`
            + `<span class="proj-track"><span class="ghost-fill" style="width:${(GHOST_WIDTHS[i] * 100).toFixed(0)}%"></span></span>`
            + `<span class="proj-hours ghost-text"></span>`
            + `<span class="proj-cost ghost-text"></span>`
            + `</div>`;
    }
    el.projects.innerHTML = html;
}
function schedulePoll() {
    if (timelineTimer)
        clearTimeout(timelineTimer);
    timelineTimer = null;
    if (!isLiveWindow() || document.hidden)
        return;
    timelineTimer = setTimeout(pollTick, POLL_MS);
}
async function pollTick() {
    timelineTimer = null;
    if (!isLiveWindow() || document.hidden)
        return;
    try {
        await loadTimeline({ reason: "poll" });
    }
    finally {
        schedulePoll();
    }
}
function schedulePrefetch(day) {
    if (prefetchTimer)
        clearTimeout(prefetchTimer);
    prefetchTimer = setTimeout(() => {
        prefetchTimer = null;
        prefetchFrom(day);
    }, PREFETCH_IDLE_MS);
}
// The prefetch chain is serial so speculative requests never pile up against the committed one.
function prefetchFrom(origin) {
    const day = nextPrefetchDay(origin);
    if (!day)
        return;
    fetchDay(day, { speculative: true })
        .then((text) => { rememberDay(day, text); })
        .catch(() => { })
        .then(() => {
        if (el.day.value === origin)
            prefetchFrom(origin);
    });
}
function nextPrefetchDay(origin) {
    const dir = lastStepDir < 0 ? -1 : 1;
    const candidates = [];
    for (let i = 1; i <= PREFETCH_DEPTH; i++)
        candidates.push(shiftDay(origin, i * dir));
    candidates.push(shiftDay(origin, -dir));
    for (const d of candidates) {
        if (d === origin || !cacheableDay(d) || dayCache.has(d) || daysInFlight.has(d))
            continue;
        return d;
    }
    return null;
}
async function fetchFlags() {
    if (!switchboardCapabilities.flags)
        return lastFlagsText;
    try {
        const res = await fetch("/api/flags", { cache: "no-store" });
        if (!res.ok)
            return lastFlagsText;
        const text = await res.text();
        lastFlags = (JSON.parse(text) || {}).flags || {};
        return text;
    }
    catch (_) {
        return lastFlagsText;
    }
}
function flagForLane(lane) {
    return lastFlags[laneFlagKey(lane)] || null;
}
const OP_SETTING_KEYS = {
    away_after_ms: "awayAfterMs",
    switch_recovery_ms: "switchRecoveryMs",
    switch_flicker_ms: "switchFlickerMs",
    min_engage_ms: "minEngageMs",
    switch_engage_ms: "switchEngageMs",
    excursion_limit_ms: "excursionLimitMs",
};
async function loadSettings() {
    try {
        const res = await fetch("/api/settings", { cache: "no-store" });
        if (!res.ok)
            return;
        const j = await res.json();
        for (const [wire, key] of Object.entries(OP_SETTING_KEYS)) {
            const v = j[wire];
            if (typeof v === "number" && isFinite(v) && v > 0)
                OP[key] = v;
        }
    }
    catch (_) { }
}
async function loadBillingExpectations() {
    if (!switchboardCapabilities.billing)
        return;
    try {
        const res = await fetch("/api/billing", { cache: "no-store" });
        if (res.ok)
            billingExpectations = await res.json();
    }
    catch (_) { }
}
async function loadPlan() {
    if (!switchboardCapabilities.plan)
        return;
    try {
        const res = await fetch("/api/plan", { cache: "no-store" });
        const text = await res.text();
        if (!res.ok)
            return;
        if (text === lastPlanText)
            return;
        lastPlanText = text;
        lastPlan = JSON.parse(text);
        if (lastData)
            renderCostCard(lastData, lastPlan);
    }
    catch (_) { }
}
// An entry may carry tokens without a summary, so gate each read on the field itself.
async function loadSummaries() {
    if (!switchboardCapabilities.summaries)
        return;
    try {
        const res = await fetch("/api/summaries", { cache: "no-store" });
        if (!res.ok)
            return;
        const j = await res.json();
        lastSummaries = j.sessions || {};
    }
    catch (_) { }
}
function sessionSummary(lane) {
    if (lastData && lastData.switchboard)
        return switchboardSessionSummary(lastData, lane, lastSummaries[lane.session_id]);
    const id = rawSessionId(lane);
    return id ? lastSummaries[id] || null : null;
}
async function loadMemory() {
    if (!switchboardCapabilities.memory)
        return;
    try {
        const res = await fetch("/api/memory", { cache: "no-store" });
        if (!res.ok)
            return;
        lastMemory = await res.json();
    }
    catch (_) { }
}
function showError(msg) { el.error.textContent = msg; el.error.hidden = false; }
function hideError() { el.error.hidden = true; }
const PAGE_STARTED_AT = Date.now();
function tickLive() {
    const ageMs = lastUpdatedAt == null ? null : Date.now() - lastUpdatedAt;
    const fresh = fetchOK && ageMs != null && ageMs < 15000;
    const connecting = lastUpdatedAt == null && Date.now() - PAGE_STARTED_AT < 3000;
    const show = !fresh && !connecting && (isLiveWindow() || !fetchOK);
    el.stale.hidden = !show;
    if (!show)
        return;
    el.updated.textContent = lastUpdatedAt == null ? "Not connected" : "Not live · last update " + agoString(lastUpdatedAt);
    el.stale.classList.toggle("err", ageMs == null || ageMs >= 60000);
}
function isLiveWindow() {
    return !el.day.value || el.day.value === todayLocal();
}
const MIN_SESSION_MS = 60000;
function renderableLanes(lanes) {
    return (lanes || []).filter((lane) => {
        const s = Date.parse(lane.start), e = Date.parse(lane.end);
        if (!isFinite(s) || !isFinite(e))
            return true;
        return e - s >= MIN_SESSION_MS;
    });
}
function computeOperatorTime(data) {
    return operatorTime(data, renderableLanes((data && data.lanes) || []), OP);
}
function render(data) {
    const op = computeOperatorTime(data);
    renderTopline(data, op);
    renderStatusKey(data.summary || {}, awayIdleTotalNs(data, op));
    renderProviderKey(data.lanes || []);
    renderChartArea(data);
    renderAttentionCard(data.summary || {}, op);
    renderCostCard(data, lastPlan);
}
const LIVE_FOLLOW_SLOP_PX = 4;
function renderChartArea(data) {
    const wrap = el.wrap;
    const wasFollowingLive = isLiveWindow()
        && wrap.scrollWidth - wrap.clientWidth > 0
        && wrap.scrollLeft >= wrap.scrollWidth - wrap.clientWidth - LIVE_FOLLOW_SLOP_PX;
    if (currentView === "line")
        renderConcurrencyChart(data);
    else if (currentView === "projects")
        renderProjectsChart(data);
    else if (currentView === "tools")
        renderToolsChart(data);
    else
        renderTimeline(data);
    if (wasFollowingLive) {
        wrap.scrollLeft = Math.max(0, wrap.scrollWidth - wrap.clientWidth);
        syncGutterFreeze();
    }
    updateZoomReadout();
}
const SWEEP_MS = { sessions: 380, line: 560 };
const sweepEase = (p) => 1 - Math.pow(1 - p, 3);
const ramp = (p, a, b) => Math.min(1, Math.max(0, (p - a) / (b - a)));
const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");
let sweepP = 1;
let sweepRaf = 0;
function sweepProgress() { return sweepP; }
function sweeping() { return sweepRaf !== 0; }
function sweepX(W) {
    const left = el.wrap.scrollLeft;
    const band = Math.max(1, Math.min(W, left + el.wrap.clientWidth) - left);
    return left + sweepProgress() * band;
}
function startSweep(ms, repaint) {
    const started = performance.now();
    sweepP = 0;
    const frame = (now) => {
        const linear = Math.min(1, (now - started) / ms);
        sweepP = sweepEase(linear);
        sweepRaf = linear < 1 ? requestAnimationFrame(frame) : 0;
        repaint();
    };
    sweepRaf = requestAnimationFrame(frame);
}
function cancelSweep() {
    if (sweepRaf)
        cancelAnimationFrame(sweepRaf);
    sweepRaf = 0;
    sweepP = 1;
    moveSweepCurtain();
}
// Call before rendering the entered view; startProjectsEnter instead runs after the render.
function armChartEnter(view) {
    cancelSweep();
    if (view === "projects" || view === "tools" || reduceMotion.matches)
        return;
    startSweep(SWEEP_MS[view], view === "line" ? repaintAloft : moveSweepCurtain);
}
// These mirror the .projects.enter .proj-fill timings in style.css.
const PROJECTS_ANIM_MS = 500;
const PROJECTS_STAGGER_MS = 45;
const PROJECTS_SEG_STAGGER_MS = 30;
let projectsEnterTimer = null;
function startProjectsEnter() {
    el.projects.classList.add("enter");
    if (projectsEnterTimer)
        clearTimeout(projectsEnterTimer);
    let maxSegs = 0;
    for (const row of el.projects.children) {
        maxSegs = Math.max(maxSegs, row.querySelectorAll(".proj-seg").length);
    }
    const hold = PROJECTS_ANIM_MS
        + el.projects.children.length * PROJECTS_STAGGER_MS
        + maxSegs * PROJECTS_SEG_STAGGER_MS + 100;
    projectsEnterTimer = setTimeout(() => {
        projectsEnterTimer = null;
        el.projects.classList.remove("enter");
    }, hold);
}
function setView(requested) {
    const view = normalizeView(requested) || "sessions";
    const entering = view !== currentView;
    currentView = view;
    try {
        localStorage.setItem(VIEW_KEY, view);
    }
    catch (e) { }
    applyViewClasses(view);
    el.viewSessions.setAttribute("aria-pressed", String(view === "sessions"));
    el.viewLine.setAttribute("aria-pressed", String(view === "line"));
    el.viewProjects.setAttribute("aria-pressed", String(view === "projects"));
    el.viewTools.setAttribute("aria-pressed", String(view === "tools"));
    positionViewGlider();
    hideTip();
    if (view !== "sessions")
        el.empty.hidden = true;
    if (win.pending) {
        renderSkeleton();
        return;
    }
    if (entering)
        armChartEnter(view);
    if (lastData)
        renderChartArea(lastData);
    if (entering && view === "projects")
        startProjectsEnter();
}
function applyViewClasses(view) {
    el.section.classList.toggle("view-line", view === "line");
    el.section.classList.toggle("view-projects", view === "projects");
    el.section.classList.toggle("view-tools", view === "tools");
    document.body.classList.toggle("view-line", view === "line");
    document.body.classList.toggle("view-projects", view === "projects");
    document.body.classList.toggle("view-tools", view === "tools");
}
function activeViewButton() {
    return currentView === "line" ? el.viewLine
        : currentView === "projects" ? el.viewProjects
            : currentView === "tools" ? el.viewTools
                : el.viewSessions;
}
// clientLeft corrects for the container border, which offsetLeft includes and the glider does not.
function positionViewGlider() {
    const btn = activeViewButton();
    el.viewGlider.style.width = btn.offsetWidth + "px";
    el.viewGlider.style.transform = "translateX(" + (btn.offsetLeft - el.viewseg.clientLeft) + "px)";
}
function isTypingTarget(target) {
    const node = target;
    if (!node || node.nodeType !== 1)
        return false;
    if (node.isContentEditable)
        return true;
    const tag = node.tagName;
    return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
}
function toggleControl(input, owningView) {
    if (currentView !== owningView)
        setView(owningView);
    input.checked = !input.checked;
    input.dispatchEvent(new Event("change", { bubbles: true }));
}
function handleShortcutKey(ev) {
    if (ev.defaultPrevented || ev.altKey || ev.metaKey)
        return;
    const key = ev.key.length === 1 ? ev.key.toLowerCase() : ev.key;
    const guideAction = ev.ctrlKey && ev.key === "Tab" ? "ignore" : guideKeyAction(ev.key, guideIsOpen(), ev.shiftKey);
    if (guideAction === "toggle") {
        ev.preventDefault();
        toggleGuide();
        return;
    }
    if (guideAction === "next" || guideAction === "prev") {
        ev.preventDefault();
        stepGuide(guideAction === "next" ? +1 : -1);
        return;
    }
    if (guideAction === "ignore")
        return;
    if (ev.ctrlKey) {
        if (ev.shiftKey)
            return;
        if (key === "ArrowLeft") {
            ev.preventDefault();
            stepDay(-1);
            return;
        }
        if (key === "ArrowRight") {
            ev.preventDefault();
            stepDay(+1);
            return;
        }
        return;
    }
    if (isTypingTarget(ev.target))
        return;
    const target = ev.target;
    if (target.closest && target.closest("#guide-tabs"))
        return;
    if (key === "Tab") {
        ev.preventDefault();
        const focusFollows = el.viewseg.contains(document.activeElement);
        setView(stepView(currentView, ev.shiftKey ? -1 : +1));
        if (focusFollows)
            activeViewButton().focus();
        return;
    }
    if (key === "c") {
        ev.preventDefault();
        if (ev.shiftKey)
            toggleControl(el.optCtxSwitches, "sessions");
        else
            toggleCalendar();
        return;
    }
    if (key === "f" && ev.shiftKey) {
        ev.preventDefault();
        toggleControl(el.optFocus, "sessions");
        return;
    }
    if (key === "s" && ev.shiftKey) {
        ev.preventDefault();
        toggleControl(el.optSubagents, "sessions");
        return;
    }
    if (key === "t" && ev.shiftKey) {
        ev.preventDefault();
        commitWindow(todayLocal());
        return;
    }
    if (key === "w") {
        ev.preventDefault();
        toggleControl(el.optWorking, "line");
        return;
    }
    if (key === "3") {
        ev.preventDefault();
        toggleControl(el.optSmooth, "line");
        return;
    }
    if (key === "0") {
        if (currentView === "projects" || currentView === "tools")
            return;
        ev.preventDefault();
        fitAloftToWindow();
        return;
    }
    // "=" is the unshifted + on most layouts.
    if (key === "+" || key === "=" || key === "-") {
        if (currentView === "projects" || currentView === "tools")
            return;
        ev.preventDefault();
        const geo = scaleNow();
        if (key === "-") {
            if (geo.canZoomOut)
                setZoom(geo.effective / ZOOM_FACTOR);
        }
        else if (geo.canZoomIn) {
            setZoom(geo.effective * ZOOM_FACTOR);
        }
        return;
    }
    if (key === "ArrowLeft" || key === "ArrowRight") {
        if (currentView === "projects" || currentView === "tools")
            return;
        const wrap = el.wrap;
        if (wrap.scrollWidth <= wrap.clientWidth)
            return;
        ev.preventDefault();
        const dx = Math.max(40, wrap.clientWidth * 0.2);
        wrap.scrollLeft += key === "ArrowLeft" ? -dx : dx;
        rememberDayView();
    }
}
let toplineToolMs = null;
const EQ_LABEL_GAP_PX = 16;
function spaceEquationLabels() {
    const eq = el.topline.querySelector(".th-eq");
    if (!eq)
        return;
    const blocks = [...eq.querySelectorAll(".th-block")];
    const labelBox = (block) => {
        const r = document.createRange();
        r.selectNodeContents(block.querySelector(".th-key"));
        return r.getBoundingClientRect();
    };
    for (const op of eq.querySelectorAll(".th-op"))
        op.style.paddingInline = "";
    for (let i = 0; i + 1 < blocks.length; i++) {
        const op = blocks[i].nextElementSibling;
        if (!op || !op.classList.contains("th-op") || blocks[i].offsetParent === null)
            continue;
        const gap = labelBox(blocks[i + 1]).left - labelBox(blocks[i]).right;
        if (gap >= EQ_LABEL_GAP_PX)
            continue;
        op.style.paddingInline = (EQ_LABEL_GAP_PX - gap) / 2 + "px";
    }
}
function renderTopline(data, op) {
    const summary = data.summary || {};
    const attention = graphAwareAttention(summary, data.lanes || []);
    const renderable = renderableLanes(data.lanes);
    const prof = concurrencyProfile(workIntervalsMs(renderable));
    const aloftProf = concurrencyProfile(aloftFlightSpans(renderable).map((x) => [x.s, x.e]));
    const usefulMs = prof.integralMs;
    const hasSplit = summary.agent_session != null;
    const sessionMs = (hasSplit ? summary.agent_session : attention.attention_fanout) / 1e6;
    const toolMs = hasSplit ? summary.tool_wait / 1e6 : 0;
    const permissionMs = hasSplit ? summary.permission_wait / 1e6 : 0;
    const unverifiedMs = Math.max(0, sessionMs - toolMs - permissionMs - usefulMs);
    const steerMs = op && op.hasAttention ? op.occupiedMs : null;
    const aloftMs = aloftProf.integralMs;
    const aloftWallMs = agentUptimeMs(renderable);
    const parallel = aloftProf.avgActive;
    const mult = steerMs != null && steerMs > 0 ? usefulMs / steerMs : null;
    toplineToolMs = hasSplit ? toolMs : null;
    const dur = humanDurationCoarseMs;
    const ratio = (v) => (v == null ? "—" : v >= 100 ? Math.round(v) + "×" : v.toFixed(1) + "×");
    const steerStr = steerMs == null ? "—" : dur(steerMs);
    const durHTML = (ms) => {
        const p = fmtToplineDuration(ms);
        return (p.hours ? `<span class="th-h">${p.hours}</span>` : "") + `<span class="th-m">${p.minutes}</span>`;
    };
    const fig = (val, key, tipObj, cls = "", blockCls = "") => `<div class="th-block has-tip ${blockCls}" data-tip="${escapeHTML(formulaTipHTML(tipObj))}">`
        + `<div class="th-val ${cls}">${val}</div><div class="th-key">${key}</div></div>`;
    const op_ = (sym) => `<div class="th-op th-calc" aria-hidden="true">${sym}</div>`;
    const toolTerm = !toplineTermShown(toolMs) ? "" : op_("−")
        + fig(durHTML(toolMs), "tool wait", {
            title: "Tool wait",
            def: "Agents blocked on long tool calls",
            result: dur(toolMs),
            note: "Calls of 30 s or more, minus permission holds, plus Waiting. The tools tab breaks down the calls.",
        }, "", "th-calc");
    const permissionTerm = !toplineTermShown(permissionMs) ? "" : op_("−")
        + fig(durHTML(permissionMs), "permission wait", {
            title: "Permission wait",
            def: "Agents waiting on your approval or answer",
            result: dur(permissionMs),
            note: "Counted per agent, so a subagent and its blocked parent both count.",
            color: "var(--c-permission)",
        }, "red", "th-calc");
    const equation = fig(durHTML(sessionMs), "cumulative session time", {
        title: "Cumulative session time",
        def: "Time agents spent mid-turn",
        result: dur(sessionMs),
        note: "Parallel sessions and subagents each count.",
    }, "", "th-calc")
        + toolTerm
        + permissionTerm
        + op_("=")
        + fig(durHTML(usefulMs), "useful agent time", {
            title: "Useful agent time",
            def: "Agent time spent thinking and acting",
            terms: [
                { name: "session", value: dur(sessionMs) },
                { name: "tool wait", value: dur(toolMs), op: "−" },
                { name: "permission", value: dur(permissionMs), op: "−" },
                ...(unverifiedMs > 0 ? [{ name: "unverified", value: dur(unverifiedMs), op: "−" }] : []),
            ],
            result: { name: "useful", value: dur(usefulMs) },
            note: "Unverified time is a session's synthesized tail after its evidence stops.",
            color: "var(--c-working)",
        }, "green");
    const attentionGroup = fig(durHTML(aloftWallMs), "agent uptime", {
        title: "Agent uptime",
        def: "Wall clock with at least one agent aloft",
        result: dur(aloftWallMs),
        note: "Aloft counts tool waits but not waits on you.",
    }, "", "th-opt2")
        + fig(durHTML(steerMs), "user steering time", {
            title: "User steering time",
            def: "Your time spent on agents while they ran",
            terms: steerMs == null ? null : [
                { name: "prompting", value: humanDurationMs(op.promptMs) },
                { name: "re-focusing", value: humanDurationMs(op.refocusMs), op: "+" },
            ],
            result: { name: "steering", value: steerStr },
            note: steerMs == null
                ? "No focus stream for this window, so your time can't be measured."
                : `Each context switch costs up to ${humanDurationMs(OP.switchRecoveryMs)}, less if you submit sooner; overlapping switches merge.`,
        }, "", "th-opt2");
    const leverageGroup = fig(ratio(parallel), "average parallelism", {
        title: "Average parallelism",
        def: "Average number of agents aloft while any were",
        terms: [
            { name: "session − permission", value: dur(aloftMs) },
            { name: "agent uptime", value: dur(aloftWallMs), op: "÷" },
        ],
        note: "Agent uptime is the wall clock with at least one agent aloft.",
        result: { name: "parallelism", value: ratio(parallel) },
    }, "", "th-opt1")
        + fig(ratio(mult), "force multiplier", {
            title: "Force multiplier",
            def: "Useful agent time per unit of your attention",
            terms: steerMs == null ? null : [
                { name: "useful", value: dur(usefulMs) },
                { name: "steering", value: steerStr, op: "÷" },
            ],
            result: { name: "multiplier", value: ratio(mult) },
            color: "var(--c-working)",
        }, "green");
    el.topline.innerHTML = `<div class="th-group">${attentionGroup}</div>`
        + `<div class="th-group th-eq">${equation}</div>`
        + `<div class="th-group">${leverageGroup}</div>`;
    attachFormulaTips(el.topline);
    spaceEquationLabels();
}
// Sums all lanes, not just renderable ones, because summary.by_status.idle counts every lane.
function awayIdleTotalNs(data, op) {
    if (!op || !op.hasActivity)
        return 0;
    let totalMs = 0;
    for (const lane of (data && data.lanes) || [])
        totalMs += awayIdleMs(lane, op.present);
    return totalMs * 1e6;
}
function renderStatusKey(summary, awayIdleNs) {
    const byStatus = summary.by_status || {};
    const seen = new Set(STATUS_ORDER);
    const extra = Object.keys(byStatus).filter((k) => !seen.has(k)).sort();
    const keys = STATUS_ORDER.concat(extra);
    const away = Math.min(Math.max(0, awayIdleNs || 0), byStatus.idle || 0);
    el.statusKey.innerHTML = keys.map((k) => {
        const op = k === "delegating" ? DELEGATING_OPACITY : k === "dormant" ? DORMANT_OPACITY : k === "waiting" ? WAITING_OPACITY : 1;
        const swatchStyle = k === "suspended"
            ? `background:transparent;box-shadow:inset 0 0 0 1.5px ${statusColor(k)}`
            : k === "limited"
                ? `background:repeating-linear-gradient(45deg, ${statusColor(k)} 0 1.5px, transparent 1.5px 4px);box-shadow:inset 0 0 0 1px ${statusColor(k)}`
                : `background:${statusColor(k)}` + (op !== 1 ? `;opacity:${op}` : "");
        const splitIdle = k === "idle" && away > 0;
        const shown = splitIdle ? (byStatus[k] || 0) - away : byStatus[k] || 0;
        const tip = formulaTipHTML({
            title: statusLabel(k),
            def: STATUS_MEANING[k] || "",
            terms: splitIdle ? [
                { name: "idle", value: humanDuration(byStatus[k] || 0) },
                { name: "away", value: humanDuration(away), op: "−" },
            ] : null,
            result: { name: "idle (present)", value: humanDuration(shown) },
            note: "Summed across all sessions.",
            color: statusColor(k),
        });
        const row = `<span class="sk has-tip" data-tip="${escapeHTML(tip)}">
        <span class="sk-left">
          <span class="swatch" style="${swatchStyle}"></span>
          <span class="sk-name">${statusLabel(k)}</span>
        </span>
        <span class="sk-val">${humanDuration(shown)}</span>
      </span>`;
        if (!splitIdle)
            return row;
        const awayTip = formulaTipHTML({
            title: "Idle (away)",
            def: "Idle time while you were away from the machine",
            result: humanDuration(away),
            note: "Overnight, typically. Drawn darkened on the timeline and left out of the idle clock; nothing was waiting on anyone.",
            color: statusColor("idle"),
        });
        return row + `<span class="sk sk-away has-tip" data-tip="${escapeHTML(awayTip)}">
        <span class="sk-left">
          <span class="swatch" style="background:${statusColor("idle")};opacity:${IDLE_AWAY_OPACITY}"></span>
          <span class="sk-name">Idle (away)</span>
        </span>
        <span class="sk-val">${humanDuration(away)}</span>
      </span>`;
    }).join("");
    attachFormulaTips(el.statusKey);
}
function renderProviderKey(lanes) {
    if (!el.providerKey)
        return;
    const entries = providerLegend(lanes);
    if (!entries.length) {
        el.providerKey.hidden = true;
        el.providerKey.innerHTML = "";
        return;
    }
    el.providerKey.hidden = false;
    el.providerKey.innerHTML = entries.map((entry) => `<span class="pk">
        <span class="pk-dot" style="background:${provColor(entry.provider)}"></span>
        <span class="pk-name">${escapeHTML(entry.label)}</span>
        <span class="pk-count">${entry.count}</span>
      </span>`).join("");
}
function svgEl(name, attrs) {
    const e = document.createElementNS(SVGNS, name);
    for (const k in attrs)
        e.setAttribute(k, attrs[k]);
    return e;
}
// Canvas has no letter-spacing, so styles that set one add it back per character.
const textMeasureCtx = document.createElement("canvas").getContext("2d");
const textWidthCache = new Map();
function textWidth(str, style) {
    if (!str)
        return 0;
    const { size = 12, weight = 400, spacing = 0 } = style || {};
    const key = size + "/" + weight + "/" + spacing + "/" + str;
    let w = textWidthCache.get(key);
    if (w === undefined) {
        textMeasureCtx.font = `${weight} ${size}px ${MONO}`;
        w = textMeasureCtx.measureText(str).width + spacing * str.length;
        if (textWidthCache.size > 4000)
            textWidthCache.clear();
        textWidthCache.set(key, w);
    }
    return w;
}
function fitText(str, maxPx, style) {
    if (!str || maxPx <= 0)
        return "";
    if (textWidth(str, style) <= maxPx)
        return str;
    let lo = 0, hi = str.length;
    while (lo < hi) {
        const mid = (lo + hi + 1) >> 1;
        if (textWidth(str.slice(0, mid) + "…", style) <= maxPx)
            lo = mid;
        else
            hi = mid - 1;
    }
    return lo > 0 ? str.slice(0, lo) + "…" : "";
}
const GROUP_LABEL_STYLE = { size: 12, weight: 700, spacing: 0.6 };
const NAME_LABEL_STYLE = { size: 12.5, weight: 600, spacing: 0 };
// The gutter is a separate sticky svg because translating a <g> on scroll made Chrome re-rasterize every node.
const GUTTER_SHADOW_W = 10;
let gutterLayer = null;
function addGutter(node) { (gutterLayer || el.svg).appendChild(node); }
function openGutter(H) {
    const svg = el.gutterSvg;
    for (const node of [...svg.childNodes])
        if (node.nodeName !== "defs")
            node.remove();
    const W = GEO.GUTTER + GUTTER_SHADOW_W;
    svg.setAttribute("width", W);
    svg.setAttribute("height", H);
    svg.style.width = W + "px";
    svg.style.height = H + "px";
    const layer = svgEl("g", { class: "tl-gutter" });
    layer.appendChild(svgEl("rect", { class: "tl-gutter-bg", x: 0, y: 0, width: GEO.GUTTER, height: H }));
    svg.appendChild(layer);
    return layer;
}
function closeGutter(H) {
    if (!gutterLayer)
        return;
    gutterLayer.appendChild(svgEl("rect", {
        class: "tl-gutter-shadow", x: GEO.GUTTER, y: 0, width: GUTTER_SHADOW_W, height: H,
        fill: "url(#gutterShadow)",
    }));
}
function clearGutter() {
    gutterLayer = null;
    const svg = el.gutterSvg;
    for (const node of [...svg.childNodes])
        if (node.nodeName !== "defs")
            node.remove();
    svg.setAttribute("height", 0);
    svg.style.height = "0px";
    syncGutterFreeze();
}
let gutterScrolled = false;
function syncGutterFreeze() {
    const scrolled = el.wrap.scrollLeft > 0;
    if (scrolled === gutterScrolled)
        return;
    gutterScrolled = scrolled;
    el.gutterSvg.classList.toggle("scrolled", scrolled);
}
const GEO = {
    GUTTER: 232, RIGHT: 20, AXIS_Y: 17, PLOT_TOP: 28,
    PAD_TOP: 2, NAME_H: 17, BAR_H: 24, GAP: 3, PAD_BOTTOM: 2,
    SUB_ROW_H: 5, SUB_GAP: 2,
    GROUP_HEAD_H: 20,
    NAME_MIN_W: 28,
    GUTTER_PAD: 10,
    GROUP_LABEL_X: 24,
    OP_LANE_H: 52, OP_BAR_H: 20,
    PX_PER_HOUR: 240,
    AXIS_BOTTOM_H: 24,
    GROUP_COLLAPSED_H: 32,
    GROUP_COLLAPSE_MIN_PX: 24,
    SUB_MIN_PX: 4,
    SUB_MERGE_GAP_PX: 3,
};
const ZOOM_KEY = "sb-pxph";
const ZOOM_MIN = 60, ZOOM_MAX = 1200, ZOOM_FACTOR = 1.25;
const clampZoom = (v) => Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, v));
let pxPerHour = (function () {
    let v = NaN;
    try {
        v = parseFloat(localStorage.getItem(ZOOM_KEY));
    }
    catch (e) { }
    return clampZoom(isFinite(v) && v > 0 ? v : GEO.PX_PER_HOUR);
})();
let preferredPx = pxPerHour;
const dayViews = new Map();
let userScrollUntil = 0;
let pointerHeld = false;
function rememberDayView() {
    if (dataDay)
        dayViews.set(dataDay, { px: pxPerHour, scrollLeft: el.wrap.scrollLeft });
}
let scaleGeo = null;
const scaleNow = () => scaleGeo || scaleGeometry(0, 0, pxPerHour, ZOOM_MIN, ZOOM_MAX);
function plotWidthFor(span, fitPlotW) {
    scaleGeo = scaleGeometry(span, fitPlotW, pxPerHour, ZOOM_MIN, ZOOM_MAX);
    return scaleGeo.plotW;
}
function setZoom(next) {
    next = Math.round(clampZoom(next));
    if (next === Math.round(pxPerHour)) {
        updateZoomReadout();
        return;
    }
    const wrap = el.wrap;
    const sw = wrap.scrollWidth, cw = wrap.clientWidth;
    const centerFrac = sw > cw ? (wrap.scrollLeft + cw / 2) / sw : 0.5;
    pxPerHour = next;
    preferredPx = next;
    try {
        localStorage.setItem(ZOOM_KEY, String(next));
    }
    catch (e) { }
    if (win.pending) {
        renderSkeleton();
        updateZoomReadout();
        return;
    }
    if (lastData) {
        renderChartArea(lastData);
        const nsw = wrap.scrollWidth;
        if (nsw > wrap.clientWidth)
            wrap.scrollLeft = centerFrac * nsw - wrap.clientWidth / 2;
    }
    rememberDayView();
    updateZoomReadout();
}
const FIT_MARGIN = 0.03;
function fitAloftToWindow(auto) {
    if (!lastData || win.pending)
        return;
    const lanes = renderableLanes(lastData.lanes);
    const { t0, t1 } = windowBounds(lastData, lanes);
    const geo = scaleNow();
    const hours = (t1 - t0) / 3600e3;
    if (!(geo.fit > 0 && hours > 0))
        return;
    const fit = fitAloftSpan(aloftFlightSpans(lanes), t0, t1, geo.fit * hours, FIT_MARGIN, ZOOM_MIN, ZOOM_MAX);
    if (!fit)
        return;
    pxPerHour = clampZoom(fit.pxPerHour);
    if (!auto) {
        preferredPx = pxPerHour;
        try {
            localStorage.setItem(ZOOM_KEY, String(pxPerHour));
        }
        catch (e) { }
    }
    renderChartArea(lastData);
    el.wrap.scrollLeft = fit.scrollLeft;
    syncGutterFreeze();
    if (!auto)
        rememberDayView();
    updateZoomReadout();
}
function applyDayView(isNewDay) {
    if (!lastData || !isNewDay || (currentView !== "sessions" && currentView !== "line"))
        return;
    const hasAloft = aloftFlightSpans(renderableLanes(lastData.lanes)).some((x) => x.e > x.s);
    const saved = (dataDay && dayViews.get(dataDay)) || null;
    const action = dayViewAction({ isNewDay, saved, hasAloft });
    if (action === "fit") {
        fitAloftToWindow(true);
        return;
    }
    if (action === "restore" && saved) {
        pxPerHour = saved.px;
        renderChartArea(lastData);
        el.wrap.scrollLeft = saved.scrollLeft;
        syncGutterFreeze();
        updateZoomReadout();
        return;
    }
    if (pxPerHour !== preferredPx) {
        pxPerHour = preferredPx;
        renderChartArea(lastData);
        updateZoomReadout();
    }
}
function updateZoomReadout() {
    const geo = scaleNow();
    if (el.zoomVal)
        el.zoomVal.textContent = String(Math.round(geo.effective));
    if (el.zoomIn)
        el.zoomIn.disabled = !geo.canZoomIn;
    if (el.zoomOut) {
        el.zoomOut.disabled = !geo.canZoomOut;
        el.zoomOut.title = geo.atFit && !geo.canZoomOut
            ? "Already fits the width — nothing left to compress"
            : "Zoom out — compress time (-)";
    }
}
const groupCollapseOverride = new Map();
function toggleGroupCollapse(project, currentlyCollapsed) {
    groupCollapseOverride.set(project, !currentlyCollapsed);
    if (lastData && !win.pending)
        renderTimeline(lastData);
}
function laneHeight(lane) {
    let h = GEO.PAD_TOP + GEO.NAME_H + GEO.BAR_H + GEO.PAD_BOTTOM;
    const rows = packSubagents(lane).rows;
    if (rows)
        h += GEO.GAP + rows * (GEO.SUB_ROW_H + GEO.SUB_GAP);
    return h;
}
function rowHeight(laneList) {
    let h = GEO.PAD_TOP + GEO.NAME_H + GEO.BAR_H + GEO.PAD_BOTTOM;
    for (const lane of laneList)
        h = Math.max(h, laneHeight(lane));
    return h;
}
function windowBounds(data, lanes) {
    const summary = data.summary || {};
    let t0 = Date.parse(summary.from);
    let t1 = Date.parse(summary.to);
    if (!isFinite(t0) || !isFinite(t1) || t1 <= t0) {
        t0 = Infinity;
        t1 = -Infinity;
        for (const lane of lanes)
            for (const iv of lane.intervals || []) {
                t0 = Math.min(t0, Date.parse(iv.start));
                t1 = Math.max(t1, Date.parse(iv.end));
            }
        if (!isFinite(t0) || !isFinite(t1) || t1 <= t0)
            t1 = t0 + 1;
    }
    return { ...dayWindowMs(dataDay, t0, t1, Date.now()), dataT0: t0, dataT1: t1 };
}
// Anchors once per day and view, so neither a poll nor the user's own scrolling is undone.
const SCROLL_LEAD_PX = 36;
let scrollAnchorKey = null;
function anchorWindowScroll(xOf, firstActivityMs) {
    const key = dataDay + "/" + currentView;
    if (key === scrollAnchorKey)
        return;
    scrollAnchorKey = key;
    const wrap = el.wrap;
    const max = wrap.scrollWidth - wrap.clientWidth;
    if (max <= 0)
        return;
    wrap.scrollLeft = isLiveWindow()
        ? max
        : Math.min(max, Math.max(0, xOf(firstActivityMs) - SCROLL_LEAD_PX));
    syncGutterFreeze(); // the scroll event is async; the column must not lag a frame
}
function addSplitRule(cls, y, W) {
    addGutter(svgEl("line", { class: cls, x1: 0, y1: y, x2: GEO.GUTTER, y2: y }));
    el.svg.appendChild(svgEl("line", { class: cls, x1: GEO.GUTTER, y1: y, x2: W, y2: y }));
}
function addSplitBand(cls, y, height, W, bind) {
    const left = svgEl("rect", { class: cls, x: 0, y, width: GEO.GUTTER, height });
    const right = svgEl("rect", { class: cls, x: GEO.GUTTER, y, width: Math.max(0, W - GEO.GUTTER), height });
    if (bind) {
        bind(left);
        bind(right);
    }
    addGutter(left);
    el.svg.appendChild(right);
}
function renderTimeline(data) {
    const lanes = renderableLanes(data.lanes);
    for (const node of [...el.svg.childNodes])
        if (node.nodeName !== "defs")
            node.remove();
    gutterLayer = null;
    hideTip();
    if (lanes.length === 0) {
        el.empty.hidden = false;
        el.svg.setAttribute("height", 0);
        el.svg.style.height = "0px";
        clearGutter();
        scaleGeo = null;
        return;
    }
    el.empty.hidden = true;
    const { t0, t1, dataT0 } = windowBounds(data, lanes);
    const span = t1 - t0;
    const containerW = Math.max(620, el.wrap.clientWidth);
    const fitPlotW = Math.max(160, containerW - GEO.GUTTER - GEO.RIGHT);
    const plotW = plotWidthFor(span, fitPlotW);
    const W = GEO.GUTTER + plotW + GEO.RIGHT;
    const msToPx = (ms) => (ms / span) * plotW;
    const opTop = GEO.PLOT_TOP;
    const op = computeOperatorTime(data);
    const groups = groupByProject(lanes);
    let yCursor = GEO.PLOT_TOP + GEO.OP_LANE_H;
    let rowIdx = 0;
    for (const g of groups) {
        g.collapsed = groupCollapsed(g, msToPx);
        if (g.collapsed) {
            g.headY = yCursor;
            g.rows = [];
            yCursor += GEO.GROUP_COLLAPSED_H;
            continue;
        }
        g.headY = yCursor;
        yCursor += GEO.GROUP_HEAD_H;
        g.rows = packLanes(g.lanes).map((laneList, i) => {
            const row = {
                lanes: laneList,
                top: yCursor,
                height: rowHeight(laneList),
                idx: rowIdx++,
                firstInGroup: i === 0,
            };
            yCursor += row.height;
            return row;
        });
    }
    const plotBottom = yCursor;
    const H = plotBottom + GEO.AXIS_BOTTOM_H;
    el.svg.setAttribute("width", W);
    el.svg.setAttribute("height", H);
    el.svg.style.width = W + "px";
    el.svg.style.height = H + "px";
    gutterLayer = openGutter(H);
    lastPlotShape = {
        W, H,
        rows: groups.reduce((acc, g) => acc.concat(g.rows.map((r) => ({ top: r.top, height: r.height }))), []),
    };
    const x = (ms) => {
        let px = GEO.GUTTER + ((ms - t0) / span) * plotW;
        if (px < GEO.GUTTER)
            px = GEO.GUTTER;
        if (px > GEO.GUTTER + plotW)
            px = GEO.GUTTER + plotW;
        return px;
    };
    const activity = data.activity || [];
    const idleBands = unionMs(spansToMs(activity.filter((a) => a.state === "idle")));
    const activeGlobal = unionMs(spansToMs(activity.filter((a) => a.state === "active")));
    const haveActivity = activity.length > 0;
    const presentGlobal = haveActivity ? op.present : null;
    for (const [s, e] of idleBands) {
        el.svg.appendChild(svgEl("rect", {
            class: "idle-band", x: x(s), y: GEO.PLOT_TOP, width: Math.max(1, x(e) - x(s)),
            height: plotBottom - GEO.PLOT_TOP,
        }));
    }
    const { ticks, step } = axisTicks(t0, t1, plotW);
    const showDate = step >= 24 * 3600e3;
    const bottomLabelY = plotBottom + 16;
    const fmtTick = (t) => {
        const d = new Date(t);
        return showDate
            ? d.toLocaleDateString([], { month: "2-digit", day: "2-digit" })
            : d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
    };
    for (const t of ticks) {
        const px = x(t);
        el.svg.appendChild(svgEl("line", { class: "axis-tick", x1: px, y1: GEO.PLOT_TOP, x2: px, y2: plotBottom }));
        const top = svgEl("text", { class: "axis-label", x: px + 3, y: GEO.AXIS_Y });
        top.textContent = fmtTick(t);
        el.svg.appendChild(top);
        const bot = svgEl("text", { class: "axis-label", x: px + 3, y: bottomLabelY });
        bot.textContent = fmtTick(t);
        el.svg.appendChild(bot);
    }
    addGutter(svgEl("line", { class: "axis-line", x1: GEO.GUTTER, y1: GEO.PLOT_TOP, x2: GEO.GUTTER, y2: plotBottom }));
    el.svg.appendChild(svgEl("line", { class: "axis-line", x1: GEO.GUTTER, y1: plotBottom, x2: GEO.GUTTER + plotW, y2: plotBottom }));
    // Drawn before the lanes so the markers sit behind the bars.
    const rulerLayer = svgEl("g", { class: "ctx-switches", "aria-hidden": "true" });
    el.svg.appendChild(rulerLayer);
    for (const g of groups) {
        if (g.collapsed)
            drawCollapsedGroup(g, x, W);
        else
            drawGroupHeader(g, W);
    }
    drawOperatorLane(op, opTop, x, W);
    for (const g of groups)
        for (const row of g.rows) {
            drawRow(row, x, W, haveActivity, activeGlobal, presentGlobal, op.readerFocus);
        }
    fillSwitchRulers(rulerLayer, op.switchTimes, x, plotBottom);
    drawSwitchArrows(op.switchList, data.lanes, groups, x, t0, t1);
    closeGutter(H);
    syncGutterFreeze();
    drawSweepCurtain(W, H, GEO.PLOT_TOP, plotBottom);
    anchorWindowScroll(x, dataT0);
}
function fillSwitchRulers(layer, switchTimes, x, plotBottom) {
    if (!(el.optCtxSwitches && el.optCtxSwitches.checked))
        return;
    const covers = [];
    const sel = ".bar, .subagent-bar, .subagent-cluster, .focus-overlay, .name-seg, .provider-spine, .op-bar";
    for (const r of el.svg.querySelectorAll(sel)) {
        if (r.getAttribute("fill") === "none")
            continue;
        const rx = parseFloat(r.getAttribute("x")), ry = parseFloat(r.getAttribute("y"));
        const rw = parseFloat(r.getAttribute("width")), rh = parseFloat(r.getAttribute("height"));
        covers.push([rx, rx + rw, ry, ry + rh]);
    }
    for (const t of switchTimes) {
        const px = x(t);
        const here = covers.filter((c) => c[0] <= px && px <= c[1]).map((c) => [c[2], c[3]]);
        for (const [ya, yb] of rulerSegments(GEO.PLOT_TOP, plotBottom, here)) {
            layer.appendChild(svgEl("line", { class: "ctx-switch", x1: px, y1: ya, x2: px, y2: yb }));
        }
    }
}
function drawSwitchArrows(switchList, dataLanes, groups, x, t0, t1) {
    const label = el.optCtxSwitches && el.optCtxSwitches.closest("label");
    if (label)
        label.title = "Toggle with Shift+C";
    arrowCtx = null;
    if (!(el.optCtxSwitches && el.optCtxSwitches.checked) || !switchList.length)
        return;
    const laneY = {};
    for (const g of groups)
        for (const row of g.rows) {
            const mid = row.top + GEO.PAD_TOP + GEO.NAME_H + GEO.BAR_H / 2;
            for (const lane of row.lanes)
                laneY[laneInstanceKey(lane)] = mid;
        }
    const lanesByKey = new Map();
    for (const lane of dataLanes || []) {
        const key = laneIdentity(lane);
        if (!lanesByKey.has(key))
            lanesByKey.set(key, []);
        lanesByKey.get(key)?.push(lane);
    }
    arrowCtx = { switchList, laneY, lanesByKey, x, t0, t1, label, layer: null };
    paintSwitchArrows();
}
let arrowCtx = null;
let arrowRaf = 0;
function scheduleArrowRepaint() {
    if (arrowRaf || !arrowCtx || currentView !== "sessions")
        return;
    arrowRaf = requestAnimationFrame(() => {
        arrowRaf = 0;
        paintSwitchArrows();
    });
}
function paintSwitchArrows() {
    const c = arrowCtx;
    if (!c)
        return;
    const xa = c.x(c.t0), xb = c.x(c.t1);
    const toTime = (px) => c.t0 + ((px - xa) / (xb - xa)) * (c.t1 - c.t0);
    const left = el.wrap.scrollLeft + GEO.GUTTER, right = el.wrap.scrollLeft + el.wrap.clientWidth;
    const viewable = xb > xa && right > left;
    const { arrows, capped, total } = switchArrows(c.switchList, {
        laneY: c.laneY, x: c.x, t0: viewable ? toTime(left) : c.t0, t1: viewable ? toTime(right) : c.t1,
        halfH: GEO.BAR_H / 2 + 1.5, excursionLimitMs: OP.excursionLimitMs,
        spanFrom: (key, atMs) => outgoingFocus(c.lanesByKey.get(key), atMs),
        spanTo: (key, atMs) => incomingFocus(c.lanesByKey.get(key), atMs),
    });
    if (c.label) {
        c.label.title = capped
            ? `Toggle with Shift+C. ${total} switches in view, over the 600 limit, so no arrows are drawn. Zoom in to see them.`
            : "Toggle with Shift+C";
    }
    let layer = null;
    if (arrows.length) {
        layer = svgEl("g", { class: "switch-arrows", "aria-hidden": "true" });
        for (const a of arrows) {
            const d = `M${a.points.map((p) => p.join(",")).join(" L")}`;
            layer.appendChild(svgEl("path", { class: "switch-arrow", d }));
            layer.appendChild(svgEl("polygon", { class: "switch-arrow-head", points: a.head.map((p) => p.join(",")).join(" ") }));
        }
    }
    const old = c.layer;
    if (old && old.isConnected) {
        if (layer)
            old.replaceWith(layer);
        else
            old.remove();
    }
    else if (layer) {
        el.svg.appendChild(layer);
    }
    c.layer = layer;
}
let sweepCurtain = null;
let sweepGeo = { W: 0, H: 0, top: 0, bottom: 0 };
function drawSweepCurtain(W, H, top, bottom) {
    if (!sweeping())
        return;
    if (!sweepCurtain) {
        sweepCurtain = svgEl("g", { class: "tl-sweep", "aria-hidden": "true" });
        sweepCurtain.appendChild(svgEl("rect", { class: "tl-sweep-cover", y: 0 }));
        sweepCurtain.appendChild(svgEl("line", { class: "tl-sweep-edge" }));
    }
    sweepGeo = { W, H, top, bottom };
    el.svg.appendChild(sweepCurtain);
    moveSweepCurtain();
}
function moveSweepCurtain() {
    if (!sweepCurtain)
        return;
    if (!sweeping()) {
        sweepCurtain.remove();
        return;
    }
    const p = sweepProgress();
    const x = sweepX(sweepGeo.W);
    const cover = sweepCurtain.firstElementChild;
    const edge = sweepCurtain.lastElementChild;
    cover.setAttribute("x", x);
    cover.setAttribute("width", Math.max(0, sweepGeo.W - x));
    cover.setAttribute("height", sweepGeo.H);
    edge.setAttribute("x1", x);
    edge.setAttribute("x2", x);
    edge.setAttribute("y1", sweepGeo.top);
    edge.setAttribute("y2", sweepGeo.bottom);
    edge.setAttribute("opacity", 1 - ramp(p, 0.8, 1));
}
function groupByProject(lanes) {
    const map = new Map();
    for (const lane of lanes) {
        const key = lane.project || "(no project)";
        if (!map.has(key))
            map.set(key, []);
        map.get(key)?.push(lane);
    }
    const keys = [...map.keys()].sort((a, b) => {
        const an = a === "(no project)", bn = b === "(no project)";
        if (an !== bn)
            return an ? 1 : -1;
        return a.localeCompare(b);
    });
    return keys.map((k) => {
        const groupLanes = map.get(k);
        const full = groupLanes.map((l) => l.project_full).find(Boolean);
        return { project: k, projectFull: full || k, lanes: groupLanes, collapsed: false, headY: 0, rows: [] };
    });
}
function autoCollapseGroup(g, msToPx) {
    let maxPx = 0;
    for (const lane of g.lanes) {
        const w = msToPx(Date.parse(lane.end) - Date.parse(lane.start));
        if (isFinite(w) && w > maxPx)
            maxPx = w;
    }
    return maxPx < GEO.GROUP_COLLAPSE_MIN_PX;
}
function groupCollapsed(g, msToPx) {
    const ov = groupCollapseOverride.get(g.project);
    return ov === undefined ? autoCollapseGroup(g, msToPx) : ov;
}
function groupLabelEl(g, y, maxPx) {
    const count = " · " + g.lanes.length;
    const countW = textWidth(count, GROUP_LABEL_STYLE);
    const name = fitText((g.projectFull || g.project).toUpperCase(), maxPx - countW, GROUP_LABEL_STYLE);
    const gl = svgEl("text", { class: "group-label", x: GEO.GROUP_LABEL_X, y });
    gl.textContent = name;
    const c = svgEl("tspan", { class: "group-count" });
    c.textContent = count;
    gl.appendChild(c);
    return gl;
}
function drawGroupHeader(g, W) {
    addSplitRule("group-rule", g.headY + GEO.GROUP_HEAD_H - 3, W);
    const caret = svgEl("text", { class: "group-caret", x: GEO.GUTTER_PAD, y: g.headY + 13 });
    caret.textContent = "▾";
    addGutter(caret);
    addGutter(groupLabelEl(g, g.headY + 13, GEO.GUTTER - GEO.GUTTER_PAD - GEO.GROUP_LABEL_X));
    const hit = svgEl("rect", { class: "group-hit", x: 0, y: g.headY, width: GEO.GUTTER, height: GEO.GROUP_HEAD_H });
    attachTip(hit, () => `<div class="t-status">${escapeHTML(g.projectFull || g.project)}</div>`
        + `<div class="t-hint">Click to collapse</div>`);
    hit.addEventListener("click", () => toggleGroupCollapse(g.project, false));
    addGutter(hit);
}
function drawCollapsedGroup(g, x, W) {
    const top = g.headY;
    const midY = top + GEO.GROUP_COLLAPSED_H / 2;
    addSplitRule("group-rule", top, W);
    addSplitBand("group-collapsed-bg", top, GEO.GROUP_COLLAPSED_H, W, (bg) => {
        bg.addEventListener("click", () => toggleGroupCollapse(g.project, true));
        attachTip(bg, () => `<div class="t-status">${escapeHTML(g.projectFull || g.project)}</div>`
            + `<div class="t-hint">click to expand · ${g.lanes.length} session${g.lanes.length === 1 ? "" : "s"}</div>`);
    });
    const caret = svgEl("text", { class: "group-caret", x: GEO.GUTTER_PAD, y: top + 14 });
    caret.textContent = "▸";
    addGutter(caret);
    let activeMs = 0, cost = 0, haveCost = false;
    for (const lane of g.lanes) {
        activeMs += laneActiveMs(lane);
        const amount = apiEquivalentCost(lane);
        if (amount != null) {
            cost += amount;
            haveCost = true;
        }
    }
    addGutter(groupLabelEl(g, top + 14, GEO.GUTTER - GEO.GUTTER_PAD - GEO.GROUP_LABEL_X));
    const meta = svgEl("text", { class: "group-collapsed-meta", x: GEO.GROUP_LABEL_X, y: top + 26 });
    meta.textContent = `${humanDurationCoarseMs(activeMs)}${haveCost ? " · " + fmtUSD(cost) : ""}`;
    addGutter(meta);
    const sy = midY - 3;
    for (const lane of g.lanes) {
        const sx = x(Date.parse(lane.start));
        const sw = Math.max(2, x(Date.parse(lane.end)) - sx);
        const bar = svgEl("rect", { class: "group-spark", x: sx, y: sy, width: sw, height: 6, rx: 1.5 });
        attachTip(bar, () => gutterTipHTML(lane, currentName(lane)));
        bar.addEventListener("click", () => toggleGroupCollapse(g.project, true));
        el.svg.appendChild(bar);
    }
}
function drawOperatorLane(op, rowTop, x, W) {
    const barY = rowTop + Math.round((GEO.OP_LANE_H - GEO.OP_BAR_H) / 2);
    addSplitBand("lane-bg op-lane-bg", rowTop, GEO.OP_LANE_H, W);
    addSplitRule("group-rule", rowTop + GEO.OP_LANE_H, W);
    const gutter = svgEl("g", { class: "lane-gutter" });
    const main = svgEl("text", { class: "lane-label", x: 10, y: rowTop + 19 });
    main.textContent = "Operator";
    const pct = op.freeFrac == null ? "" : ` · ${Math.round(op.freeFrac * 100)}% of run`;
    const sub = svgEl("text", { class: "lane-sub", x: 10, y: rowTop + 35 });
    sub.textContent = `Free ${humanDurationMs(op.freeMs)}${pct}`;
    gutter.appendChild(main);
    gutter.appendChild(sub);
    attachTip(gutter, () => operatorTipHTML(op));
    addGutter(gutter);
    for (const [s, e] of op.free) {
        const bx = x(s), bw = Math.max(1, x(e) - bx);
        const r = svgEl("rect", { class: "op-bar op-free", x: bx, y: barY, width: bw, height: GEO.OP_BAR_H, rx: 2, fill: OP_FREE_COLOR });
        attachTip(r, () => opSegTipHTML("free", s, e));
        el.svg.appendChild(r);
    }
    for (const [s, e] of op.occupied) {
        const bx = x(s), bw = Math.max(1, x(e) - bx);
        const r = svgEl("rect", { class: "op-bar op-occupied", x: bx, y: barY, width: bw, height: GEO.OP_BAR_H, rx: 2, fill: OP_OCCUPIED_COLOR });
        attachTip(r, () => opSegTipHTML("occupied", s, e) + readerRowsHTML(readersDuring(lastData && lastData.readers, s, e)));
        el.svg.appendChild(r);
    }
}
function drawRow(row, x, W, haveActivity, activeGlobal, presentGlobal, readerFocus) {
    const rowTop = row.top;
    addSplitBand(row.idx % 2 ? "lane-bg odd" : "lane-bg", rowTop, row.height, W);
    if (!row.firstInGroup)
        addSplitRule("lane-sep", rowTop, W);
    for (const lane of row.lanes)
        drawSession(lane, rowTop, x, haveActivity, activeGlobal, presentGlobal, readerFocus);
}
function drawSession(lane, rowTop, x, haveActivity, activeGlobal, presentGlobal, readerFocus) {
    const nameY = rowTop + GEO.PAD_TOP;
    const barY = nameY + GEO.NAME_H;
    const subTop = barY + GEO.BAR_H + GEO.GAP;
    const segs = nameSegments(lane);
    const laneFlag = flagForLane(lane);
    segs.forEach((seg, i) => {
        const sx = x(seg.start), ex = x(seg.end), sw = Math.max(1, ex - sx);
        const isLead = seg.kind === "lead";
        const flaggedNow = laneFlag && laneFlag.status !== "reverted";
        const bg = svgEl("rect", {
            class: "name-seg" + (isLead ? " lead" : "") + (flaggedNow ? " flagged" : ""),
            x: sx, y: nameY, width: sw, height: GEO.NAME_H, rx: 1,
        });
        bg.setAttribute("data-session", laneIdentity(lane));
        bg.addEventListener("contextmenu", (ev) => { ev.preventDefault(); ev.stopPropagation(); openLaneMenu(lane, ev); });
        attachTip(bg, () => nameSegTipHTML(lane, seg));
        bg.addEventListener("click", (ev) => {
            ev.stopPropagation();
            pinPopout(sessionPopoutHTML(lane), ev);
        });
        el.svg.appendChild(bg);
        if (i > 0)
            el.svg.appendChild(svgEl("line", { class: "name-div", x1: sx, y1: nameY, x2: sx, y2: barY + GEO.BAR_H }));
        if (sw >= GEO.NAME_MIN_W && seg.label) {
            const t = svgEl("text", { class: "name-seg-label" + (isLead ? " lead" : ""), x: sx + 4, y: nameY + 12.5 });
            t.textContent = fitText(seg.label, sw - 8, NAME_LABEL_STYLE);
            el.svg.appendChild(t);
        }
    });
    if (laneFlag && laneFlag.status !== "reverted") {
        const settled = laneFlag.status === "applied" || laneFlag.status === "pending_review";
        const badge = svgEl("text", {
            class: "flag-badge" + (settled ? "" : " pending"),
            x: x(Date.parse(lane.start)) + 3, y: nameY - 2,
        });
        badge.textContent = "⚑";
        el.svg.appendChild(badge);
    }
    const chip = serviceChip(lane.services);
    if (chip) {
        const chipEnd = x(Date.parse(lane.end)) - 4;
        const t = svgEl("text", { class: "service-chip", x: chipEnd, y: nameY + 12.5, "text-anchor": "end" });
        t.textContent = chip;
        attachTip(t, () => `<div class="t-status" style="color:${STATUS_COLORS.suspended}">Service</div>`
            + (lane.services || []).map((s) => `<div class="t-desc">${escapeHTML(s.name)}${s.port ? " :" + s.port : ""} · ${escapeHTML(s.state)}</div>`).join("")
            + `<div class="t-hint">Declared by ${escapeHTML([...new Set((lane.services || []).map((s) => s.source))].join(", "))}. Does not hold the session in Waiting</div>`);
        el.svg.appendChild(t);
    }
    for (const iv of lane.intervals || []) {
        const start = Date.parse(iv.start);
        const end = Date.parse(iv.end);
        const pieces = iv.status === "idle" && presentGlobal
            ? presenceSplitMs(start, end, presentGlobal) : null;
        if (pieces && pieces.length) {
            for (const p of pieces) {
                const px = x(p.s);
                const attrs = {
                    class: "bar", x: px, y: barY, width: Math.max(1, x(p.e) - px),
                    height: GEO.BAR_H, rx: 2, fill: statusColor(iv.status),
                };
                if (p.away)
                    attrs["fill-opacity"] = IDLE_AWAY_OPACITY;
                const rect = svgEl("rect", attrs);
                attachTip(rect, () => intervalTipHTML(lane, iv, p));
                el.svg.appendChild(rect);
            }
            continue;
        }
        const bx = x(start);
        const bw = Math.max(1, x(end) - bx);
        const attrs = {
            class: "bar", x: bx, y: barY, width: bw, height: GEO.BAR_H, rx: 2,
            fill: statusColor(collapsedStatus(shownStatus(iv), subagentsShown())),
        };
        if (!subagentsShown() && (iv.status === "delegating" || iv.status === "dormant")) {
            // Drawn as plain working; the tooltip still reports the real status.
        }
        else if (iv.status === "suspended" && iv.underlying) {
            attrs["fill-opacity"] = iv.underlying === "dormant" ? DORMANT_OPACITY : SUSPENDED_OPACITY;
            attrs.stroke = STATUS_COLORS.suspended;
            attrs["stroke-width"] = 1;
        }
        else if (iv.status === "limited")
            attrs.fill = "url(#limitedhatch)";
        else if (iv.status === "delegating")
            attrs["fill-opacity"] = DELEGATING_OPACITY;
        else if (iv.status === "dormant")
            attrs["fill-opacity"] = DORMANT_OPACITY;
        else if (iv.status === "waiting")
            attrs["fill-opacity"] = WAITING_OPACITY;
        const rect = svgEl("rect", attrs);
        attachTip(rect, () => intervalTipHTML(lane, iv));
        rect.addEventListener("contextmenu", (ev) => { ev.preventDefault(); ev.stopPropagation(); openLaneMenu(lane, ev); });
        el.svg.appendChild(rect);
    }
    for (const [ws, we] of spansToMs(lane.tool_waits)) {
        const wx = x(ws), ww = Math.max(1, x(we) - wx);
        const overlay = svgEl("rect", {
            class: "tool-wait", x: wx, y: barY, width: ww, height: GEO.BAR_H, rx: 2, fill: "url(#toolwaithatch)",
        });
        attachTip(overlay, () => toolWaitTipHTML(String(lane.labels?.[0] || "Session"), ws, we, lane.tool_calls));
        el.svg.appendChild(overlay);
    }
    const tail = suspectTailMs(lane);
    if (tail) {
        const [ts, te] = tail;
        const tx = Math.max(x(Date.parse(lane.start)), x(ts));
        const tw = Math.max(2, x(te) - tx);
        const overlay = svgEl("rect", {
            class: "suspect-overlay", x: tx, y: barY - 1.5, width: tw, height: GEO.BAR_H + 3, rx: 2,
            fill: "url(#suspecthatch)",
        });
        attachTip(overlay, () => suspectTipHTML(lane));
        el.svg.appendChild(overlay);
        if (tw >= 14) {
            const badge = svgEl("text", { class: "suspect-badge", x: tx + 5, y: barY + GEO.BAR_H - 2 });
            badge.textContent = "?";
            el.svg.appendChild(badge);
        }
    }
    const dataProvider = laneProvider(lane);
    if (lane.provider || lane.data_provider) {
        const spineX = x(Date.parse(lane.start));
        const spine = svgEl("rect", {
            class: "provider-spine", x: spineX, y: nameY, width: 3,
            height: barY + GEO.BAR_H - nameY, rx: 1, fill: provColor(dataProvider),
        });
        attachTip(spine, () => `<div class="t-status" style="color:${provColor(dataProvider)}">${escapeHTML(providerLabel(dataProvider))}</div><div class="t-hint">Data provider</div>`);
        el.svg.appendChild(spine);
    }
    if (focusEnabled()) {
        const focusMs = spansToMs(lane.focus);
        if (focusMs.length) {
            const attended = haveActivity ? intersectMs(focusMs, activeGlobal) : unionMs(focusMs);
            for (const [s, e] of attended) {
                const ox = x(s), ow = Math.max(1, x(e) - ox);
                el.svg.appendChild(svgEl("rect", {
                    class: "focus-overlay", x: ox, y: barY - 1.5, width: ow, height: GEO.BAR_H + 3, rx: 2,
                }));
            }
        }
        const reading = readerFocus && readerFocus.get(laneInstanceKey(lane));
        if (reading) {
            const shown = haveActivity ? intersectMs(reading, activeGlobal) : reading;
            for (const [s, e] of shown) {
                const ox = x(s), ow = Math.max(1, x(e) - ox);
                const overlay = svgEl("rect", {
                    class: "reader-overlay", x: ox, y: barY - 1.5, width: ow, height: GEO.BAR_H + 3, rx: 2, fill: "none",
                });
                attachTip(overlay, () => readerTipHTML(lane, s, e));
                el.svg.appendChild(overlay);
            }
        }
    }
    const { subs, rows } = packSubagents(lane);
    for (let r = 0; r < rows; r++) {
        const rowSubs = subs.filter((sa) => sa.row === r);
        const ry = subTop + r * (GEO.SUB_ROW_H + GEO.SUB_GAP);
        for (const cell of clusterSubagents(rowSubs, x)) {
            if (cell.merged) {
                const cx = x(cell.s), cw = Math.max(6, x(cell.e) - cx);
                const bar = svgEl("rect", {
                    class: "subagent-cluster", x: cx, y: ry, width: cw, height: GEO.SUB_ROW_H, rx: 1.5, fill: SUBAGENT_COLOR,
                });
                attachTip(bar, () => subagentClusterTipHTML(cell, lane));
                bar.addEventListener("click", (ev) => { ev.stopPropagation(); pinPopout(subagentClusterPopoutHTML(cell, lane), ev); });
                el.svg.appendChild(bar);
                if (cw >= 15) {
                    const t = svgEl("text", { class: "subagent-count", x: cx + cw / 2, y: ry + GEO.SUB_ROW_H - 0.6, "text-anchor": "middle" });
                    t.textContent = "×" + cell.members.length;
                    el.svg.appendChild(t);
                }
            }
            else {
                const sa = cell.sa;
                const sx = x(sa.s), sw = Math.max(2, x(sa.e) - sx);
                const bar = svgEl("rect", {
                    class: sa.suspect ? "subagent-bar subagent-phantom" : "subagent-bar",
                    x: sx, y: ry, width: sw, height: GEO.SUB_ROW_H, rx: 1.5,
                    fill: sa.attention_only ? "none" : sa.suspect ? "url(#suspecthatch)" : SUBAGENT_COLOR,
                });
                attachTip(bar, () => subagentTipHTML(sa));
                bar.addEventListener("click", (ev) => { ev.stopPropagation(); pinPopout(subagentPopoutHTML(sa), ev); });
                el.svg.appendChild(bar);
                for (const [ws0, we0] of spansToMs(sa.tool_waits)) {
                    const ws = Math.max(sa.s, ws0), we = Math.min(sa.e, we0);
                    if (!(we > ws))
                        continue;
                    const wx = x(ws), ww = Math.max(1, x(we) - wx);
                    const overlay = svgEl("rect", {
                        class: "tool-wait", x: wx, y: ry, width: ww, height: GEO.SUB_ROW_H, rx: 1.5, fill: "url(#toolwaithatch)",
                    });
                    attachTip(overlay, () => toolWaitTipHTML(sa.agent_type || "Subagent", ws, we, sa.tool_calls));
                    overlay.addEventListener("click", (ev) => { ev.stopPropagation(); pinPopout(subagentPopoutHTML(sa), ev); });
                    el.svg.appendChild(overlay);
                }
                for (const wait of sa.attention || []) {
                    if (wait.suspect)
                        continue;
                    const ws = Math.max(sa.s, Date.parse(wait.start));
                    const we = Math.min(sa.e, Date.parse(wait.end));
                    if (!(isFinite(ws) && isFinite(we) && we > ws))
                        continue;
                    const wx = x(ws), ww = Math.max(2, x(we) - wx);
                    const overlay = svgEl("rect", {
                        class: "subagent-attention " + (wait.reason === "user_input" ? "user-input" : "approval"),
                        x: wx, y: ry, width: ww, height: GEO.SUB_ROW_H, rx: 1.5,
                    });
                    attachTip(overlay, () => subagentAttentionTipHTML(sa, wait));
                    overlay.addEventListener("click", (ev) => { ev.stopPropagation(); pinPopout(subagentPopoutHTML(sa), ev); });
                    el.svg.appendChild(overlay);
                }
            }
        }
    }
}
function clusterSubagents(rowSubs, x) {
    const out = [];
    let i = 0;
    while (i < rowSubs.length) {
        const first = rowSubs[i];
        if (x(first.e) - x(first.s) >= GEO.SUB_MIN_PX) {
            out.push({ merged: false, sa: first });
            i++;
            continue;
        }
        const members = [first];
        let lastE = first.e, j = i;
        while (j + 1 < rowSubs.length) {
            const next = rowSubs[j + 1];
            const thin = x(next.e) - x(next.s) < GEO.SUB_MIN_PX;
            const near = x(next.s) - x(lastE) <= GEO.SUB_MERGE_GAP_PX;
            if (thin && near) {
                members.push(next);
                if (next.e > lastE)
                    lastE = next.e;
                j++;
            }
            else
                break;
        }
        out.push(members.length === 1 ? { merged: false, sa: first } : { merged: true, s: first.s, e: lastE, members });
        i = j + 1;
    }
    return out;
}
function packSubagents(lane) {
    if (!subagentsShown())
        return { subs: [], rows: 0 };
    const subs = (lane.subagents || [])
        .map((sa) => ({ ...sa, s: Date.parse(sa.start), e: Date.parse(sa.end), row: 0 }))
        .filter((sa) => isFinite(sa.s) && isFinite(sa.e) && sa.e > sa.s)
        .sort((a, b) => a.s - b.s);
    const rowEnds = [];
    for (const sa of subs) {
        let r = rowEnds.findIndex((end) => sa.s >= end);
        if (r === -1) {
            rowEnds.push(sa.e);
            r = rowEnds.length - 1;
        }
        else
            rowEnds[r] = sa.e;
        sa.row = r;
    }
    return { subs, rows: rowEnds.length };
}
function laneFallback(lane) {
    const parts = [];
    if (lane.project)
        parts.push(lane.project);
    if (lane.agent)
        parts.push(lane.agent);
    parts.push("pid " + lane.pid);
    return parts.join(" · ");
}
function currentName(lane) {
    if (lane.name)
        return lane.name;
    const names = lane.names || [];
    if (names.length)
        return names[names.length - 1].label;
    const labels = lane.labels || [];
    if (labels.length)
        return labels[labels.length - 1].label;
    return laneFallback(lane);
}
function axisTicks(t0, t1, plotW) {
    const span = t1 - t0;
    const M = 60e3, Hr = 3600e3, D = 24 * Hr;
    const steps = [M, 2 * M, 5 * M, 10 * M, 15 * M, 30 * M, Hr, 2 * Hr, 3 * Hr, 6 * Hr, 12 * Hr, D, 2 * D, 7 * D];
    const target = Math.max(4, Math.min(24, Math.round((plotW || 600) / 150)));
    let step = steps[steps.length - 1];
    for (const s of steps) {
        if (span / s <= target) {
            step = s;
            break;
        }
    }
    const ticks = [];
    for (let t = Math.ceil(t0 / step) * step; t <= t1; t += step)
        ticks.push(t);
    return { ticks, step };
}
const MONO = 'ui-monospace, "SFMono-Regular", "JetBrains Mono", "Cascadia Code", Menlo, Consolas, monospace';
const SMOOTH_WINDOW_MS = 30 * 60 * 1000;
const CGEO = { LEFT: 34, RIGHT: 18, RIGHT_LIVE: 56, TOP: 18, BOTTOM: 30, HEIGHT: 340 };
let chartHover = null;
function niceIntStep(maxN) {
    if (maxN <= 10)
        return 1;
    if (maxN <= 20)
        return 2;
    if (maxN <= 50)
        return 5;
    return Math.ceil(maxN / 10);
}
function cssVar(name, fallback) {
    const v = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
    return v || fallback;
}
function makeConcurrencySeries(spans) {
    const prof = concurrencyProfile(spans.map((x) => [x.s, x.e]));
    const aligned = alignLiveTail(spans, Date.now(), isLiveWindow());
    const live = aligned.tail;
    const drawProf = live ? concurrencyProfile(aligned.intervals) : prof;
    const pts = drawProf.points;
    const cum = new Array(pts.length);
    if (pts.length) {
        cum[0] = 0;
        for (let k = 1; k < pts.length; k++)
            cum[k] = cum[k - 1] + pts[k - 1].n * (pts[k].t - pts[k - 1].t);
    }
    const firstT = pts.length ? pts[0].t : 0;
    const lastT = pts.length ? pts[pts.length - 1].t : 0;
    // largest index k with pts[k].t <= t (or -1 before the first breakpoint)
    function segAt(t) {
        if (!pts.length || t < pts[0].t)
            return -1;
        let lo = 0, hi = pts.length - 1;
        while (lo < hi) {
            const mid = (lo + hi + 1) >> 1;
            if (pts[mid].t <= t)
                lo = mid;
            else
                hi = mid - 1;
        }
        return lo;
    }
    function levelAt(t) {
        if (t >= lastT)
            return live ? live.n : 0;
        const k = segAt(t);
        return k < 0 ? 0 : pts[k].n;
    }
    function integralAt(t) {
        if (!pts.length || t <= firstT)
            return 0;
        if (t >= lastT)
            return cum[pts.length - 1];
        const k = segAt(t);
        return cum[k] + pts[k].n * (t - pts[k].t);
    }
    function windowedAvg(t, t0, t1) {
        let a = t - SMOOTH_WINDOW_MS / 2, b = t + SMOOTH_WINDOW_MS / 2;
        if (a < t0)
            a = t0;
        if (b > t1)
            b = t1;
        const w = b - a;
        return w > 0 ? (integralAt(b) - integralAt(a)) / w : 0;
    }
    return { prof, drawProf, pts, live, levelAt, windowedAvg };
}
// Segments of the step levels of upper and lower over the merged breakpoints; a null lower is zero.
function stepBand(upper, lower) {
    const times = [...new Set([...upper.pts, ...(lower ? lower.pts : [])].map((p) => p.t))].sort((x, y) => x - y);
    const stepLevel = (series, t) => {
        if (!series)
            return 0;
        const k = series.pts.findLastIndex((p) => p.t <= t);
        return k < 0 || k === series.pts.length - 1 ? 0 : series.pts[k].n;
    };
    const out = [];
    for (let i = 0; i + 1 < times.length; i++) {
        const hi = stepLevel(upper, times[i]), lo = stepLevel(lower, times[i]);
        if (hi > lo)
            out.push({ a: times[i], b: times[i + 1], hi, lo });
    }
    return out;
}
function workingHatch(ctx, color, ground) {
    const tile = document.createElement("canvas");
    const dpr = window.devicePixelRatio || 1;
    const size = 3.5;
    tile.width = tile.height = Math.max(1, Math.round(size * dpr));
    const t = tile.getContext("2d");
    t.scale(dpr, dpr);
    t.fillStyle = ground;
    t.fillRect(0, 0, size, size);
    t.strokeStyle = color;
    t.lineWidth = 1.4;
    t.beginPath();
    t.moveTo(0, size);
    t.lineTo(size, 0);
    t.stroke();
    const pattern = ctx.createPattern(tile, "repeat");
    pattern.setTransform(new DOMMatrix().scale(1 / dpr, 1 / dpr));
    return pattern;
}
function renderConcurrencyChart(data) {
    const canvas = el.canvas;
    el.empty.hidden = true;
    const lanes = renderableLanes(data.lanes);
    const workOn = workingEnabled();
    const aloft = makeConcurrencySeries(aloftFlightSpans(lanes));
    const working = makeConcurrencySeries(workingSpans(lanes));
    const prof = aloft.prof, drawProf = aloft.drawProf;
    const pts = aloft.pts, live = aloft.live;
    const C = {
        inst: cssVar("--c-working", "#3fb950"),
        smooth: cssVar("--accent", "#58a6ff"),
        avg: cssVar("--fg-muted", "#9da7b3"),
        grid: cssVar("--border-soft", "#21262d"),
        axis: cssVar("--border", "#2b3240"),
        text: cssVar("--fg-dim", "#6e7681"),
        bg: cssVar("--bg", "#0d1117"),
        elev: cssVar("--bg-elev", "#111720"),
        shadow: cssVar("--gutter-shadow", "#000000"),
    };
    const { t0, t1, dataT0 } = windowBounds(data, lanes);
    const span = t1 - t0;
    const rightPad = isLiveWindow() ? CGEO.RIGHT_LIVE : CGEO.RIGHT;
    const containerW = Math.max(620, el.wrap.clientWidth);
    const fitPlotW = Math.max(160, containerW - CGEO.LEFT - rightPad);
    const plotW = plotWidthFor(span, fitPlotW);
    const W = CGEO.LEFT + plotW + rightPad;
    const H = CGEO.HEIGHT;
    const plotTop = CGEO.TOP, plotBottom = H - CGEO.BOTTOM, plotH = plotBottom - plotTop;
    const yTop = Math.max(1, prof.maxN, drawProf.maxN);
    const X = (t) => CGEO.LEFT + ((t - t0) / span) * plotW;
    const Y = (n) => plotBottom - (n / yTop) * plotH;
    // Resizing the canvas clears it and resets the transform, so size it once per render, not per crosshair repaint.
    const dpr = window.devicePixelRatio || 1;
    canvas.style.width = W + "px";
    canvas.style.height = H + "px";
    canvas.width = Math.round(W * dpr);
    canvas.height = Math.round(H * dpr);
    const ctx = canvas.getContext("2d");
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    lastAloftW = W;
    const hatch = workOn ? workingHatch(ctx, C.inst, C.bg) : null;
    const smoothOn = smoothEnabled();
    const levelAt = aloft.levelAt;
    const windowedAvg = (t) => aloft.windowedAvg(t, t0, t1);
    // The lower average label hangs under its line so the two stay apart.
    function drawAvgLines(labelX, labelsOnly) {
        const avgRows = [{ v: prof.avgActive, tag: workOn ? "aloft" : "", dash: [6, 4], name: "Avg", unit: "×", fmt: (v) => v.toFixed(1) }];
        if (workOn)
            avgRows.push({ v: working.prof.avgActive, tag: "working", dash: [2, 3], name: "Avg", unit: "×", fmt: (v) => v.toFixed(1) });
        const avgLive = avgRows.filter((r) => r.v != null);
        avgLive.forEach((r, i) => { r.below = avgLive.length > 1 && r.v < avgLive[1 - i].v; });
        const rows = avgLive.slice();
        if (prof.maxN > 0)
            rows.push({ v: prof.maxN, tag: workOn ? "aloft" : "", dash: [6, 4], name: "Peak", unit: "", fmt: String });
        if (workOn && working.pts.length && working.prof.maxN > 0 && working.prof.maxN !== prof.maxN) {
            rows.push({ v: working.prof.maxN, tag: "working", dash: [2, 3], name: "Peak", unit: "", fmt: String });
        }
        for (const r of rows) {
            r.yy = labelsOnly ? Math.round(Y(r.v)) + 0.5 : Y(r.v);
            r.top = r.below ? r.yy + 3 : r.yy - 17;
        }
        const laid = rows;
        const placed = [];
        for (const r of laid.slice().sort((p, q) => p.top - q.top)) {
            for (const b of placed)
                if (r.top < b.top + 14 && b.top < r.top + 14)
                    r.top = b.top + 14;
            placed.push(r);
        }
        for (const r of laid) {
            ctx.save();
            if (!labelsOnly) {
                ctx.globalAlpha = ramp(sweepProgress(), 0.55, 1);
                ctx.setLineDash(r.dash);
                ctx.strokeStyle = C.avg;
                ctx.lineWidth = 1.5;
                ctx.beginPath();
                ctx.moveTo(CGEO.LEFT, r.yy);
                ctx.lineTo(CGEO.LEFT + plotW, r.yy);
                ctx.stroke();
            }
            ctx.fillStyle = C.avg;
            ctx.font = "11px " + MONO;
            ctx.textAlign = "left";
            ctx.textBaseline = "top";
            ctx.fillText(r.name + " " + r.fmt(r.v) + r.unit + (r.tag ? " " + r.tag : ""), labelX, r.top + 1);
            ctx.restore();
        }
    }
    let lastHoverT = null;
    function paint(hoverT) {
        lastHoverT = hoverT;
        ctx.clearRect(0, 0, W, H);
        if (!pts.length) {
            ctx.fillStyle = C.text;
            ctx.font = "12px " + MONO;
            ctx.textAlign = "center";
            ctx.textBaseline = "middle";
            ctx.fillText("No agent activity for this window.", visiblePlotCenter(el.wrap.scrollLeft, el.wrap.clientWidth, CGEO.LEFT, plotW), H / 2);
            return;
        }
        const reveal = sweepProgress();
        const revealX = reveal < 1 ? sweepX(W) : W;
        if (reveal < 1) {
            ctx.save();
            ctx.beginPath();
            ctx.rect(0, 0, revealX, H);
            ctx.clip();
        }
        const yStep = niceIntStep(yTop);
        ctx.font = "11px " + MONO;
        ctx.textAlign = "right";
        ctx.textBaseline = "middle";
        for (let n = 0; n <= yTop; n += yStep) {
            const yy = Math.round(Y(n)) + 0.5;
            ctx.strokeStyle = C.grid;
            ctx.lineWidth = 1;
            ctx.beginPath();
            ctx.moveTo(CGEO.LEFT, yy);
            ctx.lineTo(CGEO.LEFT + plotW, yy);
            ctx.stroke();
            ctx.fillStyle = C.text;
            ctx.fillText(String(n), CGEO.LEFT - 8, Y(n));
        }
        const { ticks, step } = axisTicks(t0, t1, plotW);
        const showDate = step >= 24 * 3600e3;
        ctx.textAlign = "center";
        ctx.textBaseline = "top";
        for (const t of ticks) {
            const xx = Math.round(X(t)) + 0.5;
            ctx.strokeStyle = C.grid;
            ctx.lineWidth = 1;
            ctx.beginPath();
            ctx.moveTo(xx, plotTop);
            ctx.lineTo(xx, plotBottom);
            ctx.stroke();
            const d = new Date(t);
            ctx.fillStyle = C.text;
            ctx.fillText(showDate
                ? d.toLocaleDateString([], { month: "2-digit", day: "2-digit" })
                : d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false }), X(t), plotBottom + 6);
        }
        ctx.strokeStyle = C.axis;
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(CGEO.LEFT + 0.5, plotTop);
        ctx.lineTo(CGEO.LEFT + 0.5, plotBottom);
        ctx.moveTo(CGEO.LEFT, plotBottom + 0.5);
        ctx.lineTo(CGEO.LEFT + plotW, plotBottom + 0.5);
        ctx.stroke();
        // continueSubpath joins with lineTo; a moveTo would orphan the fill's baseline and closePath would cut a diagonal.
        const stepPath = (continueSubpath) => {
            const x0 = X(pts[0].t), y0 = Y(pts[0].n);
            if (continueSubpath)
                ctx.lineTo(x0, y0);
            else
                ctx.moveTo(x0, y0);
            for (let k = 1; k < pts.length; k++) {
                const xx = X(pts[k].t);
                ctx.lineTo(xx, Y(pts[k - 1].n));
                if (live && k === pts.length - 1)
                    break;
                ctx.lineTo(xx, Y(pts[k].n));
            }
        };
        ctx.beginPath();
        ctx.moveTo(X(pts[0].t), Y(0));
        stepPath(true);
        ctx.lineTo(X(pts[pts.length - 1].t), Y(0));
        ctx.closePath();
        if (workOn) {
            ctx.fillStyle = hatch;
            ctx.beginPath();
            for (const seg of stepBand(aloft, working))
                ctx.rect(X(seg.a), Y(seg.hi), X(seg.b) - X(seg.a), Y(seg.lo) - Y(seg.hi));
            ctx.fill();
            ctx.globalAlpha = 0.12;
            ctx.fillStyle = C.inst;
            ctx.beginPath();
            for (const seg of stepBand(working, null))
                ctx.rect(X(seg.a), Y(seg.hi), X(seg.b) - X(seg.a), Y(0) - Y(seg.hi));
            ctx.fill();
            ctx.globalAlpha = 1;
        }
        else {
            ctx.globalAlpha = 0.12;
            ctx.fillStyle = C.inst;
            ctx.fill();
            ctx.globalAlpha = 1;
        }
        ctx.beginPath();
        stepPath();
        ctx.strokeStyle = C.inst;
        ctx.lineWidth = 1.4;
        ctx.lineJoin = "round";
        ctx.stroke();
        if (workOn && working.pts.length) {
            ctx.beginPath();
            const wp = working.pts;
            ctx.moveTo(X(wp[0].t), Y(wp[0].n));
            for (let k = 1; k < wp.length; k++) {
                ctx.lineTo(X(wp[k].t), Y(wp[k - 1].n));
                if (working.live && k === wp.length - 1)
                    break;
                ctx.lineTo(X(wp[k].t), Y(wp[k].n));
            }
            ctx.strokeStyle = C.inst;
            ctx.lineWidth = 1.4;
            ctx.stroke();
        }
        if (live) {
            const lx = X(live.t), ly = Y(live.n);
            ctx.beginPath();
            ctx.arc(lx, ly, 4, 0, 2 * Math.PI);
            ctx.fillStyle = C.inst;
            ctx.fill();
            ctx.strokeStyle = C.bg;
            ctx.lineWidth = 1.5;
            ctx.stroke();
            const labelX = CGEO.LEFT + plotW + 8;
            const labelY = Math.min(Math.max(ly, plotTop + 10), plotBottom - 22);
            ctx.textAlign = "left";
            ctx.textBaseline = "alphabetic";
            ctx.fillStyle = C.inst;
            ctx.font = "700 13px " + MONO;
            ctx.fillText(String(live.n), labelX, labelY);
            ctx.globalAlpha = 0.75;
            ctx.font = "9px " + MONO;
            ctx.fillText(live.n === 1 ? "agent" : "agents", labelX, labelY + 10);
            ctx.fillText("aloft", labelX, labelY + 19);
            ctx.globalAlpha = 1;
        }
        if (smoothOn) {
            const pxMax = Math.min(plotW, Math.ceil(revealX - CGEO.LEFT));
            ctx.beginPath();
            for (let px = 0; px <= pxMax; px++) {
                const t = t0 + (px / plotW) * span;
                const yy = Y(windowedAvg(t)), xx = CGEO.LEFT + px;
                if (px === 0)
                    ctx.moveTo(xx, yy);
                else
                    ctx.lineTo(xx, yy);
            }
            ctx.strokeStyle = C.smooth;
            ctx.lineWidth = 2;
            ctx.lineJoin = "round";
            ctx.stroke();
        }
        drawAvgLines(CGEO.LEFT + 6, false);
        if (reveal < 1) {
            ctx.restore();
            ctx.globalAlpha = 1 - ramp(reveal, 0.8, 1);
            ctx.strokeStyle = C.inst;
            ctx.lineWidth = 1;
            ctx.beginPath();
            ctx.moveTo(Math.round(revealX) + 0.5, plotTop);
            ctx.lineTo(Math.round(revealX) + 0.5, plotBottom);
            ctx.stroke();
            ctx.globalAlpha = 1;
        }
        if (hoverT != null && hoverT >= t0 && hoverT <= t1) {
            const hx = Math.round(X(hoverT)) + 0.5;
            ctx.save();
            ctx.strokeStyle = C.text;
            ctx.lineWidth = 1;
            ctx.setLineDash([3, 3]);
            ctx.beginPath();
            ctx.moveTo(hx, plotTop);
            ctx.lineTo(hx, plotBottom);
            ctx.stroke();
            ctx.restore();
            ctx.fillStyle = C.inst;
            ctx.beginPath();
            ctx.arc(X(hoverT), Y(levelAt(hoverT)), 3, 0, 2 * Math.PI);
            ctx.fill();
            if (workOn) {
                ctx.beginPath();
                ctx.arc(X(hoverT), Y(working.levelAt(hoverT)), 3, 0, 2 * Math.PI);
                ctx.fill();
            }
            if (smoothOn) {
                ctx.fillStyle = C.smooth;
                ctx.beginPath();
                ctx.arc(X(hoverT), Y(windowedAvg(hoverT)), 3, 0, 2 * Math.PI);
                ctx.fill();
            }
        }
        // The frozen y-axis is repainted over the plot at the scroll offset, so it must be drawn last.
        const dx = Math.max(0, el.wrap.scrollLeft);
        if (dx > 0) {
            const axisX = dx + CGEO.LEFT;
            ctx.save();
            ctx.fillStyle = C.elev;
            ctx.fillRect(dx, 0, CGEO.LEFT, H);
            const grad = ctx.createLinearGradient(axisX, 0, axisX + 10, 0);
            grad.addColorStop(0, C.shadow);
            grad.addColorStop(1, "transparent");
            ctx.globalAlpha = 0.45;
            ctx.fillStyle = grad;
            ctx.fillRect(axisX, 0, 10, H);
            ctx.globalAlpha = 1;
            ctx.font = "11px " + MONO;
            ctx.textAlign = "right";
            ctx.textBaseline = "middle";
            ctx.fillStyle = C.text;
            for (let n = 0; n <= yTop; n += niceIntStep(yTop))
                ctx.fillText(String(n), axisX - 8, Y(n));
            ctx.strokeStyle = C.axis;
            ctx.lineWidth = 1;
            ctx.beginPath();
            ctx.moveTo(axisX + 0.5, plotTop);
            ctx.lineTo(axisX + 0.5, plotBottom);
            ctx.stroke();
            drawAvgLines(axisX + 6, true);
            ctx.restore();
        }
    }
    paint(null);
    chartHover = {
        paint, t0, t1, span, plotW, plotLeft: CGEO.LEFT, prof, levelAt, windowedAvg, smoothOn,
        working, workingLevelAt: working.levelAt,
        repaint: () => paint(lastHoverT),
    };
    anchorWindowScroll(X, dataT0);
}
let aloftFreezeRaf = 0;
function scheduleAloftFreeze() {
    if (aloftFreezeRaf || !chartHover)
        return;
    aloftFreezeRaf = requestAnimationFrame(() => {
        aloftFreezeRaf = 0;
        if (chartHover && !sweeping())
            chartHover.repaint();
    });
}
function repaintAloft() { if (chartHover)
    chartHover.paint(null); }
function concurrencyTipHTML(h, t) {
    const n = h.levelAt(t);
    const w = h.workingLevelAt(t);
    let html = `<div class="t-status" style="color:var(--c-working)">${n} agent${n === 1 ? "" : "s"} aloft</div>`
        + `<div class="t-row">${w} working</div>`
        + `<div class="t-row">${fmtClock(new Date(t).toISOString())}</div>`;
    if (h.smoothOn)
        html += `<div class="t-row" style="color:var(--accent)">30-min avg ${h.windowedAvg(t).toFixed(1)}</div>`;
    return html;
}
let lastProjectKeys = null;
function projectRowKey(entry) {
    return [entry.project].concat(entry.parts.map((p) => p.label)).join("");
}
function sameProjectRows(keys) {
    if (!lastProjectKeys || lastProjectKeys.length !== keys.length)
        return false;
    if (el.projects.children.length !== keys.length)
        return false;
    return keys.every((k, i) => lastProjectKeys[i] === k);
}
let waitingKey = "";
let waitingSummary = null;
let waitingProjects = new Map();
let waitingOpen = new Set();
function renderWaitingOn() {
    const rows = rankWaitCategories(waitingSummary);
    if (!rows.length) {
        el.waitingOn.hidden = false;
        el.waitingOn.innerHTML = `<div class="projects-empty">No tool waits for this window.</div>`;
        return;
    }
    el.waitingOn.hidden = false;
    const total = toplineToolMs != null ? toplineToolMs
        : waitingSummary && waitingSummary.total_ms > 0 ? waitingSummary.total_ms : rows.reduce((sum, row) => sum + row.ms, 0);
    let html = `<div class="wait-total">Agents spent <b>${escapeHTML(humanDurationMs(total))}</b> waiting on tools</div>`;
    rows.forEach((row, i) => {
        const open = waitingOpen.has(row.category);
        html += `<div class="wait-row"><button type="button" class="wait-head" data-wait="${i}" aria-expanded="${open}">`
            + `<span class="wait-name">${escapeHTML(row.category)}</span>`
            + `<span class="wait-track"><span class="wait-fill" style="width:${row.pct.toFixed(1)}%"></span></span>`
            + `<span class="wait-hours">${humanDurationMs(row.ms)}</span>`
            + `<span class="wait-runs">${row.runs}\u00d7</span></button>`;
        if (open) {
            html += `<div class="wait-longest">` + row.longest.slice(0, 5).map((run) => {
                const project = waitingProjects.get(run.session) || "";
                return `<div class="wait-run"><code title="${escapeHTML(run.command || "")}">${escapeHTML(truncateText(run.command || "", 160))}</code>`
                    + (project ? `<span>${escapeHTML(project)}</span>` : "")
                    + `<span>${humanDurationMs(run.ms)}</span></div>`;
            }).join("") + `</div>`;
        }
        html += `</div>`;
    });
    el.waitingOn.innerHTML = html;
    el.waitingOn.querySelectorAll(".wait-head").forEach((button) => {
        button.addEventListener("click", () => {
            const category = rows[Number(button.dataset.wait)].category;
            if (waitingOpen.has(category))
                waitingOpen.delete(category);
            else
                waitingOpen.add(category);
            renderWaitingOn();
        });
    });
}
function refreshWaitingOn(data) {
    const t0 = data && data.t0, t1 = data && data.window_end;
    if (!(Number.isFinite(t0) && Number.isFinite(t1) && t1 > t0))
        return;
    waitingProjects = new Map((data.lanes || []).map((lane) => [lane.session_id, lane.project || ""]));
    const key = t0 + ":" + t1 + ":" + Math.floor(Date.now() / 30000);
    if (key === waitingKey)
        return;
    waitingKey = key;
    fetch("/api/waits?start=" + t0 + "&end=" + t1, { cache: "no-store" })
        .then((res) => (res.ok ? res.json() : null))
        .then((summary) => {
        if (waitingKey !== key)
            return;
        waitingSummary = summary;
        renderWaitingOn();
    })
        .catch(() => {
        if (waitingKey !== key)
            return;
        waitingSummary = null;
        renderWaitingOn();
    });
}
function renderToolsChart(data) {
    el.empty.hidden = true;
    scaleGeo = null;
    refreshWaitingOn(data);
    renderWaitingOn();
}
function renderProjectsChart(data) {
    const rows = projectHoursMs(renderableLanes(data.lanes));
    el.empty.hidden = true;
    scaleGeo = null;
    if (!rows.length) {
        lastProjectKeys = null;
        el.projects.innerHTML = `<div class="projects-empty">No agent work for this window.</div>`;
        return;
    }
    const maxMs = rows[0].ms || 0;
    const widthPct = (ms) => (maxMs > 0 ? (ms / maxMs) * 100 : 0).toFixed(2) + "%";
    const keys = rows.map(projectRowKey);
    if (sameProjectRows(keys)) {
        rows.forEach((entry, i) => {
            const row = el.projects.children[i];
            row._entry = entry; // hover listeners read this and seg._part, so keep both current
            const segs = row.querySelectorAll(".proj-seg");
            entry.parts.forEach((part, j) => {
                segs[j]._part = part;
                segs[j].style.width = widthPct(part.ms);
            });
            row.querySelector(".proj-hours").textContent = humanDurationCoarseMs(entry.ms);
            row.querySelector(".proj-cost").textContent = entry.costUsd == null ? "—" : fmtUSD(entry.costUsd);
        });
        return;
    }
    el.projects.innerHTML = "";
    rows.forEach((entry, i) => {
        const row = document.createElement("div");
        row.className = "proj-row";
        row.style.setProperty("--row-i", String(i));
        row.innerHTML =
            `<span class="proj-name">${escapeHTML(entry.project)}</span>`
                + `<span class="proj-track"></span>`
                + `<span class="proj-hours">${escapeHTML(humanDurationCoarseMs(entry.ms))}</span>`
                + `<span class="proj-cost">${entry.costUsd == null ? "—" : escapeHTML(fmtUSD(entry.costUsd))}</span>`;
        const track = row.querySelector(".proj-track");
        entry.parts.forEach((part, j) => {
            const seg = document.createElement("span");
            seg.className = "proj-seg";
            seg.style.width = widthPct(part.ms);
            seg.style.setProperty("--seg-i", String(j));
            seg._part = part;
            seg.addEventListener("mousemove", (ev) => {
                ev.stopPropagation();
                showTip(projectSegTipHTML(row._entry, seg._part), ev);
            });
            seg.addEventListener("mouseleave", hideTip);
            seg.addEventListener("click", (ev) => {
                const lane = laneBySessionId(seg._part && seg._part.sessionId);
                if (!lane)
                    return;
                ev.stopPropagation();
                pinPopout(sessionPopoutHTML(lane), ev);
            });
            track.appendChild(seg);
        });
        row._entry = entry;
        row.addEventListener("mousemove", (ev) => showTip(projectTipHTML(row._entry), ev));
        row.addEventListener("mouseleave", hideTip);
        el.projects.appendChild(row);
    });
    lastProjectKeys = keys;
}
function laneBySessionId(id) {
    if (!id || !lastData)
        return null;
    return (lastData.lanes || []).find((lane) => rawSessionId(lane) === id) || null;
}
const PROJECT_TIP_SESSIONS = 4;
function projectTipHTML(entry) {
    const n = entry.sessions || 0;
    const cells = [["agent time", humanDurationCoarseMs(entry.ms)], ["sessions", String(n)]];
    if (entry.costUsd != null)
        cells.push(["cost", fmtUSD(entry.costUsd)]);
    const byLength = entry.parts.slice().sort((a, b) => b.ms - a.ms);
    const shown = byLength.slice(0, PROJECT_TIP_SESSIONS);
    const rest = byLength.slice(PROJECT_TIP_SESSIONS);
    let list = "";
    for (const part of shown) {
        const sum = part.sessionId ? lastSummaries[part.sessionId] : null;
        list += `<div class="t-histrow"><span>${escapeHTML(humanDurationCoarseMs(part.ms))}</span> `
            + `${escapeHTML(part.label)}</div>`;
        if (sum && sum.description) {
            list += `<div class="t-subdesc">${escapeHTML(sum.description)}</div>`;
        }
    }
    if (rest.length) {
        const restMs = rest.reduce((a, p) => a + p.ms, 0);
        list += `<div class="t-histrow dim"><span>${escapeHTML(humanDurationCoarseMs(restMs))}</span> `
            + `+${rest.length} more session${rest.length === 1 ? "" : "s"}</div>`;
    }
    return `<div class="t-status" style="color:var(--c-working)">${escapeHTML(entry.project)}</div>`
        + `<div class="t-row">${humanDurationMs(entry.ms)} of agent time</div>`
        + railHTML(cells)
        + (list ? `<div class="t-hist">sessions</div>` + list : "");
}
function projectSegTipHTML(entry, part) {
    const sum = part.sessionId ? lastSummaries[part.sessionId] : null;
    const tokens = switchboardTokenTotals(sum) || tokenTotals(sum && sum.tokens);
    const cells = [["agent time", humanDurationCoarseMs(part.ms)]];
    if (part.costUsd != null)
        cells.push(["cost", fmtUSD(part.costUsd)]);
    if (tokens)
        cells.push(["tokens out", fmtTokens(tokens.output)]);
    return `<div class="t-name">${escapeHTML((sum && sum.name) || part.label)}</div>`
        + `<div class="t-headline"><span class="t-dur">${humanDurationMs(part.ms)}</span>`
        + `<span class="t-span">${escapeHTML(entry.project)} · ${humanDurationCoarseMs(entry.ms)} total</span></div>`
        + (sum && sum.description ? `<div class="t-desc">${escapeHTML(sum.description)}</div>` : "")
        + railHTML(cells)
        + (laneBySessionId(part.sessionId)
            ? `<div class="t-more">${escapeHTML(summaryHintText(sum))}</div>` : "");
}
function formulaTipHTML({ title, def, terms, result, note, color } = {}) {
    let html = "";
    if (title)
        html += `<div class="t-title"${color ? ` style="color:${color}"` : ""}>${escapeHTML(title)}</div>`;
    if (def)
        html += `<div class="t-def">${escapeHTML(def)}</div>`;
    const hasResult = result != null && result !== "";
    const res = hasResult && typeof result === "object" ? result : { name: title, value: result };
    if (Array.isArray(terms) && terms.length && hasResult) {
        html += formulaRowsHTML(terms, { name: String(res.name || "").toLowerCase(), value: String(res.value) });
    }
    else if (hasResult) {
        html += `<div class="t-result">${escapeHTML(String(res.value))}</div>`;
    }
    if (note)
        html += `<div class="t-fnote">${escapeHTML(note)}</div>`;
    return html;
}
function operatorTipHTML(op) {
    const pct = op.freeFrac == null ? "—" : Math.round(op.freeFrac * 100) + "%";
    return formulaTipHTML({
        title: "Operator free time",
        def: "Time you had free while agents ran",
        terms: [
            { name: "running", value: humanDurationMs(op.runningMs) },
            { name: "occupied", value: humanDurationMs(op.occupiedMs), op: "−" },
        ],
        result: { name: `free · ${pct}`, value: humanDurationMs(op.freeMs) },
        note: `${op.switches} context switch${op.switches === 1 ? "" : "es"}${op.switches ? ` (${switchReasonsLabel(op.switchReasons)})` : ""}. Attending needs activity within ${humanDurationMs(OP.awayAfterMs)}; an untouched focused window reads as you having walked away.`,
        color: OP_FREE_COLOR,
    });
}
function tipHead(statusHTML, color, clockHTML, durMs, body) {
    return `<div class="t-head">`
        + `<span class="t-status"${color ? ` style="color:${color}"` : ""}>${statusHTML}</span>`
        + `<span class="t-dur">${humanDurationMs(durMs)}</span>`
        + `</div>`
        + (body || "")
        + `<div class="t-clock">${clockHTML}</div>`;
}
function intervalTaskHTML(lane, startMs, endMs) {
    const segs = nameSegments(lane);
    const mid = (startMs + endMs) / 2;
    const seg = segs.find((s) => mid >= s.start && mid < s.end) || segs[segs.length - 1];
    const label = seg && seg.label ? seg.label.trim() : "";
    return label ? `<div class="t-task">${escapeHTML(label)}</div>` : "";
}
function readerRowsHTML(list) {
    return (list || []).map((r) => `<div class="t-row">${escapeHTML(r.label)}`
        + ` <span class="dim">w${r.window} · ${humanDurationMs(r.ms)}</span></div>`).join("");
}
function readerTipHTML(lane, s, e) {
    return tipHead("Reading", null, `${fmtClock(new Date(s).toISOString())} – ${fmtClock(new Date(e).toISOString())}`, e - s, readerRowsHTML(readersDuring(lastData && lastData.readers, s, e, lane.session_id)));
}
function opSegTipHTML(kind, s, e) {
    const free = kind === "free";
    return tipHead(free ? "Free" : "Occupied", free ? OP_FREE_COLOR : "#e5534b", `${fmtClock(new Date(s).toISOString())} – ${fmtClock(new Date(e).toISOString())}`, e - s)
        + `<div class="t-fnote">${free
            ? "Agents were running but you weren't attending one or recovering from a switch."
            : `You were attending an agent window, or within ${humanDurationMs(OP.switchRecoveryMs)} of a context switch, while agents ran.`}</div>`;
}
function memoryRowsHTML(mem) {
    if (!mem)
        return "";
    const tree = mem.peakTreeBytes != null ? mem.peakTreeBytes : mem.peakAgentBytes;
    if (tree == null)
        return "";
    let html = `<div class="t-row">Memory <b>${fmtBytes(tree)}</b> peak`
        + (mem.avgTreeBytes != null ? ` <span class="dim">${fmtBytes(mem.avgTreeBytes)} avg</span>` : "")
        + `</div>`;
    if (mem.peakSpawnedBytes != null && mem.peakAgentBytes != null) {
        html += `<div class="t-row"><span class="dim">Agent</span> ${fmtBytes(mem.peakAgentBytes)}`
            + ` · <span class="dim">spawned</span> ${fmtBytes(mem.peakSpawnedBytes)}</div>`;
    }
    return html;
}
function pressureRowHTML(p) {
    if (!p || p.totalStallUs == null || p.totalStallUs <= 0)
        return "";
    // stallFraction can exceed 1 on a short interval, so cap it for display.
    const pct = p.stallFraction != null
        ? ` <span class="dim">${(Math.min(1, p.stallFraction) * 100).toFixed(1)}% of the interval</span>`
        : "";
    const head = p.minAvailBytes != null ? ` <span class="dim">· ${fmtBytes(p.minAvailBytes)} free at worst</span>` : "";
    return `<div class="t-row">Machine stalled <b>${humanDurationMs(p.totalStallUs / 1000)}</b>${pct}${head}</div>`;
}
function intervalTipHTML(lane, iv, piece) {
    const startMs = piece ? piece.s : Date.parse(iv.start);
    const endMs = piece ? piece.e : Date.parse(iv.end);
    const durMs = endMs - startMs;
    const sub = iv.subagents || 0;
    const away = !!(piece && piece.away);
    const note = iv.status === "delegating" ? " (drawn faded)"
        : iv.status === "dormant" ? " (waiting on subagent)"
            : away ? " (you were away)" : "";
    const suspendedOver = iv.status === "suspended" && iv.underlying;
    const heading = suspendedOver ? `${statusLabel(iv.underlying)} · suspended` : `${statusLabel(iv.status)}${note}`;
    return tipHead(heading, statusColor(shownStatus(iv)), `${fmtClock(new Date(startMs).toISOString())} – ${fmtClock(new Date(endMs).toISOString())}`, durMs, intervalTaskHTML(lane, startMs, endMs))
        + (sub > 0 ? `<div class="t-sub">${sub} subagent${sub === 1 ? "" : "s"} at start</div>` : "")
        + (away ? `<div class="t-hint">Parked while you were away — not counted as idle clock time</div>` : "")
        + memoryRowsHTML(memoryWindow(lane, lastMemory, startMs, endMs))
        + pressureRowHTML(pressureWindow(lastMemory, startMs, endMs));
}
function subagentTipHTML(sa) {
    const durMs = sa.e - sa.s;
    return `<div class="t-status" style="color:${SUBAGENT_COLOR}">${escapeHTML(sa.agent_type || "subagent")}</div>`
        + (sa.description ? `<div class="t-desc">${escapeHTML(sa.description)}</div>` : "")
        + (sa.workflow_name ? `<div class="t-row">${escapeHTML(sa.workflow_name)}${sa.workflow_phase ? " · " + escapeHTML(sa.workflow_phase) : ""}</div>` : "")
        + `<div class="t-row">${fmtClock(sa.start)} – ${fmtClock(sa.end)} · ${humanDurationMs(durMs)}</div>`
        + canonicalAgentStateHTML(sa)
        + subagentWaitSummaryHTML(sa)
        + (sa.suspect ? `<div class="t-suspect">Phantom span — not counted as work<div class="t-suspect-why">${escapeHTML(sa.suspect_reason || "")}</div></div>` : "")
        + `<div class="t-hint">Click to pin</div>`;
}
function canonicalAgentStateHTML(sa, rowClass = "t-row", hintClass = "t-hint") {
    if (!sa || !sa.canonical_agent)
        return "";
    const state = [sa.runtime || "unknown", sa.attention_state && sa.attention_state !== "none" ? sa.attention_state.replace("_", " ") : "", sa.lifecycle || "unknown"]
        .filter(Boolean).join(" · ");
    const identity = [sa.role, sa.depth > 1 ? `depth ${sa.depth}` : ""].filter(Boolean).join(" · ");
    return `<div class="${rowClass}">${escapeHTML(state)}</div>`
        + (identity ? `<div class="${hintClass}">${escapeHTML(identity)}</div>` : "");
}
function subagentWaitSummaryHTML(sa, rowClass = "t-sub t-sub-wait") {
    const waits = (sa && sa.attention || []).filter((wait) => !wait.suspect);
    if (!waits.length)
        return "";
    const totals = new Map();
    for (const wait of waits) {
        const start = Date.parse(wait.start), end = Date.parse(wait.end);
        if (!(isFinite(start) && isFinite(end) && end > start))
            continue;
        totals.set(wait.reason, (totals.get(wait.reason) || 0) + end - start);
    }
    if (!totals.size)
        return "";
    const text = [...totals].map(([reason, ms]) => `${String(reason || "attention").replace("_", " ")} ${humanDurationMs(ms)}`).join(" · ");
    return `<div class="${rowClass}">${escapeHTML(text)}</div>`;
}
function toolWaitTipHTML(who, startMs, endMs, calls) {
    const shown = callsOverlappingMs(calls, startMs, endMs, 3);
    const detail = shown.map((call) => {
        const lines = [];
        if (call.category)
            lines.push(`<div class="t-desc"><b>${escapeHTML(call.category)}</b></div>`);
        if (call.command)
            lines.push(`<div class="t-cmd">${escapeHTML(truncateText(call.command, 160))}</div>`);
        if (call.description)
            lines.push(`<div class="t-row">${escapeHTML(truncateText(call.description, 160))}</div>`);
        return lines.join("");
    }).join("");
    return `<div class="t-status" style="color:${statusColor("working")}">Waiting on a tool</div>`
        + `<div class="t-desc">${escapeHTML(who)}</div>`
        + detail
        + `<div class="t-row">${fmtClock(startMs)} – ${fmtClock(endMs)} · ${humanDurationMs(endMs - startMs)}</div>`
        + `<div class="t-hint">Not counted as work</div>`;
}
function subagentAttentionTipHTML(sa, wait) {
    const start = Date.parse(wait.start), end = Date.parse(wait.end);
    const reason = wait.reason === "user_input" ? "User input needed" : "Approval needed";
    return `<div class="t-status" style="color:${statusColor("permission")}">${reason}</div>`
        + `<div class="t-desc">${escapeHTML(sa.agent_type || "subagent")}</div>`
        + `<div class="t-row">${fmtClock(wait.start)} – ${fmtClock(wait.end)} · ${humanDurationMs(end - start)}</div>`
        + `<div class="t-hint">Click to pin the child thread record</div>`;
}
function suspectTipHTML(lane) {
    const tail = suspectTailMs(lane);
    const durMs = tail ? tail[1] - tail[0] : 0;
    return `<div class="t-head"><span class="t-status t-status-suspect">Unverified stretch</span>`
        + `<span class="t-dur">${humanDurationMs(durMs)}</span></div>`
        + `<div class="t-suspect-why">${escapeHTML(lane.suspect_reason || "No session end was ever observed")}</div>`
        + `<div class="t-row">Last evidence ${fmtClock(lane.suspect_since)}</div>`
        + `<div class="t-hint">Drawn, but excluded from every total</div>`;
}
function subagentPopoutHTML(sa) {
    const durMs = sa.e - sa.s;
    return `<div class="po-head" style="color:${SUBAGENT_COLOR}">${escapeHTML(sa.agent_type || "subagent")}</div>`
        + (sa.description ? `<div class="po-desc">${escapeHTML(sa.description)}</div>` : "")
        + (sa.workflow_name ? `<div class="po-row">${escapeHTML(sa.workflow_name)}${sa.workflow_phase ? " · " + escapeHTML(sa.workflow_phase) : ""}</div>` : "")
        + `<div class="po-row">Duration <b>${humanDurationMs(durMs)}</b></div>`
        + `<div class="po-row">${fmtClock(sa.start)} – ${fmtClock(sa.end)}</div>`
        + canonicalAgentStateHTML(sa, "po-row", "po-row dim")
        + subagentWaitSummaryHTML(sa, "po-row")
        + (sa.canonical_agent && sa.parent_thread_id ? `<div class="po-row dim">Parent ${escapeHTML(sa.parent_thread_id)}</div>` : "")
        + (sa.tool_use_id ? `<div class="po-id">${escapeHTML(sa.tool_use_id)}</div>` : "");
}
function graphChildNoun(lane, members) {
    const noun = providerAdapter(laneProvider(lane))?.childNoun;
    return noun && members.every((m) => m.canonical_agent) ? noun + "s" : "subagents";
}
function subagentClusterTipHTML(cell, lane) {
    const n = cell.members.length;
    let total = 0;
    for (const m of cell.members)
        total += m.e - m.s;
    const noun = graphChildNoun(lane, cell.members);
    return `<div class="t-status" style="color:${SUBAGENT_COLOR}">${n} ${noun}</div>`
        + `<div class="t-row">${fmtClock(cell.s)} – ${fmtClock(cell.e)} · ${humanDurationMs(total)} total</div>`
        + `<div class="t-hint">Too thin to separate — click to list</div>`;
}
function subagentClusterPopoutHTML(cell, lane) {
    const n = cell.members.length, cap = 12;
    const rows = cell.members.slice(0, cap).map((m) => `<div class="po-row">${escapeHTML(m.agent_type || "subagent")} <b>${humanDurationMs(m.e - m.s)}</b> <span class="dim">${fmtClock(m.s)}</span></div>`).join("");
    const more = n > cap ? `<div class="po-row dim">+${n - cap} more</div>` : "";
    const noun = graphChildNoun(lane, cell.members);
    return `<div class="po-head" style="color:${SUBAGENT_COLOR}">${n} ${noun}</div>`
        + `<div class="po-desc">Merged — each too thin to draw separately at this scale</div>`
        + rows + more;
}
function railHTML(cells) {
    if (!cells.length)
        return "";
    return `<div class="t-rail">` + cells.slice(0, 3).map(([k, v]) => `<div class="t-cell"><span class="t-cell-v">${escapeHTML(v)}</span>`
        + `<span class="t-cell-k">${escapeHTML(k)}</span></div>`).join("") + `</div>`;
}
function nameSegTipHTML(lane, seg) {
    const sum = sessionSummary(lane);
    const durMs = seg.end - seg.start;
    const ineff = spanInefficiency(lane, seg.start, seg.end);
    const tokens = switchboardTokenTotals(sum) || tokenTotals(sum && sum.tokens);
    const laneCost = normalizedCost(lane);
    const cells = [];
    if (laneCost.apiEquivalentUsd != null)
        cells.push(["API eq.", fmtUSD(laneCost.apiEquivalentUsd)]);
    if (tokens)
        cells.push(["tokens out", fmtTokens(tokens.output)]);
    if (ineff != null)
        cells.push(["idle", Math.round(ineff * 100) + "%"]);
    return `<div class="t-name">${escapeHTML(seg.label || "(unnamed)")}`
        + (seg.kind === "lead" ? `<span class="t-note">pre-/name</span>` : "")
        + `</div>`
        + `<div class="t-headline"><span class="t-dur">${humanDurationMs(durMs)}</span>`
        + `<span class="t-span">${fmtClock(seg.start)} → ${fmtClock(seg.end)}</span></div>`
        + (sum && sum.description ? `<div class="t-desc">${escapeHTML(sum.description)}</div>` : "")
        + railHTML(cells)
        + (lane.suspect ? `<div class="t-suspect">Unverified stretch — excluded from every total</div>` : "")
        + `<div class="t-more">${escapeHTML(summaryHintText(sum))}</div>`;
}
function figGridHTML(figs) {
    if (!figs.length)
        return "";
    return `<div class="po-figs">` + figs.map(([k, v]) => {
        const sub = k.startsWith("· ");
        return `<div class="po-fig-k${sub ? " sub" : ""}">${escapeHTML(sub ? k.slice(2) : k)}</div>`
            + `<div class="po-fig-v${sub ? " sub" : ""}">${v}</div>`;
    }).join("") + `</div>`;
}
const poSection = (label) => `<div class="po-sec">${escapeHTML(label)}</div>`;
function sessionPopoutHTML(lane) {
    if (lastData && lastData.switchboard)
        return switchboardSessionPopoutHTML(lastData, lane, lastSummaries[lane.session_id]);
    const sum = sessionSummary(lane);
    const startMs = Date.parse(lane.start), endMs = Date.parse(lane.end);
    const tokens = (switchboardTokenTotals(sum) || tokenTotals(sum && sum.tokens));
    const mem = laneMemory(lane, lastMemory);
    const press = pressureWindow(lastMemory, startMs, endMs);
    const ineff = spanInefficiency(lane, startMs, endMs);
    const laneCost = normalizedCost(lane);
    const figs = [];
    if (laneCost.apiEquivalentUsd != null) {
        figs.push(["API equivalent", `<b>${fmtUSD(laneCost.apiEquivalentUsd)}</b> <span class="dim">${escapeHTML(costStatusText(laneCost))}</span>`]);
    }
    else if (laneCost.status === "unknown" && (tokens || lane.cost)) {
        figs.push(["API equivalent", `<b>—</b> <span class="dim">Unknown</span>`]);
    }
    if (laneCost.estimatedBilledUsd != null) {
        figs.push(["Estimated billed", `<b>${fmtUSD(laneCost.estimatedBilledUsd)}</b>`]);
    }
    else if (laneCost.status === "included") {
        figs.push(["Billing", `<b>Included</b> <span class="dim">no incremental dollar estimate</span>`]);
    }
    if (laneCost.vendorEstimatedUsd != null && laneCost.vendorEstimatedUsd !== laneCost.estimatedBilledUsd) {
        const note = laneCost.vendorScope
            ? ` <span class="dim">cumulative${laneCost.vendorStatus === "stale" ? " · stale" : ""}</span>`
            : "";
        figs.push(["Vendor estimate", `<b>${fmtUSD(laneCost.vendorEstimatedUsd)}</b>${note}`]);
    }
    if (laneCost.planCredits != null)
        figs.push(["Plan usage", `<b>${escapeHTML(fmtCredits(laneCost.planCredits))}</b>`]);
    if (laneCost.pricingSources.length)
        figs.push(["Pricing", `<span class="dim">${escapeHTML(costSourceText(laneCost))}</span>`]);
    if (laneCost.unpricedReasons.length)
        figs.push(["Estimate gap", `<span class="dim">${escapeHTML(laneCost.unpricedReasons.join(" · "))}</span>`]);
    if (ineff != null)
        figs.push(["Operator idle", `${Math.round(ineff * 100)}% <span class="dim">idle / waiting</span>`]);
    if (tokens) {
        figs.push(["Tokens", `<b>${fmtTokens(tokens.output)}</b> out · <b>${fmtTokens(tokens.billedInput)}</b> in`]);
        figs.push(["Cache", `${fmtTokens(tokens.cacheRead)} read · ${fmtTokens(tokens.cacheCreation)} written`]);
        figs.push(["Peak context", `${fmtTokens(tokens.peakContext)} <span class="dim">over ${tokens.responses} turn${tokens.responses === 1 ? "" : "s"}</span>`]);
        if (tokens.delegatedOutput > 0) {
            figs.push(["Delegated", `${fmtTokens(tokens.delegatedOutput)} out <span class="dim">over ${tokens.delegatedResponses} turn${tokens.delegatedResponses === 1 ? "" : "s"}</span>`]);
        }
        if (tokens.models.length > 1) {
            figs.push(["Models", tokens.models.map((m) => `${escapeHTML(m.label)} ${fmtTokens(m.output)}`).join(" · ")]);
        }
    }
    if (mem) {
        const tree = mem.peakTreeBytes != null ? mem.peakTreeBytes : mem.peakAgentBytes;
        if (tree != null) {
            figs.push(["Memory", `<b>${fmtBytes(tree)}</b> peak`
                    + (mem.avgTreeBytes != null ? ` <span class="dim">${fmtBytes(mem.avgTreeBytes)} avg</span>` : "")]);
        }
        if (mem.peakSpawnedBytes != null && mem.peakAgentBytes != null) {
            figs.push(["· Agent / spawned", `${fmtBytes(mem.peakAgentBytes)} · ${fmtBytes(mem.peakSpawnedBytes)}`]);
        }
    }
    if (press && press.totalStallUs != null && press.totalStallUs > 0) {
        const pct = press.stallFraction != null
            ? ` <span class="dim">${(Math.min(1, press.stallFraction) * 100).toFixed(1)}% of the session</span>` : "";
        figs.push(["Machine stalled", humanDurationMs(press.totalStallUs / 1000) + pct]);
    }
    const idBits = [];
    const dataProvider = laneProvider(lane);
    const billingProvider = billingProviderLabel(lane);
    if (billingProvider)
        idBits.push(billingProvider);
    if (lane.agent && lane.agent !== dataProvider)
        idBits.push(lane.agent);
    if (lane.billing_route)
        idBits.push(lane.billing_route.replaceAll("_", " "));
    if (lane.model)
        idBits.push(lane.model);
    if (lane.service_tier)
        idBits.push(lane.service_tier + " tier");
    if (lane.speed)
        idBits.push(lane.speed + " speed");
    if (lane.pid != null)
        idBits.push("pid " + lane.pid);
    const body = summaryBodyHTML(sum);
    return `<div class="po-head">${escapeHTML((sum && sum.name) || currentName(lane) || "(unnamed)")}</div>`
        + `<div class="po-headline"><span class="po-dur">${humanDurationMs(endMs - startMs)}</span>`
        + `<span class="po-span">${fmtClock(lane.start)} → ${fmtClock(lane.end)}</span></div>`
        + (sum && sum.description ? `<div class="po-desc">${escapeHTML(sum.description)}</div>` : "")
        + (lane.suspect
            ? `<div class="po-suspect">Unverified stretch to ${fmtClock(lane.end)} — drawn, but excluded from every total`
                + `<div class="po-suspect-why">${escapeHTML(lane.suspect_reason || "No session end was ever observed")}</div></div>`
            : "")
        + (body ? poSection(summaryTasks(sum).length ? "what it did" : "narrative") + body : "")
        + (figs.length ? poSection("figures") + figGridHTML(figs) : "")
        + poSection("identity")
        + `<div class="po-id">${escapeHTML(idBits.join(" · "))}</div>`
        + (lane.session_id ? `<div class="po-id">${escapeHTML(lane.session_id)}</div>` : "");
}
function gutterTipHTML(lane, name) {
    const sum = sessionSummary(lane);
    const startMs = Date.parse(lane.start), endMs = Date.parse(lane.end);
    const tokens = switchboardTokenTotals(sum) || tokenTotals(sum && sum.tokens);
    const laneCost = normalizedCost(lane);
    const cells = [];
    if (laneCost.apiEquivalentUsd != null)
        cells.push(["API eq.", fmtUSD(laneCost.apiEquivalentUsd)]);
    if (tokens)
        cells.push(["tokens out", fmtTokens(tokens.output)]);
    let html = `<div class="t-name">${escapeHTML(name)}</div>`
        + `<div class="t-headline"><span class="t-dur">${humanDurationMs(endMs - startMs)}</span>`
        + `<span class="t-span">${fmtClock(lane.start)} → ${fmtClock(lane.end)}</span></div>`
        + (sum && sum.description ? `<div class="t-desc">${escapeHTML(sum.description)}</div>` : "")
        + railHTML(cells);
    const readingMs = laneReadingMs(lane, lastData && lastData.readers);
    if (readingMs > 0)
        html += `<div class="t-row">Reading <b>${humanDurationMs(readingMs)}</b></div>`;
    if (lane.suspect) {
        html += `<div class="t-suspect">Unverified stretch to ${fmtClock(lane.end)}`
            + `<div class="t-suspect-why">${escapeHTML(lane.suspect_reason || "")}</div></div>`;
    }
    const segs = nameSegments(lane);
    if (segs.length > 1) {
        html += `<div class="t-hist">name spans</div>`;
        for (const seg of segs) {
            const text = escapeHTML(seg.label || "(unnamed)");
            const labelHTML = seg.kind === "lead" ? `<span class="lead">${text}</span>` : text;
            html += `<div class="t-histrow"><span>${fmtClock(seg.start)}</span> ${labelHTML}</div>`;
        }
    }
    return html;
}
function renderAttentionCard(summary, op) {
    const running = op && op.runningMs > 0;
    const switches = running && op.hasAttention
        ? `${op.switches} switch${op.switches === 1 ? "" : "es"} · ` : "";
    el.cardAttention.innerHTML = `
    <div class="card-label fs-head">
      <span class="fs-head-l">operator attention</span>
      <span class="fs-head-r">${running ? switches + humanDurationCoarseMs(op.runningMs) : ""}</span>
    </div>
    ${wallSplitHTML(op)}
    ${freeShapeHTML(op)}
    ${suspectNoteHTML(summary)}`;
    attachFormulaTips(el.cardAttention);
    layoutFreeBlocks(el.cardAttention);
    layoutSplitLabels(el.cardAttention);
}
function wallSplitHTML(op) {
    if (!op || !op.hasAttention || !(op.runningMs > 0)) {
        return `<div class="wall">`
            + `<div class="kv muted-note">No focus stream for this window, so this time can't be split</div></div>`;
    }
    const tip = (obj) => escapeHTML(formulaTipHTML(obj));
    const total = op.runningMs;
    const recovStr = humanDurationMs(OP.switchRecoveryMs);
    const parts = [
        { k: "Uninterrupted", ms: op.freeMs, c: "var(--c-working)",
            d: "Agents ran and you weren't at a window",
            w: "Says nothing about what you were doing instead, including sleeping. The plot below breaks it into stretches." },
        { k: "Prompting", ms: op.promptMs, c: "var(--accent)",
            d: "At an agent window: typing, reading, watching it work",
            w: op.readMs > 0 ? `Counted after any re-focusing. Reading ${humanDurationMs(op.readMs)}.` : "Counted after any re-focusing." },
        { k: "Re-focusing", ms: op.refocusMs, c: "var(--c-refocus)",
            d: "Time lost to context switches",
            w: `Each switch costs ${recovStr}, cut short if you submit sooner. ${switchReasonsLabel(op.switchReasons) || `${op.switches} switch${op.switches === 1 ? "" : "es"}`}; overlapping recoveries merge.` },
    ].filter((p) => p.ms > 0);
    const pctOf = (ms) => Math.round((ms / total) * 100);
    const width = (p) => ((p.ms / total) * 100).toFixed(3) + "%";
    const partTip = (p) => tip({
        title: p.k,
        def: p.d,
        terms: [
            { name: p.k.toLowerCase(), value: humanDurationMs(p.ms) },
            { name: "running", value: humanDurationMs(total), op: "÷" },
        ],
        result: { name: "share", value: `${pctOf(p.ms)}%` },
        note: p.w,
        color: p.c,
    });
    const segs = parts.map((p) => `<span class="sb-seg" style="width:${width(p)};background:${p.c}"></span>`).join("");
    const labels = parts.map((p) => `<span class="sb-lab has-tip" style="width:${width(p)}" data-tip="${partTip(p)}">`
        + `<span class="sb-sw" style="background:${p.c}"></span><span class="sb-k">${p.k}</span> <span class="sb-v">${humanDurationCoarseMs(p.ms)}</span>`
        + `</span>`).join("");
    const aria = "wall clock while agents ran: "
        + parts.map((p) => `${p.k} ${humanDurationCoarseMs(p.ms)}`).join(", ");
    return `<div class="wall">`
        + `<div class="split-bar" role="img" aria-label="${escapeHTML(aria)}">${segs}</div>`
        + `<div class="sb-labels">${labels}</div>`
        + `</div>`;
}
const FREE_BUCKET_MAX_BARS = 14;
const FREE_COMB_MIN_BLOCKS = 6;
const FREE_MIN_BAR_PCT = 0.9;
function freeShapeHTML(op) {
    const head = (right) => `<div class="kv-head fs-head"><span class="fs-head-l">uninterrupted stretches</span>`
        + `<span class="fs-head-r">${right}</span></div>`;
    if (!op || !op.hasAttention) {
        return `<div class="freeshape">${head("")}`
            + `<div class="kv muted-note">No focus stream for this window, so stretches can't be sized</div></div>`;
    }
    const s = freeBlockStats(op.free);
    if (!s.count) {
        return `<div class="freeshape">${head("")}`
            + `<div class="kv muted-note">No uninterrupted stretches: you were with the agents the whole time they ran</div></div>`;
    }
    const tip = (obj) => escapeHTML(formulaTipHTML(obj));
    // Widths use minute-rounded durations so bars that look equal are equal.
    const MINUTE_MS = 60e3;
    const drawMs = (ms) => Math.max(MINUTE_MS, Math.round(ms / MINUTE_MS) * MINUTE_MS);
    const pctOfTime = (ms) => (s.totalMs > 0 ? (drawMs(ms) / s.totalMs) * 100 : 0);
    const { buckets } = freeBucketStats(s.blocksMs);
    const pctOf = (frac) => (frac == null ? null : Math.round(frac * 100));
    const segs = [];
    let slackKey = null, slackMs = -1;
    for (const b of buckets) {
        if (!b.count)
            continue;
        const thinnest = pctOfTime(b.blocksMs[b.blocksMs.length - 1]);
        const fold = b.count > FREE_BUCKET_MAX_BARS
            || (b.count >= FREE_COMB_MIN_BLOCKS && thinnest < FREE_MIN_BAR_PCT);
        const first = segs.length === 0 ? "" : " bstart";
        if (fold) {
            if (b.ms > slackMs) {
                slackMs = b.ms;
                slackKey = b.key;
            }
            segs.push(`<span class="fb-b fb-${b.key} comb${first} has-tip"`
                + ` data-tip="${tip(bucketTip(b, s))}" data-bucket="${b.key}"`
                + ` data-share="${pctOfTime(b.ms).toFixed(4)}"></span>`);
            continue;
        }
        b.blocksMs.forEach((ms, i) => {
            const t = tip({
                title: `${humanDurationMs(ms)} · ${b.label}`,
                def: "One stretch of agents running without you at a window",
                result: humanDurationMs(ms),
                note: `Stretch ${i + 1} of ${b.count} in this bucket, ${s.count} in the day. ${b.note.charAt(0).toUpperCase() + b.note.slice(1)}.`,
                color: `var(--fb-${b.key})`,
            });
            segs.push(`<span class="fb-b fb-${b.key}${i === 0 ? first : ""} has-tip" data-tip="${t}"`
                + ` data-bucket="${b.key}" data-share="${pctOfTime(ms).toFixed(4)}"></span>`);
        });
    }
    if (slackKey) {
        const i = segs.findIndex((h) => h.includes(`data-bucket="${slackKey}"`));
        if (i >= 0)
            segs[i] = segs[i].replace(" data-share=", ' data-slack="1" data-share=');
    }
    const key = buckets.filter((b) => b.count).map((b) => {
        return `<span class="fbk has-tip" data-bucket="${b.key}" data-tip="${tip(bucketTip(b, s))}">`
            + `<span class="fbk-rule"></span>`
            + `<span class="fbk-lab"><span class="fbk-inner">`
            + `<span class="fbk-line"><span class="fbk-sw fb-${b.key}"></span>`
            + `<b>${pctOf(b.frac)}%</b><span class="fbk-w"> in</span>`
            + ` <span class="fbk-range">${b.label}</span></span>`
            + `<span class="fbk-sub">${humanDurationCoarseMs(b.ms)} · ${b.count}×</span>`
            + `</span></span></span>`;
    }).join("");
    const stat = (label, valHTML, tipObj) => `<span class="fs-foot-i has-tip" data-tip="${tip(tipObj)}">${valHTML}`
        + `<span class="fs-foot-k">${label}</span></span>`;
    const stats = stat("longest", `<b>${humanDurationCoarseMs(s.longestMs)}</b>`, {
        title: "Longest stretch",
        def: "The longest agents ran without needing you",
        result: humanDurationMs(s.longestMs),
    })
        + stat("median", `<b>${humanDurationCoarseMs(s.medianMs)}</b>`, {
            title: "Median stretch",
            def: "The typical stretch, by length",
            result: humanDurationMs(s.medianMs),
            note: `${s.count} stretches, mean ${humanDurationCoarseMs(s.meanMs)}. Median, so one long run doesn't hide many short gaps.`,
        });
    const aria = `uninterrupted stretches by length: `
        + buckets.map((b) => `${b.label} ${b.count ? pctOf(b.frac) + "%" : "none"}`).join(", ");
    return `<div class="freeshape">`
        + head(`<span class="fs-foot">${stats}</span>`)
        + `<div class="fb" role="img" aria-label="${escapeHTML(aria)}">`
        + `<div class="fb-bars">${segs.join("")}</div>`
        + `</div>`
        + `<div class="fb-key">${key}</div>`
        + `</div>`;
}
function bucketTip(b, s) {
    const pct = b.frac == null ? null : Math.round(b.frac * 100);
    const range = b.maxMs === Infinity ? `≥ ${humanDurationCoarseMs(b.minMs)}`
        : b.minMs === 0 ? `< ${humanDurationCoarseMs(b.maxMs)}`
            : `${humanDurationCoarseMs(b.minMs)} – ${humanDurationCoarseMs(b.maxMs)}`;
    return {
        title: `${b.label} · ${b.gloss}`,
        def: `Stretches of ${range}`,
        terms: b.count ? [
            { name: "in range", value: humanDurationCoarseMs(b.ms) },
            { name: "all stretches", value: humanDurationCoarseMs(s.totalMs), op: "÷" },
        ] : null,
        result: b.count ? { name: "share", value: `${pct}%` } : "none",
        note: (b.count ? `${b.count} stretch${b.count === 1 ? "" : "es"}. ` : "")
            + b.note.charAt(0).toUpperCase() + b.note.slice(1) + ".",
        color: `var(--fb-${b.key})`,
    };
}
function layoutSplitLabels(root) {
    const wall = (root || document).querySelector(".wall");
    if (!wall)
        return;
    wall.classList.remove("sb-row");
    const labels = [...wall.querySelectorAll(".sb-lab")];
    const fit = labels.map((lab) => ({ needPx: lab.scrollWidth, havePx: lab.clientWidth }));
    if (splitLabelMode(fit) === "row")
        wall.classList.add("sb-row");
}
function layoutFreeBlocks(root) {
    const bars = (root || document).querySelector(".fb-bars");
    if (!bars)
        return;
    const segs = [...bars.querySelectorAll(".fb-b")];
    if (!segs.length)
        return;
    const total = Math.floor(bars.clientWidth);
    if (total <= 0)
        return;
    const MIN_PX = 5;
    const shares = segs.map((el) => parseFloat(el.dataset.share) || 0);
    const sum = shares.reduce((a, b) => a + b, 0) || 1;
    const ideal = shares.map((v) => (v / sum) * total);
    // Round each bar independently so equal shares get equal widths; largest-remainder breaks ties by position.
    const px = ideal.map((v) => Math.max(MIN_PX, Math.round(v)));
    let used = px.reduce((a, b) => a + b, 0);
    const slack = segs.findIndex((el) => el.dataset.slack === "1");
    if (slack >= 0 && px[slack] + (total - used) >= MIN_PX) {
        px[slack] += total - used;
        used = total;
    }
    const byWidth = px.map((v, i) => i).sort((a, b) => px[b] - px[a]);
    for (let k = 0; used !== total && k < byWidth.length * 64; k++) {
        const i = byWidth[k % byWidth.length];
        if (used > total && px[i] > MIN_PX) {
            px[i]--;
            used--;
        }
        else if (used < total) {
            px[i]++;
            used++;
        }
    }
    const edges = [0];
    segs.forEach((el, i) => { el.style.width = px[i] + "px"; edges.push(edges[i] + px[i]); });
    const span = {};
    segs.forEach((el, i) => {
        const k = el.dataset.bucket;
        if (!k)
            return;
        if (!span[k])
            span[k] = [edges[i], edges[i + 1]];
        else
            span[k][1] = edges[i + 1];
    });
    const keys = [...(root || document).querySelectorAll(".fbk[data-bucket]")];
    const placed = [];
    for (const el of keys) {
        const s = span[el.dataset.bucket];
        if (!s) {
            el.hidden = true;
            continue;
        }
        el.hidden = false;
        const w = Math.max(2, s[1] - s[0] - 2);
        el.style.left = (s[0] + 1) + "px";
        el.style.width = w + "px";
        placed.push([el, s[0] + 1, w]);
    }
    layoutBracketLabels(placed);
}
const BRACKET_LABEL_SLOP = 8;
function layoutBracketLabels(placed) {
    const rowRight = [-Infinity, -Infinity];
    let twoRow = false;
    for (const [el, left, w] of placed) {
        const lab = el.querySelector(".fbk-inner");
        if (!lab)
            continue;
        el.classList.remove("tight", "nosub", "mini", "nodot", "hide", "row2");
        for (const step of ["tight", "nosub", "mini", "nodot"]) {
            if (lab.offsetWidth <= w + BRACKET_LABEL_SLOP)
                break;
            el.classList.add(step);
        }
        // .fbk-inner is inline-block, so offsetWidth is the text's width, not the bracket's.
        const half = lab.offsetWidth / 2;
        const mid = left + w / 2;
        const row = mid - half >= rowRight[0] + 6 ? 0 : mid - half >= rowRight[1] + 6 ? 1 : -1;
        if (row < 0) {
            el.classList.add("hide");
            continue;
        }
        if (row === 1) {
            el.classList.add("row2");
            twoRow = true;
        }
        rowRight[row] = mid + half;
    }
    const key = placed.length ? placed[0][0].parentElement : null;
    if (key)
        key.classList.toggle("two-row", twoRow);
}
function suspectNoteHTML(summary) {
    const lanes = summary.suspect_lanes || 0;
    if (lanes <= 0)
        return "";
    const dur = summary.suspect_duration || 0;
    return `<div class="kv muted-note suspect-note">`
        + `${lanes} lane${lanes === 1 ? "" : "s"} flagged as unverified — `
        + `${humanDuration(dur)} of synthesized time excluded from these figures`
        + `</div>`;
}
function gaugeBar(pct) {
    const p = pct == null ? 0 : Math.max(0, Math.min(100, pct));
    return `<div class="gauge"><div class="gauge-fill" style="width:${p}%"></div></div>`;
}
function pctColor(pct) {
    if (pct == null)
        return "var(--fg-muted)";
    return pct >= 80 ? "var(--c-permission)" : pct >= 50 ? "var(--c-idle)" : "var(--c-working)";
}
function costDetailTipHTML(cost, planCost) {
    const coverage = costCoveragePercent(cost);
    const row = (label, value) => `<div class="t-row"><span class="dim">${escapeHTML(label)}</span> ${escapeHTML(value)}</div>`;
    let html = formulaTipHTML({
        title: "API-equivalent cost",
        def: "Usage priced at public on-demand API rates",
        result: fmtUSD(cost.apiEquivalentUsd),
    });
    html += `<div class="t-hist">estimate details</div>`;
    html += row("Status", costStatusText(cost));
    html += row("Coverage", coverage == null ? "Unknown" : `${coverage}%`);
    html += row("Price source", costSourceText(cost));
    if (cost.estimatedBilledUsd != null) {
        html += row("Estimated billed", fmtUSD(cost.estimatedBilledUsd));
    }
    else if (cost.status === "included") {
        html += row("Billing route", "Included plan; no incremental dollar estimate");
    }
    else {
        html += row("Estimated billed", "Unavailable");
    }
    if (cost.vendorEstimatedUsd != null) {
        const suffix = cost.vendorStatus === "stale" ? " (stale)" : "";
        html += row("Vendor estimate", fmtUSD(cost.vendorEstimatedUsd) + suffix);
    }
    if (cost.planCredits != null)
        html += row("Plan usage", fmtCredits(cost.planCredits));
    if (planCost.apiEquivalentUsd != null)
        html += row("5h API equivalent", fmtUSD(planCost.apiEquivalentUsd));
    if (planCost.estimatedBilledUsd != null)
        html += row("5h estimated billed", fmtUSD(planCost.estimatedBilledUsd));
    if (planCost.vendorEstimatedUsd != null)
        html += row("5h vendor estimate", fmtUSD(planCost.vendorEstimatedUsd));
    if (planCost.planCredits != null)
        html += row("5h plan usage", fmtCredits(planCost.planCredits));
    for (const reason of cost.unpricedReasons)
        html += row("Unpriced", reason);
    html += `<div class="t-fnote">The asterisk marks a public API price, not necessarily what was billed. Subscriptions, negotiated rates, credits and incomplete coverage can make actual spend differ.</div>`;
    return html;
}
function officialPlanGaugeHTML(label, pct, bucket, plan, stacked) {
    const detail = [];
    if (bucket && bucket.resets_at)
        detail.push(resetCountdown(bucket.resets_at) + ".");
    const mtime = plan && plan.mtime ? Date.parse(plan.mtime) : NaN;
    if (Number.isFinite(mtime))
        detail.push(`Updated ${agoString(mtime)}.`);
    if (plan && plan.stale)
        detail.push("The cached utilization is stale.");
    const hover = escapeHTML(formulaTipHTML({
        title: `${label} plan usage`,
        def: "Official utilization from the plan-usage cache",
        result: fmtPct(pct),
        note: detail.join(" "),
    }));
    return `<div class="plan-gauge has-tip" data-tip="${hover}">
    <div class="gauge-head${stacked ? " week" : ""}">
      <span>${escapeHTML(label)}</span>
      <span class="gauge-figs"><b style="color:${pctColor(pct)}">${fmtPct(pct)}</b></span>
    </div>
    ${gaugeBar(pct)}
  </div>`;
}
function renderCostCard(data, plan) {
    el.cardCost.hidden = false;
    if (data.switchboard)
        return renderSwitchboardCostCard(data);
    const totals = data.totals || {};
    const pw = data.plan_window || null;
    const totalCost = normalizedCost(totals);
    const planCost = normalizedCost(pw);
    const fh = plan && plan.available ? plan.five_hour : null;
    const wk = plan && plan.available ? plan.seven_day : null;
    const fhPct = fh && Number.isFinite(fh.utilization) ? fh.utilization : null;
    const wkPct = wk && Number.isFinite(wk.utilization) ? wk.utilization : null;
    const apiEquivalent = totalCost.apiEquivalentUsd;
    const amountText = apiEquivalent == null ? "—" : fmtUSD(apiEquivalent);
    const estimateMark = apiEquivalent == null ? "" : `<sup class="cost-estimate-mark">*</sup>`;
    const coverage = costCoveragePercent(totalCost);
    const coverageText = coverage == null ? "—" : `${coverage}%`;
    const headlineTip = escapeHTML(costDetailTipHTML(totalCost, planCost));
    const gauges = [];
    const routeRows = routeCosts(data.lanes || []);
    const mismatches = billingMismatches(data.lanes || [], billingExpectations);
    const mismatchHTML = mismatches.length ? `<div class="billing-mismatch" role="alert">${mismatches.length} billing route mismatch${mismatches.length === 1 ? "" : "es"}: ${mismatches.map((item) => `${escapeHTML(providerLabel(item.client))} expected ${escapeHTML(item.expected)}, used ${escapeHTML(item.detected)}`).join("; ")}</div>` : "";
    const routeNames = { subscription: "Plan", api: "API", gateway: "Gateway", cloud: "Cloud", unknown: "Unconfirmed" };
    const routeHTML = routeRows.length ? `<div class="route-breakdown"><div class="kv-head">By billing route</div>${routeRows.map((row) => {
        const name = routeNames[row.route] || displayName(row.route);
        const billed = row.route === "subscription"
            ? "included" : (row.estimatedBilledUsd == null ? "billed —" : `billed ${fmtUSD(row.estimatedBilledUsd)}`);
        return `<div class="kv"><span class="k">${escapeHTML(name)} · ${row.sessions}</span><span class="v">${fmtUSD(row.apiEquivalentUsd)} API eq. · ${billed}</span></div>`;
    }).join("")}</div>` : "";
    if (fhPct != null)
        gauges.push(officialPlanGaugeHTML("5h plan", fhPct, fh, plan, false));
    if (wkPct != null)
        gauges.push(officialPlanGaugeHTML("Weekly", wkPct, wk, plan, gauges.length > 0));
    el.cardCost.innerHTML = `
    <div class="card-label">cost</div>
    <div class="headline-row has-tip" data-tip="${headlineTip}">
      <div class="headline">
        <div class="hv">${amountText}${estimateMark}</div>
      </div>
      <div class="headline">
        <div class="hv">${coverageText}</div>
        <div class="hk">coverage</div>
      </div>
    </div>
    ${routeHTML}
    ${mismatchHTML}
    ${gauges.length ? `<div class="gauge-block">${gauges.join("")}</div>` : ""}`;
    el.cardTokens.innerHTML = tokensBlockHTML(totals);
    attachFormulaTips(el.cardCost);
    attachFormulaTips(el.cardTokens);
}
function tokensBlockHTML(totals) {
    const out = totals.tok_out || 0;
    const fresh = totals.tok_in || 0;
    const read = totals.tok_cache_read || 0;
    const written = totals.tok_cache_create || 0;
    const billedIn = fresh + read + written;
    if (!(out || billedIn)) {
        return `<div class="card-label">tokens</div>`
            + `<div class="kv muted-note">No token counts for this window</div>`;
    }
    const tip = (obj) => escapeHTML(formulaTipHTML(obj));
    const cachedFrac = billedIn > 0 ? read / billedIn : null;
    const cachedPct = cachedFrac == null ? null : Math.round(cachedFrac * 100);
    const pct = (v) => ((v / billedIn) * 100).toFixed(3);
    const cacheBar = billedIn > 0
        ? `<div class="split-bar tok-bar" role="img" aria-label="Cache read, cache written and fresh input">`
            + `<span class="sb-seg" style="width:${pct(read)}%;background:var(--tok-read)"></span>`
            + `<span class="sb-seg" style="width:${pct(written)}%;background:var(--tok-written)"></span>`
            + `<span class="sb-seg" style="width:${pct(fresh)}%;background:var(--tok-fresh)"></span>`
            + `</div>`
        : "";
    const bigFig = (value, key, tipObj) => `<div class="tk-fig has-tip" data-tip="${tip(tipObj)}">`
        + `<span class="tk-v">${value}</span>`
        + `<span class="tk-k">${key}</span></div>`;
    const shareOf = (v) => (billedIn > 0 ? Math.round((v / billedIn) * 100) : null);
    const inputHead = `<div class="kv-head fs-head">`
        + `<span class="fs-head-l">Input<span class="fs-head-gloss"> · read + written + fresh</span></span>`
        + `<span class="fs-head-r has-tip" data-tip="${tip({
            title: "Billed input tokens",
            def: "What the dollars above are computed from",
            terms: [
                { name: "cache read", value: fmtTokens(read) },
                { name: "cache written", value: fmtTokens(written), op: "+" },
                { name: "fresh", value: fmtTokens(fresh), op: "+" },
            ],
            result: { name: "billed input", value: fmtTokens(billedIn) },
            note: `Exactly ${billedIn.toLocaleString()}. Every turn resends the conversation, so cache reads count too.`,
        })}">${fmtTokens(billedIn)}</span></div>`;
    return `<div class="card-label">tokens</div>
    <div class="tk-figs tk-out">
      ${bigFig(fmtTokens(out), "output · generated", {
        title: "Output tokens",
        def: "Everything the agents wrote this window",
        result: fmtTokens(out),
        note: `Exactly ${out.toLocaleString()}. The expensive half of the bill, per token.`,
    })}
    </div>
    <div class="tk-input">
      ${inputHead}
      ${cacheBar}
      <div class="tk-figs tk-parts">
        ${bigFig(fmtTokens(read), `cache read${cachedPct != null ? ` · ${cachedPct}%` : ""}`, {
        title: "Cache reads",
        def: "Input the cache already held",
        terms: billedIn > 0 ? [
            { name: "cache read", value: fmtTokens(read) },
            { name: "billed input", value: fmtTokens(billedIn), op: "÷" },
        ] : null,
        result: { name: "share", value: cachedPct == null ? "—" : cachedPct + "%" },
        note: "Billed at roughly a tenth of fresh. High is good: the same context, re-sent cheaply.",
    })}
        ${bigFig(fmtTokens(written), "cache written", {
        title: "Cache writes",
        def: "Input put into the cache",
        terms: billedIn > 0 ? [
            { name: "cache written", value: fmtTokens(written) },
            { name: "billed input", value: fmtTokens(billedIn), op: "÷" },
        ] : null,
        result: { name: "share", value: shareOf(written) == null ? "—" : shareOf(written) + "%" },
        note: "Priced above fresh input; it pays off only once it is read back.",
    })}
        ${bigFig(fmtTokens(fresh), "fresh · uncached", {
        title: "Fresh input",
        def: "New input, never cached",
        terms: billedIn > 0 ? [
            { name: "fresh", value: fmtTokens(fresh) },
            { name: "billed input", value: fmtTokens(billedIn), op: "÷" },
        ] : null,
        result: { name: "share", value: shareOf(fresh) == null ? "—" : shareOf(fresh) + "%" },
        note: "Usually a sliver of billed input.",
    })}
      </div>
    </div>`;
}
function attachTip(node, htmlFn) {
    node.addEventListener("mouseenter", (ev) => showTip(htmlFn(), ev));
    node.addEventListener("mousemove", moveTip);
    node.addEventListener("mouseleave", hideTip);
}
function attachFormulaTips(container) {
    if (!container)
        return;
    container.querySelectorAll("[data-tip]").forEach((node) => {
        const html = node.getAttribute("data-tip");
        node.addEventListener("mouseenter", (ev) => showTip(html, ev));
        node.addEventListener("mousemove", moveTip);
        node.addEventListener("mouseleave", hideTip);
    });
}
// Overlays position from measured coordinates, which breaks if :root ever sets zoom.
function showTip(html, ev) { el.tooltip.innerHTML = html; el.tooltip.hidden = false; moveTip(ev); }
function moveTip(ev) {
    const pad = 14, r = el.tooltip.getBoundingClientRect();
    let x = ev.clientX + pad, y = ev.clientY + pad;
    if (x + r.width > window.innerWidth)
        x = ev.clientX - r.width - pad;
    if (y + r.height > window.innerHeight)
        y = ev.clientY - r.height - pad;
    el.tooltip.style.left = x + "px";
    el.tooltip.style.top = y + "px";
}
function hideTip() { el.tooltip.hidden = true; }
function pinPopout(html, ev) {
    hideTip();
    el.popout.innerHTML = `<button class="po-close" title="Close">✕</button>` + html;
    el.popout.hidden = false;
    el.popout.querySelector(".po-close").addEventListener("click", hidePopout);
    const pad = 14, r = el.popout.getBoundingClientRect();
    let x = ev.clientX + pad, y = ev.clientY + pad;
    if (x + r.width > window.innerWidth)
        x = window.innerWidth - r.width - pad;
    if (y + r.height > window.innerHeight)
        y = ev.clientY - r.height - pad;
    el.popout.style.left = Math.max(8, x) + "px";
    el.popout.style.top = Math.max(8, y) + "px";
}
function hidePopout() { el.popout.hidden = true; }
const FLAG_STATUS_TEXT = {
    pending: "flagged — investigation queued",
    investigating: "investigating…",
    applied: "repaired — the overlay is in force",
    pending_review: "diagnosed, but not applied on its own",
    failed: "the investigation did not finish — try again",
    reverted: "flag withdrawn — the lane is drawn as the producer reported it",
};
// Mirrors the server: a repeat POST while pending or investigating is ignored.
function inFlightStatus(status) { return status === "pending" || status === "investigating"; }
function hideMenu() { el.ctxmenu.hidden = true; }
function menuOpen() { return !el.ctxmenu.hidden; }
function openLaneMenu(lane, ev) {
    hideTip();
    const flag = flagForLane(lane);
    const name = currentName(lane) || lane.project || "session";
    const rows = [];
    if (flag) {
        const status = FLAG_STATUS_TEXT[flag.status] || flag.status;
        rows.push(`<div class="cm-status"><b>${escapeHTML(status)}</b>${flag.blocked ? `<br>${escapeHTML(flag.blocked)}` : ""}${flag.root_cause ? `<br>${escapeHTML(truncateText(flag.root_cause, 240))}` : ""}</div>`);
        if (flag.root_cause || flag.verdict) {
            rows.push(`<button data-act="details">Investigation details…</button>`);
        }
        if (flag.status === "pending_review") {
            rows.push(`<button class="cm-flag" data-act="apply">Apply the proposed repair</button>`);
        }
        if (flag.status === "reverted") {
            rows.push(`<button class="cm-flag" data-act="flag">Flag again</button>`);
        }
        else if (!inFlightStatus(flag.status)) {
            rows.push(`<button class="cm-flag" data-act="flag">Investigate again</button>`);
        }
        if (flag.status !== "reverted") {
            rows.push(`<button data-act="revert">Revert this flag</button>`);
        }
    }
    else {
        rows.push(`<input class="cm-note" type="text" placeholder="what looks wrong? (optional)">`);
        rows.push(`<button class="cm-flag" data-act="flag">Flag as bad data</button>`);
        rows.push(`<button class="cm-flag" data-act="flag-long">Flag: ran longer than it should have</button>`);
    }
    if (!switchboardCapabilities.flags)
        rows.length = 0;
    rows.push(`<button data-act="copy-id">Copy session id</button>`);
    el.ctxmenu.innerHTML = `<div class="cm-head">${escapeHTML(name)}</div>` + rows.join("");
    el.ctxmenu.hidden = false;
    placeAtCursor(el.ctxmenu, ev);
    const note = el.ctxmenu.querySelector(".cm-note");
    if (note) {
        note.focus();
        // Stop propagation so the page's bare-key shortcuts don't fire from this field.
        note.addEventListener("keydown", (keyEv) => {
            keyEv.stopPropagation();
            if (keyEv.key !== "Enter")
                return;
            keyEv.preventDefault();
            hideMenu();
            fileFlag(lane, note.value.trim());
        });
    }
    el.ctxmenu.querySelectorAll("button").forEach((button) => {
        button.addEventListener("click", (clickEv) => {
            clickEv.stopPropagation();
            runMenuAction(button.getAttribute("data-act"), lane, flag, note ? note.value.trim() : "", clickEv);
        });
    });
}
function runMenuAction(action, lane, flag, note, ev) {
    switch (action) {
        case "flag":
            hideMenu();
            fileFlag(lane, note);
            return;
        case "flag-long":
            hideMenu();
            fileFlag(lane, note || "ran longer than it should have");
            return;
        case "apply":
            hideMenu();
            fileFlag(lane, flag && flag.note ? flag.note : "");
            return;
        case "revert":
            hideMenu();
            revertFlag(lane);
            return;
        case "details":
            hideMenu();
            pinPopout(flagPopoutHTML(lane, flag), ev);
            return;
        case "copy-id":
            hideMenu();
            if (navigator.clipboard)
                navigator.clipboard.writeText(rawSessionId(lane) || String(lane.pid || ""));
            return;
    }
}
function flagPopoutHTML(lane, flag) {
    if (!flag)
        return "";
    const parts = [`<div class="po-head">${escapeHTML(flag.verdict || "flagged")}</div>`];
    if (flag.confidence)
        parts.push(`<div class="po-row">confidence ${escapeHTML(flag.confidence)}</div>`);
    if (flag.note)
        parts.push(`<div class="po-desc">you said: ${escapeHTML(flag.note)}</div>`);
    if (flag.root_cause)
        parts.push(`<div class="po-desc">${escapeHTML(flag.root_cause)}</div>`);
    if (flag.action && flag.action.type && flag.action.type !== "none") {
        parts.push(`<div class="po-row">repair: ${escapeHTML(flag.action.type)}</div>`);
    }
    for (const line of flag.evidence || []) {
        parts.push(`<div class="po-row">${escapeHTML(line)}</div>`);
    }
    if (flag.upstream && flag.upstream.title) {
        parts.push(`<div class="po-row">upstream (${escapeHTML(flag.upstream.repo || "?")}): ${escapeHTML(flag.upstream.title)}</div>`);
    }
    if (flag.agent && flag.agent.error) {
        parts.push(`<div class="po-row">investigation failed: ${escapeHTML(flag.agent.error)}</div>`);
    }
    return parts.join("");
}
function placeAtCursor(node, ev) {
    const pad = 14, r = node.getBoundingClientRect();
    let x = ev.clientX + pad, y = ev.clientY + pad;
    if (x + r.width > window.innerWidth)
        x = window.innerWidth - r.width - pad;
    if (y + r.height > window.innerHeight)
        y = ev.clientY - r.height - pad;
    node.style.left = Math.max(8, x) + "px";
    node.style.top = Math.max(8, y) + "px";
}
async function fileFlag(lane, note) {
    await postFlags("/api/flags", {
        session_id: lane.session_id || "",
        pid: lane.pid || 0,
        lane_start: lane.start,
        lane_end: lane.end,
        provider: lane.provider || "",
        project: lane.project || "",
        note: note || "",
    });
}
async function revertFlag(lane) {
    await postFlags("/api/flags/revert", {
        session_id: lane.session_id || "",
        lane_start: lane.start,
    });
}
async function postFlags(path, body) {
    try {
        const res = await fetch(path, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify(body),
        });
        if (!res.ok) {
            showError(`${path}: ${res.status} ${await res.text()}`);
            return;
        }
        await loadTimeline();
    }
    catch (e) {
        showError(String(e));
    }
}
function todayLocal() {
    const d = new Date();
    return new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 10);
}
function shiftDay(base, delta) {
    return clampISODate(stepISODate(base || todayLocal(), delta), todayLocal());
}
function reloadNow() { hidePopout(); loadTimeline({ reason: "manual" }); }
function stepDay(delta) {
    const next = shiftDay(el.day.value, delta);
    if (next === el.day.value)
        return;
    lastStepDir = delta < 0 ? -1 : 1;
    commitWindow(next);
    if (calendarOpen()) {
        calCursor = el.day.value;
        renderCalendar();
        focusCursorCell();
    }
}
const MONTH_NAMES = ["january", "february", "march", "april", "may", "june",
    "july", "august", "september", "october", "november", "december"];
let calCursor = null;
function calendarOpen() { return !el.calendar.hidden; }
function openCalendar() {
    if (calendarOpen())
        return;
    calCursor = Number.isFinite(parseISODate(el.day.value)) ? el.day.value : todayLocal();
    const a = el.dateField.getBoundingClientRect();
    if (a.top < 0 || a.bottom > window.innerHeight) {
        el.dateField.scrollIntoView({ block: "nearest" });
    }
    el.calendar.hidden = false;
    el.dateField.setAttribute("aria-expanded", "true");
    renderCalendar();
    placeCalendar();
    focusCursorCell();
}
function closeCalendar(restoreFocus) {
    if (!calendarOpen())
        return;
    el.calendar.hidden = true;
    el.dateField.setAttribute("aria-expanded", "false");
    calCursor = null;
    if (restoreFocus)
        el.dateField.focus();
}
function toggleCalendar() {
    if (calendarOpen())
        closeCalendar(true);
    else
        openCalendar();
}
function placeCalendar() {
    const pad = 8, anchor = el.dateField.getBoundingClientRect();
    const r = el.calendar.getBoundingClientRect();
    let top = anchor.bottom + 6;
    if (top + r.height > window.innerHeight - pad)
        top = anchor.top - r.height - 6;
    const clamp = (v, max) => Math.max(pad, Math.min(v, Math.max(pad, max)));
    el.calendar.style.left = clamp(anchor.left + anchor.width / 2 - r.width / 2, window.innerWidth - r.width - pad) + "px";
    el.calendar.style.top = clamp(top, window.innerHeight - r.height - pad) + "px";
}
function renderCalendar() {
    const grid = (monthGrid(calCursor) || monthGrid(todayLocal()));
    const today = todayLocal();
    el.calYm.textContent = grid.year + "-" + String(grid.month + 1).padStart(2, "0");
    el.calMonthName.textContent = MONTH_NAMES[grid.month];
    el.calNext.disabled = el.calYm.textContent >= today.slice(0, 7);
    const frag = document.createDocumentFragment();
    for (const cell of grid.cells) {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "cal-day";
        b.textContent = String(cell.day);
        b.dataset.iso = cell.iso;
        b.setAttribute("role", "gridcell");
        b.setAttribute("aria-label", cell.iso);
        if (!cell.inMonth)
            b.classList.add("out");
        if (cell.iso > today) {
            b.classList.add("future");
            b.disabled = true;
        }
        if (cell.iso === today)
            b.classList.add("today");
        if (cell.iso === el.day.value) {
            b.classList.add("sel");
            b.setAttribute("aria-selected", "true");
        }
        // roving tabindex: exactly one cell is in the tab order at a time
        b.tabIndex = cell.iso === calCursor ? 0 : -1;
        frag.appendChild(b);
    }
    el.calGrid.replaceChildren(frag);
}
function focusCursorCell() {
    const cell = el.calGrid.querySelector('[data-iso="' + calCursor + '"]');
    if (cell)
        cell.focus();
}
// The cursor clamps to today because the roving tabindex cannot focus a disabled future cell.
function moveCursor(iso) {
    if (!Number.isFinite(parseISODate(iso)))
        return;
    calCursor = clampISODate(iso, todayLocal());
    renderCalendar();
    focusCursorCell();
}
function commitDay(iso) {
    closeCalendar(true);
    commitWindow(iso);
}
function handleCalendarKey(ev) {
    if (ev.altKey || ev.metaKey || ev.ctrlKey)
        return;
    const k = ev.key;
    if (k === "Escape") {
        ev.preventDefault();
        closeCalendar(true);
        return;
    }
    if (k === "Enter" || k === " ") {
        ev.preventDefault();
        commitDay(calCursor);
        return;
    }
    const days = k === "ArrowLeft" ? -1 : k === "ArrowRight" ? 1
        : k === "ArrowUp" ? -7 : k === "ArrowDown" ? 7 : 0;
    if (days) {
        ev.preventDefault();
        moveCursor(stepISODate(calCursor, days));
        return;
    }
    if (k === "PageUp") {
        ev.preventDefault();
        moveCursor(stepISOMonth(calCursor, -1));
        return;
    }
    if (k === "PageDown") {
        ev.preventDefault();
        moveCursor(stepISOMonth(calCursor, +1));
        return;
    }
    if (k === "t") {
        ev.preventDefault();
        moveCursor(todayLocal());
        return;
    }
    if (k === "Tab") {
        ev.preventDefault();
        return;
    }
    if (k.length === 1)
        ev.preventDefault();
}
function applyUrlParams() {
    const q = new URLSearchParams(window.location.search);
    el.day.value = clampISODate(q.get("day") || todayLocal(), todayLocal());
    const v = normalizeView(q.get("view"));
    if (v)
        currentView = v;
    syncDayDisplay();
}
function syncDayDisplay() {
    el.dayDisplay.textContent = el.day.value || "—";
    syncDayBounds();
}
function syncDayBounds() {
    el.nextDay.disabled = !el.day.value || el.day.value >= todayLocal();
}
const THEME_KEY = "sb-theme";
const themeMql = window.matchMedia("(prefers-color-scheme: dark)");
function storedTheme() {
    const v = localStorage.getItem(THEME_KEY);
    return v === "light" || v === "dark" ? v : null;
}
function resolvedTheme() {
    return storedTheme() || (themeMql.matches ? "dark" : "light");
}
function setDarkReaderLock(locked) {
    let m = document.querySelector('meta[name="darkreader-lock"]');
    if (locked && !m) {
        m = document.createElement("meta");
        m.name = "darkreader-lock";
        document.head.appendChild(m);
    }
    else if (!locked && m) {
        m.remove();
    }
}
function applyTheme() {
    const theme = resolvedTheme();
    document.documentElement.setAttribute("data-theme", theme);
    setDarkReaderLock(theme === "dark");
    if (el.themeToggle) {
        const next = theme === "dark" ? "light" : "dark";
        el.themeToggle.title = "Switch to " + next + " theme";
        el.themeToggle.setAttribute("aria-label", "Switch to " + next + " theme");
    }
    // The canvas bakes colors in at draw time, so it must repaint on theme change.
    if (currentView !== "line")
        return;
    if (win.pending)
        renderAloftSkeleton();
    else if (lastData)
        renderConcurrencyChart(lastData);
}
function toggleTheme() {
    localStorage.setItem(THEME_KEY, resolvedTheme() === "dark" ? "light" : "dark");
    applyTheme();
}
const GUIDE_TAB_KEY = "switchboard.guideTab";
const GUIDE_EVIDENCE_KEY = "switchboard.guideEvidenceTab";
const GUIDE_HOOKS_KEY = "switchboard.guideHooksTab";
let guideSelect = null;
let guideStep = null;
let guideReturnFocus = null;
function guideIsOpen() {
    const dialog = document.getElementById("guide-dialog");
    return !!dialog && dialog.open;
}
function openGuide(tabId) {
    const dialog = document.getElementById("guide-dialog");
    if (!dialog)
        return;
    if (tabId && guideSelect)
        guideSelect(tabId, false);
    if (dialog.open)
        return;
    guideReturnFocus = document.activeElement;
    document.documentElement.classList.add("guide-open");
    dialog.showModal();
    const active = dialog.querySelector('[role="tab"][aria-selected="true"]');
    if (active)
        active.focus();
}
function closeGuide() {
    const dialog = document.getElementById("guide-dialog");
    if (dialog && dialog.open)
        dialog.close();
}
function stepGuide(dir) {
    if (guideStep)
        guideStep(dir);
}
function toggleGuide() {
    if (guideIsOpen())
        closeGuide();
    else
        openGuide();
}
function initGuideSubtabs(stripId, key, resolve) {
    const strip = document.getElementById(stripId);
    if (!strip)
        return null;
    const tabs = Array.from(strip.querySelectorAll('[role="tab"]'));
    const ids = tabs.map((t) => t.dataset.sub);
    const select = (id, focus) => {
        for (const tab of tabs) {
            const on = tab.dataset.sub === id;
            tab.setAttribute("aria-selected", String(on));
            tab.tabIndex = on ? 0 : -1;
            document.getElementById(tab.getAttribute("aria-controls")).hidden = !on;
            if (on && focus)
                tab.focus();
        }
        try {
            localStorage.setItem(key, id);
        }
        catch (e) { }
        const body = document.getElementById("guide");
        if (body)
            body.scrollTop = 0;
    };
    let stored = null;
    try {
        stored = localStorage.getItem(key);
    }
    catch (e) { }
    select(resolve(stored, ids), false);
    strip.addEventListener("click", (ev) => {
        const tab = ev.target.closest('[role="tab"]');
        if (tab)
            select(tab.dataset.sub, false);
    });
    strip.addEventListener("keydown", (ev) => {
        if (ev.key !== "ArrowLeft" && ev.key !== "ArrowRight")
            return;
        const current = tabs.find((t) => t.getAttribute("aria-selected") === "true");
        ev.preventDefault();
        ev.stopPropagation();
        select(stepGuideTab((current && current.dataset.sub), ids, ev.key === "ArrowRight" ? +1 : -1), true);
    });
    return (value) => select(resolve(value, ids), false);
}
function initGuideTabs() {
    const strip = document.getElementById("guide-tabs");
    const dialog = document.getElementById("guide-dialog");
    if (!strip || !dialog)
        return;
    const tabs = Array.from(strip.querySelectorAll('[role="tab"]'));
    const ids = tabs.map((t) => t.dataset.tab);
    const select = (id, focus) => {
        for (const tab of tabs) {
            const on = tab.dataset.tab === id;
            tab.setAttribute("aria-selected", String(on));
            tab.tabIndex = on ? 0 : -1;
            document.getElementById(tab.dataset.tab).hidden = !on;
            if (on && focus)
                tab.focus();
        }
        try {
            localStorage.setItem(GUIDE_TAB_KEY, id);
        }
        catch (e) { }
        const body = document.getElementById("guide");
        if (body)
            body.scrollTop = 0;
    };
    guideSelect = select;
    guideStep = (dir) => {
        const current = tabs.find((t) => t.getAttribute("aria-selected") === "true");
        select(stepGuideTab((current && current.dataset.tab), ids, dir), true);
    };
    let stored = null;
    try {
        stored = localStorage.getItem(GUIDE_TAB_KEY);
    }
    catch (e) { }
    const hashName = location.hash.slice(1);
    const fromHash = ids.includes(hashName) ? location.hash : null;
    select(resolveGuideTab(fromHash || stored, ids), false);
    strip.addEventListener("click", (ev) => {
        const tab = ev.target.closest('[role="tab"]');
        if (tab)
            select(tab.dataset.tab, false);
    });
    strip.addEventListener("keydown", (ev) => {
        if (ev.key !== "ArrowLeft" && ev.key !== "ArrowRight")
            return;
        const current = tabs.find((t) => t.getAttribute("aria-selected") === "true");
        ev.preventDefault();
        select(stepGuideTab((current && current.dataset.tab), ids, ev.key === "ArrowRight" ? +1 : -1), true);
    });
    initGuideSubtabs("guide-evidence-tabs", GUIDE_EVIDENCE_KEY, resolveEvidenceTab);
    initGuideSubtabs("guide-hooks-tabs", GUIDE_HOOKS_KEY, resolveEvidenceTab);
    document.addEventListener("click", (ev) => {
        const target = ev.target;
        const link = target.closest && target.closest('a[href^="#"]');
        if (!link)
            return;
        const name = link.getAttribute("href").slice(1);
        if (!ids.includes(name))
            return;
        ev.preventDefault();
        openGuide(name);
    });
    dialog.addEventListener("click", (ev) => { if (ev.target === dialog)
        closeGuide(); });
    dialog.addEventListener("close", () => {
        document.documentElement.classList.remove("guide-open");
        const back = guideReturnFocus;
        guideReturnFocus = null;
        if (back && back.isConnected && back.focus)
            back.focus();
    });
    const closeBtn = document.getElementById("guide-close");
    if (closeBtn)
        closeBtn.addEventListener("click", closeGuide);
    const openBtn = document.getElementById("guide-open");
    if (openBtn)
        openBtn.addEventListener("click", () => openGuide());
    if (fromHash)
        openGuide(resolveGuideTab(fromHash, ids));
}
function init() {
    applyUrlParams();
    initGuideTabs();
    applyTheme();
    el.themeToggle.addEventListener("click", toggleTheme);
    themeMql.addEventListener("change", () => { if (!storedTheme())
        applyTheme(); });
    el.prevDay.addEventListener("click", () => stepDay(-1));
    el.nextDay.addEventListener("click", () => stepDay(+1));
    el.dateField.addEventListener("click", toggleCalendar);
    el.calendar.addEventListener("keydown", handleCalendarKey);
    el.calGrid.addEventListener("click", (ev) => {
        const cell = ev.target.closest(".cal-day");
        if (cell)
            commitDay(cell.dataset.iso);
    });
    el.calPrev.addEventListener("click", () => moveCursor(stepISOMonth(calCursor, -1)));
    el.calNext.addEventListener("click", () => moveCursor(stepISOMonth(calCursor, +1)));
    el.calToday.addEventListener("click", () => commitDay(todayLocal()));
    el.optCtxSwitches.addEventListener("change", () => { if (lastData && !win.pending)
        renderTimeline(lastData); });
    el.optFocus.addEventListener("change", () => { if (lastData && !win.pending)
        renderTimeline(lastData); });
    el.optSubagents.addEventListener("change", () => { if (lastData && !win.pending)
        renderTimeline(lastData); });
    el.optSmooth.addEventListener("change", () => {
        syncSmoothLegend();
        if (lastData && currentView === "line")
            renderConcurrencyChart(lastData);
    });
    el.optWorking.addEventListener("change", () => {
        syncSmoothLegend();
        if (lastData && currentView === "line")
            renderConcurrencyChart(lastData);
    });
    syncSmoothLegend();
    el.viewSessions.addEventListener("click", () => setView("sessions"));
    el.viewLine.addEventListener("click", () => setView("line"));
    el.viewProjects.addEventListener("click", () => setView("projects"));
    el.viewTools.addEventListener("click", () => setView("tools"));
    document.addEventListener("keydown", handleShortcutKey);
    applyViewClasses(currentView);
    el.viewSessions.setAttribute("aria-pressed", String(currentView === "sessions"));
    el.viewLine.setAttribute("aria-pressed", String(currentView === "line"));
    el.viewProjects.setAttribute("aria-pressed", String(currentView === "projects"));
    el.viewTools.setAttribute("aria-pressed", String(currentView === "tools"));
    positionViewGlider();
    requestAnimationFrame(() => el.viewseg.classList.add("glider-ready"));
    el.zoomIn.addEventListener("click", () => setZoom(scaleNow().effective * ZOOM_FACTOR));
    el.zoomOut.addEventListener("click", () => setZoom(scaleNow().effective / ZOOM_FACTOR));
    el.zoomReset.addEventListener("click", () => setZoom(GEO.PX_PER_HOUR));
    updateZoomReadout();
    el.canvas.addEventListener("mousemove", (ev) => {
        const h = chartHover;
        if (!h || sweeping())
            return;
        const rect = el.canvas.getBoundingClientRect();
        const px = ev.clientX - rect.left;
        const overFrozenAxis = ev.clientX - el.wrap.getBoundingClientRect().left < h.plotLeft;
        if (overFrozenAxis || px < h.plotLeft || px > h.plotLeft + h.plotW) {
            h.paint(null);
            hideTip();
            return;
        }
        const t = h.t0 + ((px - h.plotLeft) / h.plotW) * h.span;
        h.paint(t);
        showTip(concurrencyTipHTML(h, t), ev);
    });
    el.canvas.addEventListener("mouseleave", () => { if (chartHover && !sweeping())
        chartHover.paint(null); hideTip(); });
    // The trigger is excluded from the outside test because its own click already toggles.
    document.addEventListener("click", (ev) => {
        const target = ev.target;
        if (!el.popout.hidden && !el.popout.contains(target))
            hidePopout();
        if (menuOpen() && !el.ctxmenu.contains(target))
            hideMenu();
        if (calendarOpen() && !el.calendar.contains(target) && !el.dateField.contains(target)) {
            closeCalendar(false);
        }
    });
    document.addEventListener("keydown", (ev) => { if (ev.key === "Escape") {
        hidePopout();
        hideMenu();
    } });
    document.addEventListener("contextmenu", (ev) => {
        if (menuOpen() && !el.ctxmenu.contains(ev.target))
            hideMenu();
    });
    window.addEventListener("scroll", () => {
        if (!calendarOpen())
            return;
        const a = el.dateField.getBoundingClientRect();
        if (a.bottom < 0 || a.top > window.innerHeight)
            closeCalendar(false);
        else
            placeCalendar();
    }, { passive: true });
    let resizeTimer = null;
    el.wrap.addEventListener("wheel", () => { userScrollUntil = Date.now() + 400; }, { passive: true });
    el.wrap.addEventListener("pointerdown", () => { pointerHeld = true; });
    document.addEventListener("pointerup", () => { pointerHeld = false; });
    el.wrap.addEventListener("scroll", () => {
        if (pointerHeld || Date.now() < userScrollUntil)
            rememberDayView();
        syncGutterFreeze();
        scheduleArrowRepaint();
        if (currentView === "line")
            scheduleAloftFreeze();
    }, { passive: true });
    window.addEventListener("resize", () => {
        if (calendarOpen())
            placeCalendar();
        if (resizeTimer)
            clearTimeout(resizeTimer);
        resizeTimer = setTimeout(() => {
            spaceEquationLabels();
            if (win.pending)
                renderSkeleton();
            else if (lastData)
                renderChartArea(lastData);
            layoutFreeBlocks(el.cardAttention);
            layoutSplitLabels(el.cardAttention);
        }, 120);
    });
    document.addEventListener("visibilitychange", () => {
        schedulePoll();
        if (!document.hidden && isLiveWindow())
            loadTimeline({ reason: "manual" });
    });
    enterPendingWindow();
    Promise.all([loadSettings(), loadBillingExpectations()]).then(() => loadTimeline({ reason: "day" }));
    loadPlan();
    loadSummaries();
    loadMemory();
    schedulePoll();
    planTimer = setInterval(loadPlan, PLAN_POLL_MS);
    setInterval(loadSummaries, SUMMARIES_POLL_MS);
    setInterval(loadMemory, MEMORY_POLL_MS);
    setInterval(() => { tickLive(); syncDayBounds(); }, 1000);
    initLiveBoard();
}
const LIVE_BOARD_POLL_MS = 1000;
let liveBoardShown = "";
function initLiveBoard() {
    const board = document.getElementById("live-board");
    if (!board)
        return;
    board.addEventListener("click", (event) => {
        const button = event.target?.closest("button");
        if (!button)
            return;
        if (button.dataset.selector)
            postNav("focus/" + encodeURIComponent(button.dataset.selector));
        else if (button.dataset.nav)
            postNav(button.dataset.nav);
    });
    loadLiveBoard();
    setInterval(() => { if (!document.hidden)
        loadLiveBoard(); }, LIVE_BOARD_POLL_MS);
}
async function loadLiveBoard() {
    const board = document.getElementById("live-board");
    if (!board)
        return;
    try {
        const res = await fetch("/api/board", { cache: "no-cache" });
        if (!res.ok) {
            board.hidden = true;
            return;
        }
        const html = liveBoardHTML(await res.json());
        board.hidden = false;
        if (html === liveBoardShown)
            return;
        liveBoardShown = html;
        board.innerHTML = html;
    }
    catch {
        board.hidden = true;
    }
}
async function postNav(command) {
    try {
        const res = await fetch("/api/nav/" + command, { method: "POST" });
        if (!res.ok)
            showError(`${command}: ${(await res.text()) || res.status}`);
    }
    catch (e) {
        showError(String(e));
    }
    loadLiveBoard();
}
function renderSwitchboardCostCard(data) {
    const totals = data.totals || {};
    const figure = (amount, route) => `<div class="headline"><div class="hv">${Number.isFinite(amount) ? fmtUSD(amount) : "—"}</div><div class="hk">${escapeHTML(costCaption(totals, route))}</div></div>`;
    const limits = planLimitLines(totals, Date.now()).map((line) => `<div class="plan-limit${line.high ? " high" : ""}">${escapeHTML(line.text)}</div>`).join("");
    el.cardTokens.innerHTML = tokensBlockHTML(data.totals || {});
    attachFormulaTips(el.cardTokens);
    if (!pricingShown(totals)) {
        el.cardCost.hidden = !limits;
        el.cardCost.innerHTML = limits ? `<div class="card-label">plan</div><div class="plan-limits">${limits}</div>` : "";
        return;
    }
    el.cardCost.innerHTML = `<div class="card-label">cost</div><div class="headline-row">${figure(totals.spend_usd, "metered")}${figure(totals.plan_usd, "plan")}</div>${limits ? `<div class="plan-limits">${limits}</div>` : ""}`;
}
function switchboardSessionPopoutHTML(data, lane, record) {
    const summary = switchboardSessionSummary(data, lane, record);
    const body = summaryBodyHTML(summary);
    const tokens = switchboardTokenTotals(summary);
    const figures = [];
    if (Number.isFinite(lane.reported_cost_usd))
        figures.push(["Reported cost", fmtUSD(lane.reported_cost_usd)]);
    const cost = (estimate) => fmtUSD(estimate.usd) + (estimate.partial ? " (partial)" : "");
    if (lane.billed_cost)
        figures.push(["Billed", cost(lane.billed_cost)]);
    if (lane.plan_cost)
        figures.push(["Plan usage (API price)", cost(lane.plan_cost)]);
    const shares = planShareLines(lane.plan_share, data.totals);
    if (shares.length)
        figures.push(["Plan share", shares.map(escapeHTML).join(" · ")]);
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
        + ((lane.workflows || []).length ? poSection("workflows") + (lane.workflows || []).map((run) => `<div class="po-row">${escapeHTML(run.name || "workflow")} <span class="dim">${escapeHTML(run.status)}</span></div>`).join("") : "")
        + poSection("identity") + `<div class="po-id">${escapeHTML([providerLabel(lane.agent), lane.project, `pid ${lane.pid}`].filter(Boolean).join(" · "))}</div>`
        + `<div class="po-id">${escapeHTML(lane.session_id)}</div>`;
}
init();
