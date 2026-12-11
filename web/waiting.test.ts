import test from "node:test";
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";

const read = (name: string) => fs.readFileSync(path.join(import.meta.dirname, name), "utf8");

const palette = () => {
  const block = read("app.ts").match(/const STATUS_COLORS(?:: [^=]+)? = \{([^}]*)\}/)![1];
  return Object.fromEntries([...block.matchAll(/(\w+):\s*"(#[0-9a-fA-F]{6})"/g)].map((m) => [m[1], m[2].toLowerCase()]));
};

test("should draw waiting in the working colour and scheduled in the idle colour when painting the timeline", () => {
  const colors = palette();
  assert.equal(colors.waiting, colors.working);
  assert.equal(colors.scheduled, colors.idle);
  assert.equal(colors.limited, colors.idle);
});

test("should not use purple for any status or a waiting variable when styling", () => {
  assert.ok(!Object.values(palette()).includes("#a371f7"));
  assert.doesNotMatch(read("style.css"), /--c-waiting/);
  assert.doesNotMatch(read("index.html"), /--c-waiting/);
});

test("should list waiting with working and scheduled with idle when ordering the status key", () => {
  const order = read("app.ts").match(/const STATUS_ORDER(?:: [^=]+)? = \[([^\]]*)\]/)![1];
  const names = order.split(",").map((s) => s.trim().replace(/"/g, ""));
  assert.ok(names.indexOf("waiting") > names.indexOf("dormant"));
  assert.ok(names.indexOf("waiting") < names.indexOf("idle"));
  assert.equal(names.indexOf("scheduled"), names.indexOf("idle") + 1);
});

test("should describe waiting and scheduled in one row each under their colours when showing the guide", () => {
  const html = read("index.html");
  const status = html.slice(html.indexOf('id="status"'), html.indexOf('id="sessions"'));
  assert.match(status, /var\(--c-working\);opacity:\.6"><\/span>Waiting<\/td>/);
  assert.match(status, /var\(--c-idle\)"><\/span>Scheduled<\/td>/);
  assert.equal((status.match(/<\/span>Waiting<\/td>/g) || []).length, 1);
  assert.equal((status.match(/<\/span>Scheduled<\/td>/g) || []).length, 1);
});

test("should rank waiting then scheduled after limited and before idle when showing the precedence ladder", () => {
  const html = read("index.html");
  const status = html.slice(html.indexOf('id="status"'), html.indexOf('id="sessions"'));
  const ladder = status.slice(status.indexOf('class="ladder"'), status.indexOf('class="notes"'));
  const waiting = ladder.indexOf(">Waiting<"), scheduled = ladder.indexOf(">Scheduled<");
  assert.ok(ladder.indexOf(">Limited<") < waiting);
  assert.ok(waiting < scheduled && scheduled < ladder.lastIndexOf(">Idle<"));
  const numbers = [...ladder.matchAll(/<span class="n">(\d+)<\/span>/g)].map((m) => Number(m[1]));
  assert.deepEqual(numbers, numbers.map((_, i) => i + 1));
});

test("should not draw task lanes under a session when the timeline carries tasks", () => {
  const app = read("app.ts");
  assert.doesNotMatch(app, /task-bar/);
  assert.doesNotMatch(app, /lane\.tasks/);
});

test("should say waiting is aloft and scheduled is not when defining aloft", () => {
  const html = read("index.html");
  assert.match(html, /Waiting counts as aloft, like a tool wait; Scheduled does not/);
});

test("the guide has no paragraph about waiting beyond its one-line rows", () => {
  const html = read("index.html");
  const status = html.slice(html.indexOf('id="status"'), html.indexOf('id="sessions"'));
  assert.equal((status.match(/<p /g) || []).length, 1);
});
