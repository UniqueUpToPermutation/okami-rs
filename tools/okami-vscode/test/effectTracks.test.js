// @ts-check
// `npm test`: which particle effect the Timeline shows (effectTracks.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const effects = require("../effectTracks");

const effect = (/** @type {string} */ output) => ({ file: "a.particles.toml", output, text: "", tracks: [], edit: () => {}, history: () => {} });

test("the Timeline shows the last inspector's effect until it goes", () => {
  let told = 0;
  const following = effects.onDidChange(() => told++);
  const [a, b] = [{}, {}];
  assert.strictEqual(effects.current(), null);
  effects.show(a, effect("a.particles"));
  effects.show(b, effect("b.particles"));
  // One that isn't shown changes, or closes: nothing to tell.
  effects.update(a, effect("a.other"));
  effects.leave(a);
  assert.deepStrictEqual([effects.current()?.output, told], ["b.particles", 2]);
  effects.update(b, effect("b.other"));
  assert.deepStrictEqual([effects.current()?.output, told], ["b.other", 3]);
  // A scene editor comes in front, twice.
  effects.leave();
  effects.leave();
  assert.deepStrictEqual([effects.current(), told], [null, 4]);
  following.dispose();
  effects.show(a, effect("a.particles"));
  assert.strictEqual(told, 4);
  effects.leave();
});
