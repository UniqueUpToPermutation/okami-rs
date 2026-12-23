// @ts-check
// `npm test`: the scene editor's viewport menu (sceneMenu.js) and what it
// adds (sceneText.addAt).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { listPrefabs, prefabItems, KINDS } = require("../sceneMenu");
const sceneText = require("../sceneText");

test("every prefab of the content folder, wherever it is", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "okami-menu-"));
  for (const file of ["prefabs/door.prefab.toml", "deep/er/lamp.prefab.toml", "scenes/level.scene.toml", ".hidden/x.prefab.toml"]) {
    fs.mkdirSync(path.join(root, path.dirname(file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), "");
  }
  assert.deepStrictEqual(listPrefabs(root), ["deep/er/lamp.prefab.toml", "prefabs/door.prefab.toml"]);
});

test("the prefabs placed lately first, then the others; never the scene itself", () => {
  const root = "/p/content";
  const found = ["a.prefab.toml", "prefabs/b.prefab.toml", "prefabs/c.prefab.toml"];
  const recent = ["/p/content/prefabs/c.prefab.toml", "/p/content/gone.prefab.toml", "/elsewhere/x.prefab.toml"];
  const items = prefabItems(recent, found, root, "prefabs/b.prefab.toml");
  assert.deepStrictEqual(items, [
    { path: "prefabs/c.prefab.toml", label: "c", folder: "prefabs", recent: true },
    { path: "a.prefab.toml", label: "a", folder: "", recent: false },
  ]);
  assert.strictEqual(prefabItems([], found, root, null, 2).length, 2, "at most so many");
});

test("a light, camera or grid is added where the click was, with its component", () => {
  const scene = "[[entity]]\nname = \"ground\"\n";
  const flat = KINDS.flatMap((k) => k.items || [k]);
  for (const { what } of flat) {
    const added = sceneText.addAt(scene, { what, point: [1.23456, 0, -2], file: "scenes/a.scene.toml" });
    assert.ok(!("error" in added), what);
    const entity = sceneText.entities(added.text)[added.index];
    const component = { directional_light: "Light", point_light: "Light", camera: "Camera", voxel_grid: "VoxelGrid", pixel_grid: "PixelGrid" }[what];
    assert.ok(entity.components.includes(component), `${what}: ${added.text}`);
    assert.match(added.text, /translation = \[1\.235, 0, -2\]/);
  }
  const sun = sceneText.addAt(scene, { what: "directional_light", point: [0, 0, 0], file: "x" });
  assert.ok(!("error" in sun));
  assert.match(sun.text, /\[entity\.Light\]\nkind = "directional"/);
  assert.match(sun.text, /rotation_degrees = \[-50, 30, 0\]/);
  const bulb = sceneText.addAt(scene, { what: "point_light", point: [0, 0, 0], file: "x" });
  assert.ok(!("error" in bulb));
  assert.match(bulb.text, /\[entity\.Light\]\nkind = "point"/);
  assert.match(bulb.text, /name = "point light"/);
  const prefab = sceneText.addAt(scene, { what: "prefab", path: "prefabs/door.prefab.toml", point: [0, 0, 0], file: "scenes/a.scene.toml" });
  assert.ok(!("error" in prefab));
  assert.match(prefab.text, /\[entity\.PrefabInstance\]\nprefab = "prefabs\/door\.prefab\.toml"/);
  assert.match(prefab.text, /name = "door"/);
  assert.ok("error" in sceneText.addAt(scene, { what: "dragon", point: [0, 0, 0], file: "x" }));
});
