// DOM for the retrospective spike chart. Two ways in:
//   - served by the dashboard: retro.html?run=<id>[&by=model|stage|phase][&metric=context|cost][&range=<key>][&embed=1]
//     fetches retro/<id>.json and its CSVs;
//   - the standalone export: window.RETRO_BOOT carries the run, the CSV text and
//     the params, and nothing is fetched.
// All computation is in retro-model.js; this file only draws and listens.
import * as M from "./retro-model.js";
const root = document.getElementById("retro");
if (root)
    start(root);
function start(host) {
    host.classList.add("retro-root");
    const SLOTS = ["--r-s1", "--r-s2", "--r-s3", "--r-s4", "--r-s5", "--r-s6", "--r-s7", "--r-s8"];
    const NS = "http://www.w3.org/2000/svg";
    const boot = globalThis.RETRO_BOOT || null;
    const params = Object.assign({}, boot ? boot.params : {}, Object.fromEntries(new URLSearchParams(location.search)));
    if (params.embed === "1")
        document.body.classList.add("retro-embed");
    function el(tag, attrs, text) {
        const e = document.createElement(tag);
        for (const [k, v] of Object.entries(attrs || {}))
            e.setAttribute(k, v);
        if (text !== undefined)
            e.textContent = text;
        return e;
    }
    function svg(tag, attrs) {
        const e = document.createElementNS(NS, tag);
        for (const [k, v] of Object.entries(attrs || {}))
            e.setAttribute(k, v);
        return e;
    }
    function fail(msg) {
        host.replaceChildren(el("p", { class: "retro-err" }, msg));
    }
    async function load() {
        if (boot) {
            const csv = {};
            for (const [k, t] of Object.entries(boot.csvText))
                csv[k] = M.parseCSV(t);
            return { run: boot.run, csv, csvText: boot.csvText };
        }
        const id = (params.run || "example").replace(/[^a-z0-9-]/gi, "");
        const res = await fetch(`retro/${id}.json`);
        if (!res.ok)
            throw new Error(`run ${id}: ${res.status}`);
        const run = await res.json();
        const csv = {};
        const csvText = {};
        for (const [k, rel] of Object.entries(run.csv)) {
            const r = await fetch(rel);
            if (!r.ok)
                throw new Error(`${rel}: ${r.status}`);
            csvText[k] = await r.text();
            csv[k] = M.parseCSV(csvText[k]);
        }
        return { run, csv, csvText };
    }
    function segmented(label, options, value, onPick) {
        const g = el("div", { class: "retro-seg", role: "group", "aria-label": label });
        for (const [k, text] of options) {
            const b = el("button", { type: "button", "aria-pressed": String(k === value) }, text);
            b.addEventListener("click", () => onPick(k));
            g.append(b);
        }
        return g;
    }
    function render(state, data) {
        const { run, csv } = data;
        const b = run.breakdowns[state.by];
        const range = run.ranges.find((r) => r.key === state.range) || run.ranges[0];
        const built = M.buildSeries(run, state.by, state.metric, range, csv);
        const fmt = state.metric === "cost" ? M.fmtUSD : M.fmtTokens;
        const unit = state.metric === "cost" ? "list cost per minute" : "context tokens per minute";
        host.replaceChildren();
        host.append(el("h2", {}, run.title), el("p", { class: "retro-sub" }, run.subtitle));
        const controls = el("div", { class: "retro-controls" });
        controls.append(segmented("Break down by", Object.entries(run.breakdowns).map(([k, v]) => [k, v.label]), state.by, (k) => update({ by: k })), segmented("Measure", [["context", "Context tokens"], ["cost", "List cost"]], state.metric, (k) => update({ metric: k })));
        const sel = el("select", { "aria-label": "Time range" });
        for (const r of run.ranges) {
            const o = el("option", { value: r.key }, r.label);
            if (r.key === range.key)
                o.selected = true;
            sel.append(o);
        }
        sel.addEventListener("change", () => update({ range: sel.value }));
        controls.append(sel);
        if (!boot) {
            const acts = el("div", { class: "retro-actions" });
            const exp = el("button", { type: "button", title: "Download one self-contained HTML file for an iframe" }, "Export for iframe");
            exp.addEventListener("click", () => exportStandalone(state, data).catch((e) => alert(String(e))));
            const cp = el("button", { type: "button", title: "Copy an iframe snippet that points at this dashboard" }, "Copy iframe");
            cp.addEventListener("click", () => {
                const u = new URL(location.href);
                u.searchParams.set("embed", "1");
                const snippet = `<iframe src="${u.href}" width="100%" height="480" style="border:0" title="${run.title.replace(/"/g, "&quot;")}"></iframe>`;
                navigator.clipboard.writeText(snippet).then(() => { cp.textContent = "Copied"; setTimeout(() => { cp.textContent = "Copy iframe"; }, 1500); });
            });
            acts.append(exp, cp);
            controls.append(acts);
        }
        host.append(controls);
        const tot = M.totals(built);
        const all = tot.reduce((a, t) => a + t.total, 0);
        const pk = M.peak(built);
        const maxLive = built.live ? Math.max(0, ...built.live) : 0;
        const stats = el("div", { class: "retro-stats" });
        const stat = (label, value) => { const s = el("span"); s.append(`${label} `, el("b", {}, value)); stats.append(s); };
        stat(state.metric === "cost" ? "List cost in range" : "Context in range", fmt(all));
        if (pk)
            stat("Peak minute", `${fmt(pk.total)} at ${pk.minute.slice(11)}`);
        if (built.live)
            stat("Most agents at once", String(maxLive));
        host.append(stats, el("p", { class: "retro-note" }, `${b.note} Stacked ${unit}; the strip below counts agents active in each minute.`));
        const plot = el("div", { class: "retro-plot" });
        host.append(plot);
        const colorOf = (i) => `var(${SLOTS[i]})`;
        const legend = el("div", { class: "retro-legend", "aria-hidden": "true" });
        built.series.forEach((s, i) => {
            const item = el("span");
            item.append(el("i", { class: "retro-sw", style: `background:${colorOf(i)}` }), s.label, el("b", {}, fmt(tot[i].total)));
            legend.append(item);
        });
        host.append(legend);
        const det = el("details", { class: "retro-table" });
        det.append(el("summary", {}, "Table view"));
        const tbl = el("table");
        const hr = el("tr");
        hr.append(el("th", {}, b.label), el("th", { class: "n" }, state.metric === "cost" ? "List cost" : "Context tokens"), el("th", { class: "n" }, "Share"));
        tbl.append(hr);
        for (const t of tot) {
            const tr = el("tr");
            tr.append(el("td", {}, t.label), el("td", { class: "n" }, fmt(t.total)), el("td", { class: "n" }, all ? `${Math.round((t.total / all) * 100)}%` : "-"));
            tbl.append(tr);
        }
        det.append(tbl);
        host.append(det, el("p", { class: "retro-src" }, `Source: ${run.source} Times ${run.timezone}.`));
        draw(plot, built, run, range, fmt, colorOf);
    }
    function draw(plot, built, run, range, fmt, colorOf) {
        const n = built.minutes.length;
        const redraw = () => {
            const W = plot.clientWidth;
            const H = plot.clientHeight;
            if (!W || !H)
                return;
            const m = { l: 52, r: 12, t: 34, b: 26 };
            const stripH = built.live ? 34 : 0;
            const gap = built.live ? 12 : 0;
            const ih = H - m.t - m.b - stripH - gap;
            const iw = W - m.l - m.r;
            const x = (i) => m.l + (n > 1 ? (i * iw) / (n - 1) : 0);
            const st = M.stack(built.series);
            const top = st.length ? Math.max(0, ...st[st.length - 1].hi) : 0;
            const nice = M.niceMax(top);
            const y = (v) => m.t + ih - (v / nice.max) * ih;
            const root = svg("svg", { role: "img", "aria-label": `${run.title}: stacked chart, ${built.series.map((s) => s.label).join(", ")}` });
            for (let v = 0; v <= nice.max + 1e-9; v += nice.step) {
                root.append(svg("line", { x1: m.l, x2: W - m.r, y1: y(v), y2: y(v), stroke: "var(--r-grid)" }));
                const t = svg("text", { x: m.l - 8, y: y(v) + 4, "text-anchor": "end" });
                t.textContent = fmt(v);
                root.append(t);
            }
            // Bands, first series on the baseline; a 1px surface stroke separates them.
            st.forEach((band, i) => {
                if (n === 0)
                    return;
                let d = `M${x(0)},${y(band.hi[0])}`;
                for (let k = 1; k < n; k++)
                    d += `L${x(k).toFixed(1)},${y(band.hi[k]).toFixed(1)}`;
                for (let k = n - 1; k >= 0; k--)
                    d += `L${x(k).toFixed(1)},${y(band.lo[k]).toFixed(1)}`;
                root.append(svg("path", { class: "band", d: `${d}Z`, fill: colorOf(i), stroke: "var(--r-surface)", "stroke-width": "1", "stroke-linejoin": "round" }));
            });
            // Live-agent strip.
            if (built.live) {
                const sy = m.t + ih + gap;
                const lmax = Math.max(1, ...built.live);
                const bw = Math.max(1, iw / Math.max(1, n));
                let d = "";
                built.live.forEach((v, k) => { if (v)
                    d += `M${(x(k) - bw / 2).toFixed(1)},${(sy + stripH).toFixed(1)}v${(-(v / lmax) * stripH).toFixed(1)}h${bw.toFixed(2)}v${((v / lmax) * stripH).toFixed(1)}z`; });
                root.append(svg("path", { d, fill: "var(--r-live)", opacity: "0.6" }));
                const t = svg("text", { x: m.l - 8, y: sy + 10, "text-anchor": "end" });
                t.textContent = String(lmax);
                root.append(t);
            }
            // Time axis: one tick per hour on short ranges, per six hours on long ones.
            const hours = n / 60;
            const every = hours <= 8 ? 1 : hours <= 30 ? 3 : 6;
            built.minutes.forEach((mm, k) => {
                if (!mm.endsWith(":00"))
                    return;
                const h = Number(mm.slice(11, 13));
                if (h % every !== 0)
                    return;
                const t = svg("text", { x: x(k), y: H - 6, "text-anchor": "middle" });
                const label = `${(h % 12) || 12}${h < 12 ? "am" : "pm"}`;
                t.textContent = h === 0 && hours > 8 ? `${mm.slice(5, 10)}` : label;
                root.append(t);
            });
            // Events, labels alternating on two rows above the plot.
            const evs = run.events.filter((e) => e.at >= range.from && e.at <= range.to);
            // Each label takes the first of two rows where it does not overlap the
            // previous label; when neither row is free only the dashed line is drawn
            // (the event is still named in the hover tooltip).
            const rowEnd = [-Infinity, -Infinity];
            evs.forEach((e) => {
                const i = built.minutes.indexOf(e.at);
                if (i < 0)
                    return;
                const X = x(i);
                const right = X > W * 0.72;
                const wEst = e.label.length * 6.6 + 8;
                const span = right ? [X - wEst, X] : [X, X + wEst];
                const row = rowEnd.findIndex((end) => span[0] > end);
                const g = svg("g", { class: "ev" });
                const ly = m.t - 18 + Math.max(0, row) * 13;
                g.append(svg("line", { x1: X, x2: X, y1: row < 0 ? m.t : ly + 3, y2: m.t + ih + gap + stripH, stroke: "var(--r-text)", "stroke-dasharray": "2 3", opacity: "0.45" }));
                if (row >= 0) {
                    rowEnd[row] = span[1];
                    const t = svg("text", { x: X + (right ? -4 : 4), y: ly, "text-anchor": right ? "end" : "start", class: "halo" });
                    t.textContent = e.label;
                    g.append(t);
                }
                root.append(g);
            });
            const eventAt = new Map(evs.map((e) => [e.at, e.label]));
            // Hover: crosshair plus tooltip.
            const cross = svg("line", { y1: m.t, y2: m.t + ih + gap + stripH, stroke: "var(--r-text-2)", visibility: "hidden" });
            const hit = svg("rect", { x: m.l, y: m.t, width: iw, height: ih + gap + stripH, fill: "transparent" });
            root.append(cross, hit);
            plot.replaceChildren(root);
            const tip = el("div", { class: "retro-tip", hidden: "" });
            plot.append(tip);
            const show = (clientX) => {
                const r = plot.getBoundingClientRect();
                const px = clientX - r.left;
                const k = Math.max(0, Math.min(n - 1, Math.round(((px - m.l) / iw) * (n - 1))));
                if (!(n > 0))
                    return;
                cross.setAttribute("x1", x(k));
                cross.setAttribute("x2", x(k));
                cross.setAttribute("visibility", "visible");
                const rows = built.series.map((s, i) => [s.label, s.values[k], colorOf(i)]).reverse();
                const tbl = el("table");
                for (const [label, v, c] of rows) {
                    const tr = el("tr");
                    const sw = el("td");
                    sw.append(el("i", { class: "retro-sw", style: `background:${c}` }));
                    tr.append(sw, el("td", {}, label), el("td", { class: "n" }, fmt(v)));
                    tbl.append(tr);
                }
                const total = built.series.reduce((a, s) => a + s.values[k], 0);
                const head = el("div", { class: "t" }, `${built.minutes[k]} · ${fmt(total)}${built.live ? ` · ${built.live[k]} agents` : ""}`);
                const evLabel = eventAt.get(built.minutes[k]);
                tip.replaceChildren(head, ...(evLabel ? [el("div", {}, evLabel)] : []), tbl);
                tip.hidden = false;
                const tw = tip.offsetWidth;
                let left = x(k) + 12;
                if (left + tw > W - 4)
                    left = x(k) - 12 - tw;
                tip.style.left = `${Math.max(4, left)}px`;
                tip.style.top = `${m.t}px`;
            };
            hit.addEventListener("pointermove", (ev) => show(ev.clientX));
            hit.addEventListener("pointerleave", () => { tip.hidden = true; cross.setAttribute("visibility", "hidden"); });
        };
        new ResizeObserver(redraw).observe(plot);
    }
    async function exportStandalone(state, data) {
        const [css, modelJs, viewJs] = await Promise.all(["retro.css", "retro-model.js", "retro.js"].map((p) => fetch(p).then((r) => {
            if (!r.ok)
                throw new Error(`${p}: ${r.status}`);
            return r.text();
        })));
        const html = M.buildStandalone({
            title: data.run.title, css, modelJs, viewJs, run: data.run, csvText: data.csvText,
            params: { by: state.by, metric: state.metric, range: state.range },
        });
        const a = el("a", { href: URL.createObjectURL(new Blob([html], { type: "text/html" })), download: `${data.run.id}-spike.html` });
        document.body.append(a);
        a.click();
        a.remove();
    }
    let current;
    let loaded;
    function update(patch) {
        current = Object.assign({}, current, patch);
        if (!boot) {
            const u = new URL(location.href);
            for (const [k, v] of Object.entries(patch))
                u.searchParams.set(k, String(v));
            history.replaceState(null, "", u);
        }
        render(current, loaded);
    }
    load().then((data) => {
        loaded = data;
        const by = data.run.breakdowns[params.by] ? params.by : "model";
        const metric = params.metric === "cost" ? "cost" : "context";
        const range = data.run.ranges.some((r) => r.key === params.range) ? params.range : data.run.ranges[0].key;
        current = { by, metric, range };
        render(current, data);
    }).catch((e) => fail(`Could not load the retrospective: ${e.message}`));
}
