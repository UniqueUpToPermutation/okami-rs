// @ts-check
// `npm test`: the scene editor's viewport menu (sceneMenu.js) and what it
// adds (sceneEdits.addAt).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { pathToFileURL } = require("url");
const { listPrefabs, listEffects, effectItems, menu, prefabItems, KINDS } = require("../sceneMenu");
const { SceneCopy } = require("../sceneCopy");
const { addAt } = require("../sceneEdits");

/** A scene with a ground. */
const ground = () => new SceneCopy({ entities: [{ id: 0, name: "ground", components: [] }] });

/** What `add` adds to `copy`: the entities, and the one selected. @param {any} add */
function added(copy, add) {
  const made = addAt(copy, { file: "scenes/a.scene.toml", ...add });
  assert.ok(!("error" in made), JSON.stringify(made));
  assert.ok(made.changes.every((c) => c.change === "spawn"));
  copy.changed({ entities: made.changes, order: [...copy.order, ...made.changes.map((c) => c.id)] });
  return copy.entities.get(made.select);
}

/** @param {any} entity */
const components = (entity) => Object.fromEntries(entity.components.map((c) => [c.name, c.text]));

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
  const flat = KINDS.flatMap((k) => k.items || [k]).filter((k) => !k.what.startsWith("csg_") && k.what !== "first_person" && k.what !== "trigger_box");
  for (const { what } of flat) {
    const own = components(added(ground(), { what, point: [1.23456, 0, -2] }));
    const component = { directional_light: "Light", point_light: "Light", camera: "Camera", voxel_grid: "VoxelGrid", pixel_grid: "PixelGrid" }[what];
    assert.ok(component in own, what);
    assert.strictEqual("BrushSets" in own, component.endsWith("Grid"), what);
    assert.match(own.Transform, /^translation = \[1\.235, 0, -2\]/);
  }
  const point = [0, 0, 0];
  const sun = components(added(ground(), { what: "directional_light", point }));
  assert.strictEqual(sun.Light, 'kind = "directional"');
  assert.match(sun.Transform, /rotation_degrees = \[-50, 30, 0\]/);
  const trigger = components(added(ground(), { what: "trigger_box", point: [1, 2, 3] }));
  assert.match(trigger.Transform, /^translation = \[1, 3, 3\]/, "standing there");
  assert.match(trigger.Collider, /trigger = true/);
  assert.match(trigger.EditorIcon, /symbol-event/);
  const scene = ground();
  assert.strictEqual(added(scene, { what: "point_light", point }).name, "point light");
  assert.strictEqual(added(scene, { what: "point_light", point }).name, "point light 2");
  const door = added(ground(), { what: "prefab", path: "prefabs/door.prefab.toml", point });
  assert.deepStrictEqual([door.id, door.name, components(door).PrefabInstance], [1, "door", 'prefab = "prefabs/door.prefab.toml"']);
  assert.ok("error" in addAt(ground(), { what: "dragon", point, file: "x" }));
});

test("every kind has an icon, one the page has", async () => {
  const { ICONS } = await import(pathToFileURL(path.join(__dirname, "../media/menuIcons.js")).href);
  const shown = [...KINDS, effectItems(["a.particles.toml"])].flatMap((k) => [k, ...(k.items || [])]);
  for (const { label, icon } of shown) assert.match(ICONS[icon] ?? "", /^<svg /, `${label}: ${icon}`);
});

test("the first person character: offered where the game has it, each for another player", () => {
  const offered = (/** @type {string[]} */ has) => menu(os.tmpdir(), null, has).kinds.some((k) => "what" in k && k.what === "first_person");
  assert.deepStrictEqual([offered(["Camera"]), offered(["FirstPerson"])], [false, true]);
  const scene = ground();
  const player = added(scene, { what: "first_person", point: [1, 0, 2] });
  assert.deepStrictEqual([player.name, components(player)], ["player 1", {
    Transform: "translation = [1, 0, 2]",
    PrefabInstance: 'prefab = "engine:prefabs/first_person.prefab.toml"',
    PlayedBy: "player = 1",
    FirstPerson: "",
  }]);
  const second = added(scene, { what: "first_person", point: [0, 0, 0] });
  assert.deepStrictEqual([second.name, components(second).PlayedBy], ["player 2", "player = 2"]);
});

test("CSG: an object with a box, and boxes and wedges added to the object clicked", () => {
  const flat = KINDS.flatMap((k) => k.items || [k]).map((k) => k.what);
  assert.deepStrictEqual(flat.filter((w) => w.startsWith("csg_")), ["csg_object", "csg_box", "csg_wedge"]);
  // An object where the click was, a unit box under it, sitting on the ground.
  const scene = ground();
  const object = added(scene, { what: "csg_object", point: [2, 0, -1] });
  assert.deepStrictEqual([object.name, components(object)], ["csg object", { Transform: "translation = [2, 0, -1]", Csg: "", BrushSets: "" }]);
  const box = scene.entities.get(object.id + 1);
  assert.deepStrictEqual([box.name, box.parent], ["box", object.id]);
  const mesh = components(box);
  assert.deepStrictEqual([mesh.Transform, mesh.Csg], ["translation = [0, 0.5, 0]", ""]);
  assert.match(mesh.Points, /^positions = \[\[-0\.5, -0\.5, -0\.5\], .*\[0\.5, 0\.5, 0\.5\]\]$/);
  assert.match(mesh.EdgeTopology, /^edges = \[\[6, 7\], /);
  assert.match(mesh.FaceTopology, /^faces = \[\[0, 2, 4, 6\], .*\nnames = \["top", "bottom", /);
  // A wedge on the box clicked (one of the object's): under the object, in its space.
  const wedge = added(scene, { what: "csg_wedge", point: [3, 1, -1], entity: box.id });
  assert.deepStrictEqual([wedge.name, wedge.parent, components(wedge).Transform], ["wedge", object.id, "translation = [1, 1.5, 0]"]);
  // Nothing of CSG's clicked: a new object for it.
  const alone = added(scene, { what: "csg_box", point: [0, 0, 0], entity: 0 });
  assert.deepStrictEqual([alone.name, scene.nameOf(alone.parent)], ["box 2", "csg object 2"]);
});

test("particles: the project's effects, an emitter of the one picked where the click was", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "okami-menu-"));
  const submenu = () => /** @type {any} */ (menu(root, null).kinds.find((k) => k.label === "Particles")).items;
  assert.strictEqual(submenu()[0].what, undefined, "none yet: a row that says so");
  fs.mkdirSync(path.join(root, "effects"));
  fs.writeFileSync(path.join(root, "effects/embers.particles.toml"), "");
  assert.deepStrictEqual(listEffects(root), ["effects/embers.particles.toml"]);
  const item = { what: "particles", label: "embers", icon: "sparkle", detail: "effects", path: "effects/embers.particles.toml" };
  assert.deepStrictEqual(submenu(), [item]);
  assert.strictEqual(effectItems(Array(100).fill("a.particles.toml")).items.length, 24);
  const embers = added(ground(), { ...item, point: [1, 0, 2] });
  assert.strictEqual(embers.name, "embers");
  assert.deepStrictEqual(components(embers), { Transform: "translation = [1, 0, 2]", ParticleEmitter: 'particles = "effects/embers.particles.toml"' });
  assert.ok("error" in addAt(ground(), { what: "particles", point: [0, 0, 0], file: "x" }));
});
