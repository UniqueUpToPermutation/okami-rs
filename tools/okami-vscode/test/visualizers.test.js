// @ts-check
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const { ALL, Visualizers } = require("../visualizers");

function store(/** @type {any} */ saved) {
  const values = new Map([["okami.visualizers", saved]]);
  return { values, get: (/** @type {string} */ k) => values.get(k), update: (/** @type {string} */ k, /** @type {any} */ v) => values.set(k, v) };
}

function session(hello = true, connected = true) {
  const sent = /** @type {any[]} */ ([]);
  return { connected, hello: hello ? {} : null, sent, send: (/** @type {any} */ m) => sent.push(m) };
}

test("what's on is remembered, and told to every okami connected", () => {
  const kept = store(undefined);
  const [game, early, gone] = [session(), session(false), session(true, false)];
  const visualizers = new Visualizers(kept, () => [game, early, gone]);
  visualizers.turn("navigation", true);
  visualizers.turn("colliders", true);
  visualizers.turn("navigation", false);
  assert.deepEqual(game.sent.map((m) => m.shown), [["navigation"], ["navigation", "colliders"], ["colliders"]]);
  assert.equal(game.sent[0].type, "visualizers");
  // Not before its hello (it's told then), nor once gone.
  assert.deepEqual([early.sent, gone.sent], [[], []]);
  visualizers.tell(early);
  assert.deepEqual(early.sent, [{ type: "visualizers", shown: ["colliders"] }]);
  // The next window starts with them; a name there isn't any more is dropped.
  assert.deepEqual([...new Visualizers(kept, () => []).on], ["colliders"]);
  assert.deepEqual([...new Visualizers(store(["gone", "bounds"]), () => []).on], ["bounds"]);
});

test("the names are okami's", () => {
  const path = require("node:path").join(__dirname, "../../../crates/okami-vscode/src/visualizers.rs");
  const rust = require("node:fs").readFileSync(path, "utf8");
  const names = [...rust.matchAll(/pub const [A-Z_]+: &str = "(\w+)"/g)].map((m) => m[1]);
  assert.deepEqual(ALL.map((v) => v.name), names);
});
