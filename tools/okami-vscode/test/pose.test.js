// @ts-check
// pose.js: a Transform track sampled as okami-animation plays it. The file
// holds what it plays at some times; okami-animation's own test checks it too.

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("fs");
const path = require("path");
const { samplePart, quat, degrees } = require("../pose");
const { tracks, animations } = require("../sceneText");

const text = fs.readFileSync(path.join(__dirname, "poses.scene.toml"), "utf8");

for (const { name, length, loop } of animations(text)) {
  test(`${name}: sampled as okami-animation does`, () => {
    const [track, want] = ["track", "want"].map((e) => tracks(text).find((t) => t.animation === name && t.entity === e)?.keys || []);
    assert.ok(track.length && want.length);
    for (const key of want) {
      const at = (/** @type {any} */ part) => /** @type {any} */ (samplePart(/** @type {any} */ (track), part, key.time, loop ? length : null));
      const near = (/** @type {any} */ got, /** @type {any} */ wanted, /** @type {string} */ what) => {
        const [a, b] = [got, wanted].map((v) => (Array.isArray(v) ? v : [v]));
        assert.ok(a.length === b.length && a.every((x, i) => Math.abs(x - b[i]) < 1e-3), `${what} at ${key.time}s: ${a}, not ${b}`);
      };
      near(at("translation"), key.translation, "translation");
      near(at("scale"), key.scale, "scale");
      const [a, b] = [quat(at("rotation_degrees")), quat(key.rotation_degrees || [])];
      assert.ok(Math.abs(a.reduce((sum, x, i) => sum + x * b[i], 0)) > 1 - 1e-6, `rotation at ${key.time}s: ${at("rotation_degrees")}, not ${key.rotation_degrees}`);
    }
  });
}

test("a part no key has; degrees and back, straight up too", () => {
  assert.equal(samplePart([{ time: 0, scale: 1 }], "translation", 0), undefined);
  for (const d of [[10, 20, 30], [-170, 80, 95], [40, 90, 0], [40, -90, 0], [15, 90, 25]]) {
    const [a, b] = [quat(d), quat(degrees(quat(d)))];
    assert.ok(Math.abs(a.reduce((sum, x, i) => sum + x * b[i], 0)) > 1 - 1e-9, `${d}: ${degrees(quat(d))}`);
  }
});
