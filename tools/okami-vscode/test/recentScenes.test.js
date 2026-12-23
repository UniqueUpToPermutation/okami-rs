// @ts-check
// `npm test`: the recent scenes' list (recentScenes.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { remember, items } = require("../recentScenes");

test("the newest first, once each, at most so many", () => {
  let list = remember([], "/p/a.scene.toml");
  list = remember(list, "/p/b.scene.toml");
  list = remember(list, "/p/a.scene.toml");
  assert.deepStrictEqual(list, ["/p/a.scene.toml", "/p/b.scene.toml"]);
  assert.strictEqual(remember(["1", "2", "3"], "4", 3).join(), "4,1,2");
});

test("the open scene and gone files aren't offered; names by folder", () => {
  const list = ["/p/content/scenes/level.scene.toml", "/p/content/scenes/maze.scene.toml", "/p/gone.scene.toml", "/elsewhere/x.scene.toml"];
  const offered = items(list, "/p/content/scenes/level.scene.toml", "/p", (f) => !f.includes("gone"));
  assert.deepStrictEqual(
    offered.map((i) => [i.label, i.description]),
    [["maze", "content/scenes"], ["x", "/elsewhere"]],
  );
});
