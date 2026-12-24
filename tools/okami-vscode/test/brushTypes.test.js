// @ts-check
// `npm test`: the game's brush types, asked once per project (brushTypes.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { brushTypes, forget } = require("../brushTypes");

const RUN = { command: "x", args: [], cwd: "." };
const TYPES = [{ name: "collider", grid: "pixels", properties: {}, layer_fields: ["layers", "mask"] }];
const LAYERS = { names: ["level", "player"], hits: { level: ["player"], player: ["level"] } };

test("asked once, kept; told when it answers", async () => {
  forget();
  let asked = 0;
  const describe = async () => {
    asked++;
    return { types: TYPES, faceTypes: [{ name: "lamp", grid: "faces", properties: {} }], layers: LAYERS };
  };
  let told = 0;
  const first = brushTypes("p", RUN, () => told++, { describe });
  assert.deepStrictEqual(first.types, []);
  assert.match(first.note || "", /Reading/);
  brushTypes("p", RUN, () => told++, { describe });
  await new Promise((r) => setImmediate(r));
  assert.strictEqual(asked, 1);
  assert.strictEqual(told, 2, "each waiting view told once");
  assert.deepStrictEqual(brushTypes("p", RUN, () => {}, { describe }), { types: TYPES, faceTypes: [{ name: "lamp", grid: "faces", properties: {} }], note: null, layers: LAYERS });
  forget("p");
  brushTypes("p", RUN, () => {}, { describe });
  assert.strictEqual(asked, 2, "forgotten: asked again");
});

test("a failure is said, and not asked again at once", async () => {
  forget();
  let asked = 0;
  const describe = async () => {
    asked++;
    throw new Error("no sim module");
  };
  let again = null;
  brushTypes("q", RUN, () => {
    // As a view would: shown again when told.
    again = brushTypes("q", RUN, () => {}, { describe });
  }, { describe });
  await new Promise((r) => setImmediate(r));
  assert.strictEqual(asked, 1);
  assert.match(again ? again.note : "", /couldn't be read: no sim module/);
});
