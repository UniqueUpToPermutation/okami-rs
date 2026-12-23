// @ts-check
// `npm test`: where a new Properties tab opens (propertiesPlacement.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { placement, focusGroupCommand } = require("../propertiesPlacement");

test("a tall editor gets Properties below it", () => {
  assert.strictEqual(placement({ width: 800, height: 1200 }), "below");
});

test("a wide one, a square one, or an unknown shape: beside", () => {
  assert.strictEqual(placement({ width: 1600, height: 900 }), "beside");
  assert.strictEqual(placement({ width: 900, height: 900 }), "beside");
  assert.strictEqual(placement(null), "beside");
});

test("groups are focused by VS Code's ordinal commands, up to eight", () => {
  assert.strictEqual(focusGroupCommand(1), "workbench.action.focusFirstEditorGroup");
  assert.strictEqual(focusGroupCommand(3), "workbench.action.focusThirdEditorGroup");
  assert.strictEqual(focusGroupCommand(9), null);
});
