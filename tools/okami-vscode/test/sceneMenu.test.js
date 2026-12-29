// @ts-check
// `npm test`: the scene editor's viewport menu (sceneMenu.js) and what it
// adds (sceneText.addAt).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { listPrefabs, listEffects, effectItems, menu, prefabItems, KINDS } = require("../sceneMenu");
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
  const flat = KINDS.flatMap((k) => k.items || [k]).filter((k) => !k.what.startsWith("csg_"));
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

test("CSG: an object with a box, and boxes and wedges added to the object clicked", () => {
  const scene = "[[entity]]\nname = \"ground\"\n";
  const flat = KINDS.flatMap((k) => k.items || [k]).map((k) => k.what);
  assert.deepStrictEqual(flat.filter((w) => w.startsWith("csg_")), ["csg_object", "csg_box", "csg_wedge"]);
  // An object where the click was, a unit box under it, sitting on the ground.
  const object = sceneText.addAt(scene, { what: "csg_object", point: [2, 0, -1], file: "x" });
  assert.ok(!("error" in object));
  const list = sceneText.entities(object.text);
  assert.deepStrictEqual(list[object.index].components, ["Transform", "Csg"]);
  assert.match(object.text, /name = "box"\nparent = "csg object"\n\[entity\.Transform\]\ntranslation = \[0, 0\.5, 0\]/);
  assert.match(object.text, /shape = \{ box = \{ size = \[1, 1, 1\] \} \}/);
  // A wedge on the box clicked (one of the object's): under the object, in its space.
  const box = list.findIndex((e) => e.name === "box");
  const wedge = sceneText.addAt(object.text, { what: "csg_wedge", point: [3, 1, -1], file: "x", entity: box });
  assert.ok(!("error" in wedge));
  const added = sceneText.entities(wedge.text)[wedge.index];
  assert.strictEqual(added.parent, "csg object");
  assert.match(wedge.text, /name = "wedge"\nparent = "csg object"\n\[entity\.Transform\]\ntranslation = \[1, 1\.5, 0\]/);
  assert.strictEqual(sceneText.csgObjectOf(wedge.text, wedge.index), object.index);
  // Nothing of CSG's clicked: a new object for it.
  const alone = sceneText.addAt(scene, { what: "csg_box", point: [0, 0, 0], file: "x", entity: 0 });
  assert.ok(!("error" in alone));
  assert.strictEqual(sceneText.entities(alone.text)[alone.index].parent, "csg object");
});

test("particles: the project's effects, an emitter of the one picked where the click was", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "okami-menu-"));
  const submenu = () => /** @type {any} */ (menu(root, null).kinds.find((k) => k.label === "Particles")).items;
  assert.strictEqual(submenu()[0].what, undefined, "none yet: a row that says so");
  fs.mkdirSync(path.join(root, "effects"));
  fs.writeFileSync(path.join(root, "effects/embers.particles.toml"), "");
  assert.deepStrictEqual(listEffects(root), ["effects/embers.particles.toml"]);
  const item = { what: "particles", label: "embers", detail: "effects", path: "effects/embers.particles.toml" };
  assert.deepStrictEqual(submenu(), [item]);
  assert.strictEqual(effectItems(Array(100).fill("a.particles.toml")).items.length, 24);
  const scene = "[[entity]]\nname = \"ground\"\n";
  const added = sceneText.addAt(scene, { ...item, point: [1, 0, 2], file: "scenes/a.scene.toml" });
  assert.ok(!("error" in added));
  assert.match(added.text, /name = "embers"\n\[entity\.Transform\]\ntranslation = \[1, 0, 2\]\n\[entity\.ParticleEmitter\]\nparticles = "effects\/embers\.particles\.toml"/);
  assert.ok("error" in sceneText.addAt(scene, { what: "particles", point: [0, 0, 0], file: "x" }));
});
