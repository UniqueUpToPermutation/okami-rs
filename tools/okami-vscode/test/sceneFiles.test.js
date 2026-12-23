// @ts-check
// `npm test`: what scene files are called (sceneFiles.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { isScene, sceneStem, isPrefab } = require("../sceneFiles");

test("scenes and prefabs are scene files, any case; others aren't", () => {
  assert.ok(isScene("scenes/level.scene.toml") && isScene("props/Crate.PREFAB.toml"));
  assert.ok(!isScene("rock.gen.toml") && !isScene("prefab.toml.bak") && !isScene("scene.toml.txt"));
  assert.ok(isPrefab("a/b.prefab.toml") && !isPrefab("a/b.scene.toml"));
});

test("a scene's stem is its name without the suffix", () => {
  assert.strictEqual(sceneStem("/p/content/scenes/level.scene.toml"), "level");
  assert.strictEqual(sceneStem("props\\\\crate.prefab.toml"), "crate");
  assert.strictEqual(sceneStem("notes.txt"), "notes.txt");
});
