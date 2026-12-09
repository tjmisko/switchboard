import test from "node:test";
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";
import * as vm from "node:vm";
import {
  parseCSV, buildSeries, stack, niceMax, fmtTokens, fmtUSD, totals, peak, escapeForScript, buildStandalone, inlineModules,
} from "./retro-model.ts";
import type { ParsedCSV, RetroRun } from "./retro-model.ts";

const RUN = {
  live: { columns: ["live_concurrent", "live_s4"] },
  breakdowns: {
    model: {
      file: "model",
      series: [
        { key: "opus", label: "Opus", context: ["opus:context"] },
        { key: "fable", label: "Fable", context: ["fable:context"] },
      ],
      cost: { column: "usd", split: false },
    },
    phase: {
      file: "phase",
      series: [
        { key: "edit", label: "Edit", context: ["edit:context"], usd: ["edit:usd"] },
        { key: "other", label: "Other", context: ["a:context", "b:context"], usd: ["a:usd", "b:usd"] },
      ],
      cost: { split: true },
    },
  },
};

const MODEL_CSV = [
  "minute_local,live_concurrent,live_s4,opus:context,fable:context,usd",
  "2026-11-27 13:00,1,1,100,10,0.5",
  "2026-11-27 13:01,0,5,300,0,1.25",
  "2026-11-27 13:02,0,0,0,0,0",
].join("\n");
const PHASE_CSV = [
  "minute_local,edit:context,a:context,b:context,edit:usd,a:usd,b:usd",
  "2026-11-27 13:00,7,1,2,0.1,0.01,0.02",
  "2026-11-27 13:01,0,0,0,0,0,0",
  "2026-11-27 13:02,4,,3,0.2,,0.03",
].join("\n");

function csvs() {
  return { model: parseCSV(MODEL_CSV), phase: parseCSV(PHASE_CSV) };
}

test("should parse a header and pad short rows when cells are missing", () => {
  const { header, rows } = parseCSV("a,b,c\n1,2\n\n3,4,5\n");
  assert.deepEqual(header, ["a", "b", "c"]);
  assert.equal(rows.length, 2);
  assert.deepEqual(rows[0], { a: "1", b: "2", c: "" });
});

test("should return no rows when the csv is empty or blank", () => {
  assert.deepEqual(parseCSV(""), { header: [], rows: [] });
  assert.deepEqual(parseCSV("\n\n"), { header: [], rows: [] });
  assert.deepEqual(parseCSV(null), { header: [], rows: [] });
});

test("should build one series per model with the live strip when breaking down by model", () => {
  const b = buildSeries(RUN, "model", "context", null, csvs());
  assert.deepEqual(b.minutes, ["2026-11-27 13:00", "2026-11-27 13:01", "2026-11-27 13:02"]);
  assert.deepEqual(b.series.map((s) => s.key), ["opus", "fable"]);
  assert.deepEqual(b.series[0].values, [100, 300, 0]);
  assert.deepEqual(b.live, [2, 5, 0]);
});

test("should fold several columns into one series and treat blank cells as zero", () => {
  const b = buildSeries(RUN, "phase", "context", null, csvs());
  assert.deepEqual(b.series[1].values, [3, 0, 3]);
});

test("should fall back to one total cost series when the breakdown cannot split cost", () => {
  const b = buildSeries(RUN, "model", "cost", null, csvs());
  assert.equal(b.series.length, 1);
  assert.equal(b.series[0].key, "all");
  assert.deepEqual(b.series[0].values, [0.5, 1.25, 0]);
});

test("should split cost per series when the breakdown has usd columns", () => {
  const b = buildSeries(RUN, "phase", "cost", null, csvs());
  assert.deepEqual(b.series[0].values, [0.1, 0, 0.2]);
});

test("should keep only minutes inside the range, both ends inclusive", () => {
  const b = buildSeries(RUN, "model", "context", { from: "2026-11-27 13:01", to: "2026-11-27 13:02" }, csvs());
  assert.deepEqual(b.minutes, ["2026-11-27 13:01", "2026-11-27 13:02"]);
  assert.deepEqual(b.live, [5, 0]);
});

test("should return empty series when the range holds no minutes", () => {
  const b = buildSeries(RUN, "model", "context", { from: "2030-01-01 00:00", to: "2030-01-01 01:00" }, csvs());
  assert.deepEqual(b.minutes, []);
  assert.deepEqual(b.series[0].values, []);
  assert.equal(peak(b), null);
});

test("should throw when the breakdown or its csv is unknown", () => {
  assert.throws(() => buildSeries(RUN, "nope", "context", null, csvs()), /unknown breakdown/);
  assert.throws(() => buildSeries(RUN, "phase", "context", null, { model: parseCSV(MODEL_CSV) }), /missing csv/);
});

test("should leave the live strip null when the run has no model csv", () => {
  const b = buildSeries(RUN, "phase", "context", null, { phase: parseCSV(PHASE_CSV) });
  assert.equal(b.live, null);
});

test("should stack series so the first sits on the baseline", () => {
  const st = stack([{ key: "a", label: "A", values: [1, 2] }, { key: "b", label: "B", values: [3, 4] }]);
  assert.deepEqual(st[0].lo, [0, 0]);
  assert.deepEqual(st[0].hi, [1, 2]);
  assert.deepEqual(st[1].lo, [1, 2]);
  assert.deepEqual(st[1].hi, [4, 6]);
  assert.deepEqual(stack([]), []);
});

test("should round a maximum up to a nice value with at most five intervals", () => {
  for (const v of [0.3, 1, 7, 12, 99, 101, 675e6, 81.76e6]) {
    const { max, step } = niceMax(v);
    assert.ok(max >= v, `${max} >= ${v}`);
    assert.ok(max / step <= 5 + 1e-9, `${max}/${step}`);
    assert.ok(max < v * 5 + 1, `${max} not far above ${v}`);
  }
  assert.deepEqual(niceMax(0), { max: 1, step: 1 });
  assert.deepEqual(niceMax(-3), { max: 1, step: 1 });
  assert.deepEqual(niceMax(NaN), { max: 1, step: 1 });
});

test("should format tokens and dollars compactly", () => {
  assert.equal(fmtTokens(950), "950");
  assert.equal(fmtTokens(81_760_000), "82M");
  assert.equal(fmtTokens(3_090_000_000), "3.1B");
  assert.equal(fmtUSD(1135.67), "$1,136");
  assert.equal(fmtUSD(2.5), "$2.50");
});

test("should total each series and find the peak minute", () => {
  const b = buildSeries(RUN, "model", "context", null, csvs());
  assert.deepEqual(totals(b).map((t) => t.total), [400, 10]);
  assert.deepEqual(peak(b), { index: 1, minute: "2026-11-27 13:01", total: 300 });
});

test("should neutralise closing tags when text is inlined into a script", () => {
  const out = escapeForScript("a</script><script>alert(1)</script></STYLE><!--");
  assert.ok(!/<\/script/i.test(out));
  assert.ok(!/<\/style/i.test(out));
  assert.ok(!out.includes("<!--"));
});

test("should build a standalone page that needs no network and boots in embed mode", () => {
  const html = buildStandalone({
    title: "Spike <test> & co",
    css: "body{color:red}</style><b>",
    modelJs: "export function m() {}\n",
    viewJs: "import * as M from \"./retro-model.js\";\nvar v='</script>';",
    run: { id: "x" } as RetroRun,
    csvText: { model: MODEL_CSV },
    params: { by: "phase" },
  });
  assert.ok(html.startsWith("<!doctype html>"));
  assert.ok(html.includes("<title>Spike &lt;test> &amp; co</title>"));
  assert.equal((html.match(/<\/script>/g) || []).length, 2, "only the boot and module script closers survive");
  assert.equal((html.match(/<\/style>/g) || []).length, 1);
  assert.ok(!/\b(src|href)=/.test(html), "no external references");
  const boot = JSON.parse(html.match(/window\.RETRO_BOOT=(.*?);<\/script>/)![1].replace(/<\\\//g, "</"));
  assert.equal(boot.params.embed, "1");
  assert.equal(boot.params.by, "phase");
  assert.equal(boot.csvText.model, MODEL_CSV);
});

test("should accept the shipped run descriptor and its csv columns", () => {
  const dir = path.join(import.meta.dirname, "retro");
  const run: RetroRun = JSON.parse(fs.readFileSync(path.join(dir, "example.json"), "utf8"));
  const files: Record<string, ParsedCSV> = {};
  for (const [k, rel] of Object.entries(run.csv)) {
    files[k] = parseCSV(fs.readFileSync(path.join(import.meta.dirname, rel), "utf8"));
  }
  for (const [key, b] of Object.entries(run.breakdowns)) {
    const header = new Set(files[b.file].header);
    for (const s of b.series) {
      for (const c of [...(s.context || []), ...(s.usd || [])]) assert.ok(header.has(c), `${key}/${s.key}: column ${c}`);
    }
    assert.ok(b.series.length <= 8, `${key}: at most eight categorical slots`);
  }
  for (const c of run.live?.columns || []) assert.ok(files.model.header.includes(c), `live column ${c}`);
  for (const r of run.ranges) assert.ok(r.from < r.to, r.key);
  const spike = buildSeries(run, "model", "context", run.ranges[0], files);
  const p = peak(spike);
  assert.ok(p && p.total > 50e6, "the spike range holds the peak minute");
  assert.ok(Math.max(...(spike.live || [])) >= 40, "the live strip counts the agents");
});

const moduleScript = (html: string) => {
  const found = html.match(/<script type="module">([\s\S]*?)<\/script>/);
  assert.ok(found, "the page carries one module script");
  return found[1].replace(/<\\\//g, "</");
};

test("should inline the compiled model and view as one module when exporting the page", () => {
  const dist = (name: string) => fs.readFileSync(path.join(import.meta.dirname, "dist", name), "utf8");
  const html = buildStandalone({
    title: "t", css: "", modelJs: dist("retro-model.js"), viewJs: dist("retro.js"),
    run: { id: "x" } as RetroRun, csvText: {},
  });
  const code = moduleScript(html);
  assert.doesNotMatch(code, /^\s*(import|export)\b/m);
  assert.match(code, /^const M = \(\(\) => \{/);
  assert.match(code, /return \{ [^}]*\bbuildSeries\b[^}]*\};/);
  new vm.Script(code);
});

test("should keep the view after the model when inlining modules", () => {
  const code = inlineModules("export function a() {}\nexport const b = 2;\n", "import * as M from \"./retro-model.js\";\nM.a();\n");
  assert.equal(code, "const M = (() => {\nfunction a() {}\nconst b = 2;\n\nreturn { a, b };\n})();\nM.a();\n");
});

test("should refuse to inline a view when it does not import the model as M", () => {
  assert.throws(() => inlineModules("export function a() {}\n", "import { a } from \"./retro-model.js\";\n"), /import the model as M/);
});

test("should refuse to inline a model when it imports another module", () => {
  assert.throws(() => inlineModules("import { x } from \"./other.js\";\nexport function a() {}\n", "import * as M from \"./retro-model.js\";\n"), /must not import/);
});
