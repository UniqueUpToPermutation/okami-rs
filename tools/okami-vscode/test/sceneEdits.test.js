// @ts-nocheck
// `npm test`: what an edit made in the scene editor's views asks of the
// helper (sceneEdits.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { SceneCopy } = require("../sceneCopy");
const edits = require("../sceneEdits");

const FILE = "scenes/main.scene.toml";
const PALETTE = 'palette = { 1 = { type = "material", material = "#tiles.material", uv = { scale = 2.0 } }, 2 = { type = "lamp", color = [1, 0.5, 0.2] } }';
const FACES = 'faces = [[0, 2, 4], [6, 8, 10], [1, 3, 5], [7, 9, 11]]\nnames = ["top", "bottom", "left", "front"]\nbrush = [1, 0, 2, 0]';
const COPY = new SceneCopy({
  entities: [
    { id: 0, name: "cube", components: [{ name: "Transform", text: "translation = [0.0, 0.0, 0.0]" }, { name: "MeshDraw", text: 'mesh = "#cube.mesh"\nmaterial = "#cube.material"' }] },
    { id: 1, name: "sun", components: [{ name: "Light", text: "intensity = 2" }] },
    { id: 2, components: [{ name: "Light", text: "" }] },
    { id: 3, name: "grid", components: [{ name: "VoxelGrid", text: "" }] },
    { id: 4, name: "top (0, 0, 0)", parent: 3, components: [{ name: "BrushOverride", text: 'cell = [0, 0, 0]\nname = "top"' }] },
    { id: 5, name: "room", components: [{ name: "Csg", text: "" }, { name: "BrushSets", text: PALETTE }] },
    { id: 6, name: "floor", parent: 5, components: [{ name: "Csg", text: "" }, { name: "FaceTopology", text: FACES }] },
    { id: 9, name: "fire", components: [{ name: "ParticleEmitter", text: 'particles = "a.particles.toml"\nvalues = { heat = 1.0 }' }] },
  ],
  parts: {
    track: '[[track]]\nentity = "sun"\nfield = "Light.intensity"\nkeys = [{ time = 0, value = 2 }]\n',
    behaviours: "[behaviours.door.variables]\nspeed = 1.0\n",
  },
});
const CONTEXT = {
  animation: "main",
  time: 1.5,
  defaults: { Light: [{ field: "range", value: "10.0" }] },
  effects: { "a.particles.toml": { rate: "1.0", values: [{ field: "heat", value: "1.0" }] } },
  brush: [],
  firstEffect: () => "b.particles.toml",
  face: null,
};
const change = (id, c, context = {}) => edits.propertyChange(COPY, id, c, { ...CONTEXT, ...context });
const field = (entity, component, path, value) => ({ change: "set_field", entity, component, path, ...(value === undefined ? {} : { value }) });

test("a value set is written like the one it replaces, or its default; taken out; keyed if it's animated", () => {
  const set = (id, component, key, value) => change(id, { kind: "set", component, key, value });
  assert.deepEqual(set(0, "Transform", "translation", [1, 2, 3]), [field(0, "Transform", ["translation"], "[1.0, 2.0, 3.0]")]);
  assert.deepEqual(set(1, "Light", "range", 5), [field(1, "Light", ["range"], "5.0")]);
  assert.deepEqual(set(1, "Collider", "mask", null), [field(1, "Collider", ["mask"])]);
  assert.equal(set(0, "Transform", "translation", { a: 1 }), null);
  const edit = { animation: "main", entity: "sun", field: "Light.intensity", time: 1.5, value: 3 };
  assert.deepEqual(set(1, "Light", "intensity", 3), [{ change: "key", edit }]);
  assert.deepEqual(change(1, { kind: "set", component: "Light", key: "intensity", value: 3 }, { animation: "other" }), [field(1, "Light", ["intensity"], "3")]);
  assert.deepEqual(change(1, { kind: "key", component: "Light", key: "range", value: 3 }), [{ change: "key", edit: { ...edit, field: "Light.range" } }]);
  assert.ok("error" in change(2, { kind: "key", component: "Light", key: "range", value: 3 }), "tracks name their entity");
  assert.equal(set(8, "Light", "range", 5), null, "no such entity");
  // A setting of an effect: one of its `values`, the others left.
  assert.deepEqual(set(9, "ParticleEmitter", "values.heat", 2), [field(9, "ParticleEmitter", ["values", "heat"], "2.0")]);
  assert.deepEqual(set(9, "ParticleEmitter", "values.heat", null), [field(9, "ParticleEmitter", ["values", "heat"])]);
});

test("a sprite's texture and material take each other's place", () => {
  const sprite = { name: "SpriteDraw", text: 'material = "a.material.toml"\nsize = [2, 1]' };
  const set = (key, value, text = sprite.text) => change(0, { kind: "set", component: "SpriteDraw", key, value }, { brush: [{ ...sprite, text }] });
  const copied = (text = sprite.text) => ({ change: "set", entity: 0, component: "SpriteDraw", value: text });
  assert.deepEqual(set("texture", "a.png"), [copied(), field(0, "SpriteDraw", ["material"]), field(0, "SpriteDraw", ["texture"], '"a.png"')]);
  assert.deepEqual(set("material", "b.material.toml"), [copied(), field(0, "SpriteDraw", ["material"], '"b.material.toml"')]);
  assert.deepEqual(set("size", [3, 1]), [copied(), field(0, "SpriteDraw", ["size"], "[3, 1]")]);
  const shown = 'texture = "a.png"';
  assert.deepEqual(set("material", "b.material.toml", shown), [copied(shown), field(0, "SpriteDraw", ["texture"]), field(0, "SpriteDraw", ["material"], '"b.material.toml"')]);
});

test("a texture's file is chosen, what it's for kept", () => {
  const land = (/** @type {string} */ text) => [{ name: "TextureCollection", text }];
  const set = (/** @type {string} */ text) => change(0, { kind: "set", component: "TextureCollection", key: "textures.soil", value: "b.png" }, { brush: land(text) })[1];
  const written = (/** @type {string} */ use) => field(0, "TextureCollection", ["textures", "soil"], `{ file = "b.png", use = "${use}" }`);
  assert.deepEqual(set('textures = { soil = { file = "a.png", use = "data" } }'), written("data"));
  assert.deepEqual(set(""), written("height"));
});

test("components added and taken away, an entity renamed, its behaviours", () => {
  const add = (id, component) => change(id, { kind: "add_component", component });
  assert.deepEqual(add(0, "Orbit"), [{ change: "set", entity: 0, component: "Orbit", value: "" }]);
  assert.deepEqual(add(0, "ParticleEmitter"), [{ change: "set", entity: 0, component: "ParticleEmitter", value: 'particles = "b.particles.toml"' }]);
  assert.ok("error" in add(0, "MeshDraw"), "it has one");
  assert.deepEqual(change(1, { kind: "remove_component", component: "Light" }), [{ change: "remove", entity: 1, component: "Light" }]);
  assert.equal(change(1, { kind: "remove_component", component: "Nope" }), null);
  assert.deepEqual(change(0, { kind: "rename", name: " box " }), [{ change: "rename", entity: 0, name: "box" }]);
  assert.ok("error" in change(0, { kind: "rename", name: "sun" }) && "error" in change(0, { kind: "rename", name: " " }));
  const runs = [{ graph: "door", values: { speed: 3 } }, { graph: "blink" }];
  const value = 'run = [{ graph = "door", speed = 3.0 }, { graph = "blink" }]';
  assert.deepEqual(change(0, { kind: "behaviours", runs }), [{ change: "set", entity: 0, component: "Behaviour", value }]);
  assert.deepEqual(change(0, { kind: "behaviours", runs: [] })[0].value, "run = []");
});

test("an override's component from its brush is copied whole, then changed", () => {
  const brush = [{ name: "Tile", text: 'paint = "white"\nheight = 1.0' }];
  const copied = { change: "set", entity: 4, component: "Tile", value: brush[0].text };
  assert.deepEqual(change(4, { kind: "set", component: "Tile", key: "height", value: 2 }, { brush }), [copied, field(4, "Tile", ["height"], "2.0")]);
  assert.ok("error" in change(4, { kind: "remove_component", component: "Tile" }, { brush }));
});

test("what a brush made gets an override under its grid, with what's edited", () => {
  const components = [{ name: "Transform", text: "translation = [0.5, 1, 0.5]" }, { name: "Tile", text: 'paint = "white"\ngoal = "none"' }];
  const made = { grid: 3, cell: [0, 0, 0], name: "top" };
  const asked = (c, which = made) => edits.madeChange(COPY, which, components, c, CONTEXT);
  const which = { name: "BrushOverride", text: 'cell = [0, 0, 0]\nname = "top"' };
  const spawn = { change: "spawn", id: 10, name: "top (0, 0, 0) 2", parent: 3, components: [which, components[1]] };
  assert.deepEqual(asked({ kind: "set", component: "Tile", key: "paint", value: "red" }), [spawn, field(10, "Tile", ["paint"], '"red"')]);
  assert.deepEqual(asked({ kind: "key", component: "Tile", key: "size", value: 1 })[1].edit.entity, "top (0, 0, 0) 2");
  assert.deepEqual(asked({ kind: "rename", name: "lid" }), [{ ...spawn, name: "lid", components: [which] }]);
  assert.ok("error" in asked({ kind: "remove_component", component: "Tile" }));
  const maze = asked({ kind: "add_component", component: "Light" }, { grid: 3, chunk: [0, 0, 1], generator: "maze", name: "wall.3" });
  assert.deepEqual(maze[0].components, [{ name: "BrushOverride", text: 'chunk = [0, 0, 1]\ngenerator = "maze"\nname = "wall.3"' }]);
  assert.equal(asked({ kind: "add_component", component: "Light" }, { ...made, grid: 7 }), null, "no grid");
  const tree = asked({ kind: "add_component", component: "Light" }, { grid: 3, point: 12, name: "oak" });
  assert.deepEqual([tree[0].name, tree[0].components], ["oak 12", [{ name: "BrushOverride", text: 'point = 12\nname = "oak"' }]]);
});

test("a prefab is added to what's placed on a terrain once, and one placed is its point", () => {
  const entity = (id, components, parent) => ({ id, name: `e${id}`, parent, components: Object.entries(components).map(([name, text]) => ({ name, text })) });
  const copy = new SceneCopy({ entities: [
    entity(0, { Terrain: "" }),
    entity(1, { PointBrushes: 'palette = { 2 = { type = "prefab", prefab = "oak.prefab.toml" } }', Points: "positions = [[0, 0, 0]]\nbrush = [4]" }),
    entity(2, { BrushOverride: 'point = 7\nname = "oak"' }, 1),
  ] });
  const bare = edits.addPlaced(copy, 0, "rock.prefab.toml");
  assert.deepEqual([bare.number, bare.changes[0].change, bare.changes[0].component], [1, "set", "PointBrushes"]);
  assert.match(bare.changes[0].value, /^palette\.1 = \{ type = "prefab", prefab = "rock\.prefab\.toml", spacing = 3\.0/);
  const more = edits.addPlaced(copy, 1, "rock.prefab.toml");
  assert.deepEqual([more.number, more.changes[0].path], [5, ["palette", "5"]], "not one its points say");
  assert.deepEqual(edits.addPlaced(copy, 1, "oak.prefab.toml"), { number: 2, changes: [] });
  const sceneModel = require("../sceneModel");
  const { components } = sceneModel.withPlaced(sceneModel.entityModel(copy, 1, "", {}));
  const rows = components.find((c) => c.name === "PointBrushes").fields;
  assert.deepEqual(rows.map((f) => [f.key, f.label, f.value]).slice(0, 2), [["palette.2.prefab", "oak", "oak.prefab.toml"], ["palette.2.spacing", "oak: spacing", 3]]);
  const set = (key, value) => edits.propertyChange(copy, 1, { kind: "set", component: "PointBrushes", key, value }, CONTEXT);
  assert.deepEqual(set("palette.2.spacing", 4), [field(1, "PointBrushes", ["palette", "2", "spacing"], "4.0")]);
  assert.deepEqual(set("palette.2.lean", true), [field(1, "PointBrushes", ["palette", "2", "lean"], "true")]);
  assert.deepEqual(set("palette.2.size", [1, 1.5])[0].value, "[1.0, 1.5]");
  assert.deepEqual([edits.placedPoint(copy, 2), edits.placedPoint(copy, 1)], [{ change: "remove_point", entity: 1, point: 7 }, null]);
});

test("dropping assets: a scene or mesh placed as a new entity, a material onto one", () => {
  const drop = (kind, path, entity = null, face = null) => edits.dropAsset(COPY, { kind, path, point: [1, 0, -2.00004], entity, file: FILE, face });
  const placed = (made) => {
    assert.deepEqual([made.select, made.changes.length], [10, 1]);
    const [{ change, id, name, components }] = made.changes;
    assert.deepEqual([change, id, components[0]], ["spawn", 10, { name: "Transform", text: "translation = [1, 0, -2]" }]);
    return [name, components[1].name, components[1].text];
  };
  assert.deepEqual(placed(drop("scene", "props/lamp.scene.toml")), ["lamp", "PrefabInstance", 'prefab = "props/lamp.scene.toml"']);
  assert.deepEqual(placed(drop("mesh", `${FILE}#rock.mesh`)), ["rock", "MeshDraw", 'mesh = "#rock.mesh"'], "this scene's own output");
  assert.deepEqual(placed(drop("mesh", "lib/rocks.gen.toml#cube.mesh")), ["cube 2", "MeshDraw", 'mesh = "lib/rocks.gen.toml#cube.mesh"']);
  assert.deepEqual(placed(drop("scene", `${FILE}#camp.lamps`)), ["camp", "PrefabInstance", 'prefab = "#camp.lamps"'], "a prefab its generator makes");
  // A material: onto the entity under the pointer, if it draws a mesh.
  assert.deepEqual(drop("material", "moss.material.toml", 0), { changes: [field(0, "MeshDraw", ["material"], '"moss.material.toml"')], select: 0 });
  for (const refused of [drop("material", "moss.material.toml", 1), drop("material", "moss.material.toml"), drop("scene", FILE), drop("texture", "t.png")]) {
    assert.ok("error" in refused);
  }
  // On a CSG face: its brush, its uv kept, new in the object's palette; one of another type's, replaced.
  const top = '{ type = "material", material = "moss.material.toml", uv = { scale = 2 } }';
  assert.deepEqual(drop("material", "moss.material.toml", 6, "top"), { changes: [brush(3, top), numbers(3, 0, 2, 0)], select: 6 });
  assert.equal(drop("material", "moss.material.toml", 6, "left").changes[0].value, '{ type = "material", material = "moss.material.toml" }');
  assert.ok("error" in drop("material", "moss.material.toml", 6), "the floor draws no mesh of its own");
});

/** The room's palette's `number`, and the floor's faces' numbers, set. */
const brush = (number, value) => field(5, "BrushSets", ["palette", String(number)], value);
const numbers = (...all) => field(6, "FaceTopology", ["brush"], `[${all.join(", ")}]`);

test("a face's fields: which brush it has, one of its own made, a brush changed for every face with it", () => {
  const set = (face, key, value) => change(5, { kind: "set", component: `Face: ${face}`, key, value }, { face: { entity: 6, face } });
  assert.deepEqual(set("bottom", "brush", "2: lamp (1 face)"), [numbers(1, 2, 2, 0)]);
  assert.deepEqual(set("top", "brush", "object"), [numbers(0, 0, 2, 0)]);
  assert.deepEqual(set("top", "brush", "make unique"), [brush(3, '{ type = "material", material = "#tiles.material", uv = { scale = 2 } }'), numbers(3, 0, 2, 0)]);
  assert.equal(set("top", "brush", "9: gone"), null);
  // Its brush's properties: the palette's, no face's number touched.
  assert.deepEqual(set("top", "uv.offset", [0.5, 0]), [brush(1, '{ type = "material", material = "#tiles.material", uv = { scale = 2, offset = [0.5, 0] } }')]);
  assert.deepEqual(set("top", "uv.scale", null), [brush(1, '{ type = "material", material = "#tiles.material" }')], "an emptied table gone too");
  assert.deepEqual(set("top", "type", "lamp"), [brush(1, '{ type = "lamp" }')]);
  assert.deepEqual(set("top", "type", "material"), [], "the same: nothing to do");
  // A face without one gets its own.
  assert.deepEqual(set("bottom", "uv.rotation", 90), [brush(3, '{ type = "material", uv = { rotation = 90 } }'), numbers(1, 3, 2, 0)]);
  assert.deepEqual(change(6, { kind: "remove_component", component: "Face: left" }), [numbers(1, 0, 0, 0)]);
  assert.ok("error" in change(6, { kind: "key", component: "Face: left", key: "color", value: 1 }));
  assert.equal(change(0, { kind: "set", component: "Face: top", key: "emit", value: true }), null, "not a piece");
});

test("the palette finishes every selected face in one edit, or takes their brushes away", () => {
  const faces = [{ entity: 6, face: "top" }, { entity: 6, vertex: 3 }, { entity: 6, face: "front" }];
  assert.deepEqual(edits.setFaceBrushes(COPY, faces, 2), [numbers(2, 0, 2, 2)], "a number of the object's");
  assert.equal(edits.setFaceBrushes(COPY, faces, 9), null, "it has no such brush");
  // A material: the top's uv kept, so two brushes.
  assert.deepEqual(edits.setFaceBrushes(COPY, faces, { type: "material", material: "#stone.material" }), [
    brush(3, '{ type = "material", material = "#stone.material", uv = { scale = 2 } }'),
    brush(4, '{ type = "material", material = "#stone.material" }'),
    numbers(3, 0, 2, 4),
  ]);
  // One there already, however it's written: its number.
  assert.deepEqual(edits.setFaceBrushes(COPY, [faces[2]], { color: [1, 0.5, 0.2], type: "lamp" }), [numbers(1, 0, 2, 2)]);
  assert.deepEqual(edits.setFaceBrushes(COPY, [{ entity: 6, face: "top" }, { entity: 6, face: "left" }], null), [field(6, "FaceTopology", ["brush"])], "none left: not written");
  assert.deepEqual(edits.setFaceBrushes(COPY, [faces[2]], null), [], "it has none");
  assert.equal(edits.setFaceBrushes(COPY, [{ entity: 6, vertex: 2 }], null), null, "no face: nothing to write");
  assert.equal(edits.setFaceBrushes(COPY, [{ entity: 5, face: "top" }], { type: "lamp" }), null, "not a piece");
});
