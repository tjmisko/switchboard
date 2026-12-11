import test from "node:test";
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";

const here = import.meta.dirname;
const docs = fs.readFileSync(path.join(here, "..", "docs", "hooks.md"), "utf8");
const page = fs.readFileSync(path.join(here, "index.html"), "utf8");

// Guide subtab id for each column of the docs table.
const COLUMNS: Record<string, string> = {
  "Claude Code": "claude",
  "Codex": "codex",
  "pi": "pi",
  "opencode": "opencode",
  "report": "report",
};

type Mapping = Record<string, [string, string][]>;

function plain(cell: string): string {
  return cell
    .replace(/<[^>]+>/g, "")
    .replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&")
    .replace(/`/g, "")
    .replace(/,/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

function docsMapping(markdown: string): Mapping {
  const rows = markdown.split("\n").filter((line) => line.startsWith("|"));
  const cells = (line: string) => line.split("|").slice(1, -1).map((cell) => cell.trim());
  const header = cells(rows[0]);
  const mapping: Mapping = {};
  for (const name of header.slice(1)) mapping[COLUMNS[name] ?? name] = [];
  for (const row of rows.slice(2)) {
    const [neutral, ...native] = cells(row).map(plain);
    native.forEach((cell, i) => {
      if (cell === "—") return;
      mapping[COLUMNS[header[i + 1]] ?? header[i + 1]].push([neutral, cell]);
    });
  }
  return mapping;
}

function guideMapping(html: string): Mapping {
  const section = html.match(/<section id="hooks"[\s\S]*?<\/section>/);
  if (!section) return {};
  const mapping: Mapping = {};
  for (const panel of section[0].matchAll(/<div id="hooks-([a-z]+)" role="tabpanel"[\s\S]*?<\/div>/g)) {
    const rows = [...panel[0].matchAll(/<tr><td>([\s\S]*?)<\/td><td>([\s\S]*?)<\/td><\/tr>/g)];
    mapping[panel[1]] = rows.map((row) => [plain(row[1]), plain(row[2])]);
    // The report panel lists names that pass through unchanged.
    const names = [...panel[0].matchAll(/<li>([\s\S]*?)<\/li>/g)];
    for (const name of names) mapping[panel[1]].push([plain(name[1]), plain(name[1])]);
  }
  return mapping;
}

test("should list one guide subtab per harness column when docs/hooks.md names them", () => {
  assert.deepEqual(Object.keys(guideMapping(page)).sort(), Object.keys(docsMapping(docs)).sort());
});

test("should map the same neutral names to the same native events when the guide mirrors docs/hooks.md", () => {
  const expected = docsMapping(docs);
  const shown = guideMapping(page);
  for (const id of Object.keys(expected)) assert.deepEqual(shown[id], expected[id], id);
});

test("should read the docs table when it has the columns the guide expects", () => {
  const mapping = docsMapping(docs);
  assert.deepEqual(Object.keys(mapping).sort(), Object.values(COLUMNS).sort());
  assert.ok(mapping.claude.some(([neutral, native]) => neutral === "ToolStart" && native === "PreToolUse"));
  assert.ok(mapping.pi.some(([neutral, native]) => neutral === "SessionStart" && native === "session_start session_info_changed model_select"));
});

test("should catch a drift when the guide renames a native event", () => {
  const drifted = page.replace("<td><code>RunStart</code></td><td><code>UserPromptSubmit</code>", "<td><code>RunStart</code></td><td><code>PromptSubmit</code>");
  assert.throws(() => assert.deepEqual(guideMapping(drifted).claude, docsMapping(docs).claude));
});

test("should catch a drift when the guide drops a report name", () => {
  const drifted = page.replace("<li><code>Heartbeat</code></li>", "");
  assert.throws(() => assert.deepEqual(guideMapping(drifted).report, docsMapping(docs).report));
});

test("should catch a drift when the guide drops a row", () => {
  const drifted = page.replace(/<tr><td><code>Usage<\/code><\/td>[^\n]*\n/, "");
  assert.throws(() => assert.deepEqual(guideMapping(drifted).pi, docsMapping(docs).pi));
});
