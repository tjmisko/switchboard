"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const read = (name) => fs.readFileSync(path.join(__dirname, name), "utf8");

test("the waiting colour matches between the stylesheet and the timeline palette", () => {
  const css = read("style.css").match(/--c-waiting:\s*(#[0-9a-fA-F]{6})/);
  const app = read("app.js").match(/STATUS_COLORS = \{[^}]*waiting:\s*"(#[0-9a-fA-F]{6})"/);
  assert.ok(css && app);
  assert.equal(css[1].toLowerCase(), app[1].toLowerCase());
});

test("the status key and its order list waiting between delegating and idle", () => {
  const order = read("app.js").match(/const STATUS_ORDER = \[([^\]]*)\]/)[1];
  const names = order.split(",").map((s) => s.trim().replace(/"/g, ""));
  assert.ok(names.indexOf("waiting") > names.indexOf("dormant"));
  assert.ok(names.indexOf("waiting") < names.indexOf("idle"));
});

test("the guide lists waiting in the status list and the precedence ladder before idle", () => {
  const html = read("index.html");
  const status = html.slice(html.indexOf('id="status"'), html.indexOf('id="sessions"'));
  assert.match(status, /var\(--c-waiting\)"><\/span>Waiting<\/td>/);
  const ladder = status.slice(status.indexOf('class="ladder"'), status.indexOf('class="notes"'));
  assert.ok(ladder.indexOf("Waiting") > 0 && ladder.indexOf("Waiting") < ladder.lastIndexOf(">Idle<"));
  assert.ok(ladder.indexOf(">Limited<") < ladder.indexOf("Waiting"));
});

test("should not draw task lanes under a session when the timeline carries tasks", () => {
  const app = read("app.js");
  assert.doesNotMatch(app, /task-bar/);
  assert.doesNotMatch(app, /lane\.tasks/);
});

test("the guide says waiting is not aloft", () => {
  const html = read("index.html");
  assert.match(html, /Waiting is between turns, so it is not aloft/);
});

test("the guide has no paragraph about waiting beyond its one-line rows", () => {
  const html = read("index.html");
  const status = html.slice(html.indexOf('id="status"'), html.indexOf('id="sessions"'));
  assert.equal((status.match(/<p /g) || []).length, 1);
});
