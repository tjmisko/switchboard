export interface RetroSeries {
  key: string;
  label: string;
  context: string[];
  usd?: string[];
}

export interface RetroBreakdown {
  label: string;
  file: string;
  note?: string;
  series: RetroSeries[];
  cost?: { column?: string; split?: boolean };
}

export interface RetroRange {
  key: string;
  label: string;
  from: string;
  to: string;
}

export interface RetroRun {
  id: string;
  title: string;
  subtitle: string;
  source: string;
  timezone: string;
  csv: Record<string, string>;
  live?: { columns?: string[]; label?: string };
  breakdowns: Record<string, RetroBreakdown>;
  ranges: RetroRange[];
  events: { at: string; label: string }[];
}

export interface SeriesSource {
  breakdowns: Record<string, Pick<RetroBreakdown, "file" | "series" | "cost">>;
  live?: RetroRun["live"];
}

export type Row = Record<string, string>;

export interface ParsedCSV {
  header: string[];
  rows: Row[];
}

export interface Built {
  minutes: string[];
  series: { key: string; label: string; values: number[] }[];
  live: number[] | null;
}

export interface Band {
  key: string;
  label: string;
  lo: number[];
  hi: number[];
}

export interface StandaloneParts {
  title: string;
  css: string;
  modelJs: string;
  viewJs: string;
  run: RetroRun;
  csvText: Record<string, string>;
  params?: Record<string, string>;
}

// Pure model for the retrospective spike chart (retro.html). No DOM: it parses
// the run's CSVs, folds columns into the series a breakdown names, cuts a time

// parseCSV reads the simple CSVs the retrospective tools write: a header row,
// comma-separated cells, no quoting (the tools never emit commas inside cells).
// Blank lines are skipped; a short row is padded with "" so every row has every
// column; numeric-looking cells stay strings until a series reads them.
export function parseCSV(text: unknown): ParsedCSV {
  const lines = String(text || "").split(/\r?\n/).filter((l) => l.trim() !== "");
  if (lines.length === 0) return { header: [], rows: [] };
  const header = lines[0].split(",");
  const rows = lines.slice(1).map((line) => {
    const cells = line.split(",");
    const row: Row = {};
    header.forEach((h, i) => { row[h] = cells[i] === undefined ? "" : cells[i]; });
    return row;
  });
  return { header, rows };
}

function num(v: unknown): number {
  const n = Number(v);
  return Number.isFinite(n) ? n : 0;
}

function sumCols(row: Row, cols: string[] | undefined): number {
  let s = 0;
  for (const c of cols || []) s += num(row[c]);
  return s;
}

// minuteKey picks the local-minute column a run's CSV is keyed by.
function minuteKey(row: Row): string {
  return row.minute_local !== undefined ? row.minute_local : row.minute;
}

// buildSeries turns a parsed CSV into the series one breakdown and metric ask
// for, over [from, to] inclusive (local-minute strings compare lexically).
// metric "context" is tokens per minute; "cost" is list USD per minute. When a
// breakdown cannot split cost (cost.split false), cost is one "All" series.
// The live-agent strip sums run.live.columns of the model CSV, when present.
export function buildSeries(run: SeriesSource, breakdownKey: string, metric: string, range: { from: string; to: string } | null | undefined, csvByFile: Record<string, ParsedCSV>): Built {
  const b = run.breakdowns[breakdownKey];
  if (!b) throw new Error(`unknown breakdown ${breakdownKey}`);
  const data = csvByFile[b.file];
  if (!data) throw new Error(`missing csv ${b.file}`);
  const inRange = (m: string) => (!range || (m >= range.from && m <= range.to));
  const rows = data.rows.filter((r) => inRange(minuteKey(r)));
  const minutes = rows.map(minuteKey);
  let defs: { key: string; label: string; cols: string[] | undefined }[];
  if (metric === "cost" && !(b.cost && b.cost.split)) {
    defs = [{ key: "all", label: "All models", cols: [b.cost && b.cost.column ? b.cost.column : "usd"] }];
  } else {
    defs = b.series.map((s) => ({ key: s.key, label: s.label, cols: metric === "cost" ? s.usd : s.context }));
  }
  const series = defs.map((d) => ({ key: d.key, label: d.label, values: rows.map((r) => sumCols(r, d.cols)) }));
  const liveData = csvByFile.model;
  let live: number[] | null = null;
  if (liveData && run.live) {
    const cols = run.live.columns || [];
    const byMinute = new Map(liveData.rows.map((r) => [minuteKey(r), sumCols(r, cols)]));
    live = minutes.map((m) => byMinute.get(m) || 0);
  }
  return { minutes, series, live };
}

// stack returns cumulative [lo, hi] bands per series in the given order, so the
// first series sits on the baseline.
export function stack(series: Built["series"]): Band[] {
  const n = series.length ? series[0].values.length : 0;
  const base = new Array(n).fill(0);
  return series.map((s) => {
    const lo = base.slice();
    for (let i = 0; i < n; i++) base[i] += s.values[i];
    return { key: s.key, label: s.label, lo, hi: base.slice() };
  });
}

// niceMax rounds a positive maximum up to 1, 2 or 5 times a power of ten, and
// returns the tick step that divides it into at most five intervals.
export function niceMax(max: number): { max: number; step: number } {
  if (!(max > 0)) return { max: 1, step: 1 };
  const p = Math.pow(10, Math.floor(Math.log10(max)));
  for (const m of [1, 2, 2.5, 5, 10]) {
    if (m * p >= max) {
      const top = m * p;
      const step = top / (m === 2.5 ? 5 : m === 1 || m === 10 ? 5 : m === 2 ? 4 : 5);
      return { max: top, step };
    }
  }
  return { max: 10 * p, step: 2 * p };
}

export function fmtTokens(v: number): string {
  if (v >= 1e9) return `${(v / 1e9).toFixed(v >= 1e10 ? 0 : 1)}B`;
  if (v >= 1e6) return `${(v / 1e6).toFixed(v >= 1e7 ? 0 : 1)}M`;
  if (v >= 1e3) return `${Math.round(v / 1e3)}k`;
  return String(Math.round(v));
}

export function fmtUSD(v: number): string {
  if (v >= 100) return `$${Math.round(v).toLocaleString("en-US")}`;
  return `$${v.toFixed(2)}`;
}

// totals sums each series over the range.
export function totals(built: Built): { key: string; label: string; total: number }[] {
  return built.series.map((s) => ({ key: s.key, label: s.label, total: s.values.reduce((a, b) => a + b, 0) }));
}

// peak finds the minute with the largest stacked total.
export function peak(built: Built): { index: number; minute: string; total: number } | null {
  let best = -1;
  let at = -1;
  for (let i = 0; i < built.minutes.length; i++) {
    let t = 0;
    for (const s of built.series) t += s.values[i];
    if (t > best) { best = t; at = i; }
  }
  return at < 0 ? null : { index: at, minute: built.minutes[at], total: best };
}

// escapeForScript keeps embedded text from closing the <script> or <style>
// element it is inlined into.
export function escapeForScript(text: unknown): string {
  return String(text).replace(/<\/(script|style)/gi, "<\\/$1").replace(/<!--/g, "<\\!--");
}

const MODEL_IMPORT = /^import \* as M from "\.\/retro-model\.(?:js|ts)";\r?\n/m;

export function inlineModules(modelJs: string, viewJs: string): string {
  if (!MODEL_IMPORT.test(viewJs)) throw new Error("the retro view must import the model as M");
  const names: string[] = [];
  const body = modelJs
    .replace(/^export (function|const|let|class) ([A-Za-z_$][\w$]*)/gm, (_, kind: string, name: string) => {
      names.push(name);
      return `${kind} ${name}`;
    })
    .replace(/^export \{\s*\};?[ \t]*$/gm, "");
  if (/^\s*(import|export)\b/m.test(body)) throw new Error("the retro model must not import or re-export");
  return `const M = (() => {\n${body}\nreturn { ${names.join(", ")} };\n})();\n${viewJs.replace(MODEL_IMPORT, "")}`;
}

// buildStandalone returns one self-contained HTML document: the stylesheet,
// both scripts and every CSV inlined, the page forced into embed mode. It needs
// no server and makes no request, so it can be dropped into any iframe or
// opened from disk.
export function buildStandalone(parts: StandaloneParts): string {
  const { title, css, modelJs, viewJs, run, csvText, params } = parts;
  const boot = { run, csvText, params: Object.assign({ embed: "1" }, params || {}) };
  return [
    "<!doctype html>",
    '<html lang="en">',
    "<head>",
    '<meta charset="utf-8">',
    '<meta name="viewport" content="width=device-width, initial-scale=1">',
    '<meta name="color-scheme" content="light dark">',
    `<title>${String(title).replace(/[<&]/g, (c) => (c === "<" ? "&lt;" : "&amp;"))}</title>`,
    `<style>${escapeForScript(css)}</style>`,
    "</head>",
    '<body class="retro-body retro-embed">',
    '<main id="retro"></main>',
    `<script>window.RETRO_BOOT=${escapeForScript(JSON.stringify(boot))};</script>`,
    `<script type="module">${escapeForScript(inlineModules(modelJs, viewJs))}</script>`,
    "</body>",
    "</html>",
    "",
  ].join("\n");
}
