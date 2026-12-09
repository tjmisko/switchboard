import test from "node:test";
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";
import { modelPrefixes, providerAdapter, providerIds } from "./providers.ts";
import { laneProvider, providerLabel, shortModel } from "./model.ts";

const SHARED = ["app.ts", "backend.ts", "model.ts", "types.ts", "retro.ts", "retro-model.ts"];

test("should keep provider names out of the shared modules when the adapter table covers them", () => {
  for (const file of SHARED) {
    const source = fs.readFileSync(path.join(import.meta.dirname, file), "utf8");
    for (const id of providerIds()) {
      const adapter = providerAdapter(id)!;
      assert.doesNotMatch(source, new RegExp(`["'\`]${id}["'\`-]`), `${file} names ${id}`);
      assert.doesNotMatch(source, new RegExp(`\\b${adapter.label}\\b`), `${file} names ${adapter.label}`);
    }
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
