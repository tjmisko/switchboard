import test from "node:test";
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";

const here = import.meta.dirname;
const sources = fs.readdirSync(here)
  .filter((name) => name.endsWith(".ts") && !name.endsWith(".test.ts") && !name.endsWith(".d.ts"))
  .map((name) => name.slice(0, -3))
  .sort();
const compiled = fs.readdirSync(path.join(here, "dist"))
  .filter((name) => name.endsWith(".js"))
  .map((name) => name.slice(0, -3))
  .sort();

test("should keep one compiled script per source when dist is committed", () => {
  assert.deepEqual(compiled, sources);
});

test("should not leave hand-written scripts beside the sources when the page is TypeScript", () => {
  const scripts = fs.readdirSync(here).filter((name) => /\.(js|mjs|cjs)$/.test(name));
  assert.deepEqual(scripts, []);
});

test("should load the pages as modules when the scripts are compiled", () => {
  for (const [page, entry] of [["index.html", "app.js"], ["retro.html", "retro.js"]]) {
    const html = fs.readFileSync(path.join(here, page), "utf8");
    const scripts = [...html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/g)];
    assert.deepEqual(scripts.map((m) => m[1]), [entry], page);
    assert.match(html, new RegExp(`<script type="module" src="${entry}">`), page);
  }
});
