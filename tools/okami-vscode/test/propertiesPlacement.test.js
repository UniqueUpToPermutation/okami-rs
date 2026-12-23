// @ts-check
// `npm test`: where a new Properties tab opens (propertiesPlacement.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { placement } = require("../propertiesPlacement");

test("a tall lone editor gets Properties below it", () => {
  assert.strictEqual(placement(1, { width: 800, height: 1200 }), "below");
});

test("a wide one, a square one, or an unknown shape: beside", () => {
  assert.strictEqual(placement(1, { width: 1600, height: 900 }), "beside");
  assert.strictEqual(placement(1, { width: 900, height: 900 }), "beside");
  assert.strictEqual(placement(1, null), "beside");
});

test("with groups already open, beside (VS Code's next group)", () => {
  assert.strictEqual(placement(2, { width: 800, height: 1200 }), "beside");
});
