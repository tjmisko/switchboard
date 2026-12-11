import test from "node:test";
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";
import { modelPrefixes, providerAdapter, providerIds } from "./providers.ts";
import { laneProvider, providerLabel, shortModel } from "./model.ts";

// index.html carries the guide, which documents each harness's evidence by name.
const PROVIDER_DOCS = new Set(["providers.ts", "index.html"]);
const EXTRA_TERMS = [/chatgpt/i, /\bgpt-/i, /herdr/i, /anthropic/i, /openai/i];

function sharedFiles(): string[] {
  return fs.readdirSync(import.meta.dirname)
    .filter((file) => /\.(ts|html)$/.test(file))
    .filter((file) => !file.endsWith(".test.ts") && !file.endsWith(".d.ts") && !PROVIDER_DOCS.has(file));
}

function token(word: string): RegExp {
  return new RegExp(`(?<![A-Za-z0-9_$])${word}(?![a-z0-9_])`);
}

function providerLeaks(source: string): string[] {
  const found: string[] = [];
  for (const id of providerIds()) {
    if (token(id).test(source)) found.push(id);
    const label = providerAdapter(id)!.label;
    if (token(label).test(source)) found.push(label);
  }
  for (const term of EXTRA_TERMS) {
    if (term.test(source)) found.push(term.source);
  }
  return found;
}

test("should keep provider names out of the shared modules when the adapter table covers them", () => {
  const files = sharedFiles();
  for (const file of ["app.ts", "backend.ts", "model.ts", "types.ts", "retro.ts", "retro-model.ts", "retro.html"]) {
    assert.ok(files.includes(file), `${file} is not scanned`);
  }
  for (const file of files) {
    const source = fs.readFileSync(path.join(import.meta.dirname, file), "utf8");
    assert.deepEqual(providerLeaks(source), [], `${file} names a provider`);
  }
});

test("should report a provider leak when shared code names one in any form", () => {
  const samples = [
    'if (lane.agent === "codex") {}',
    "const short = model.replace(/^claude-/, '');",
    "function codexChildSpans() {}",
    "const label = 'Claude';",
    "route === 'chatgpt_subscription'",
    "model.startsWith('gpt-5')",
    "const ClaudeLane = 1;",
    "if (agent == `pi`) {}",
  ];
  for (const sample of samples) {
    assert.ok(providerLeaks(sample).length > 0, sample);
  }
});

test("should report no provider leak when a word only contains a provider id", () => {
  const samples = ["ctx.arc(0, 0, 4, 0, 2 * Math.PI);", "const picked = pixel.pin;", "api.piece", "const precodex = 1;"];
  for (const sample of samples) {
    assert.deepEqual(providerLeaks(sample), [], sample);
  }
});

test("should find no adapter when the id is an object property rather than a provider", () => {
  for (const id of ["toString", "constructor", "__proto__", "", null, undefined]) {
    assert.equal(providerAdapter(id), undefined, String(id));
  }
});

test("should label and recognise every provider in the table when a lane names it", () => {
  for (const id of providerIds()) {
    assert.equal(laneProvider({ agent: id }), id);
    assert.equal(providerLabel(id), providerAdapter(id)!.label);
  }
});

test("should strip each provider's model prefix once when shortening a model name", () => {
  for (const prefix of modelPrefixes()) {
    assert.equal(shortModel(`${prefix}opus-5-5-20261201`), "opus-5-5");
    assert.equal(shortModel(`x-${prefix}y`), `x-${prefix}y`);
  }
});
