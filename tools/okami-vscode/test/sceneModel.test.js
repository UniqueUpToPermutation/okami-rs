// @ts-nocheck
// `npm test`: what Properties shows of a scene as the helper told it
// (sceneModel.js), and the values it's told in (tomlValues.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const path = require("path");
const { SceneCopy } = require("../sceneCopy");
const model = require("../sceneModel");
const { helperRun } = require("../helperRun");
const { parseValue, formatValue, inlineTable, entries, tables } = require("../tomlValues");

/** A scene of `[name, parent's id, { component: text }]`s, and its own tables. */
const scene = (list, parts) =>
  new SceneCopy({
    entities: list.map(([name, parent, components], id) => ({
      id,
      ...(name === null ? {} : { name }),
      ...(parent === null ? {} : { parent }),
      components: Object.entries(components).map(([name, text]) => ({ name, text })),
    })),
    parts,
  });

test("the helper: a project's app, or an example in the okami source", () => {
  const project = path.join(path.sep, "work", "my-game");
  assert.deepEqual(helperRun(project).args, ["run", "--quiet", "-p", "app"]);
  const example = path.join(path.resolve(__dirname, "..", "..", ".."), "crates", "okami-examples", "projects", "static_mesh");
  const run = helperRun(example);
  assert.deepEqual(run.args, ["run", "--quiet", "--manifest-path", "../../../../Cargo.toml", "-p", "okami-examples", "--", "static_mesh"]);
  assert.equal(run.cwd, example);
});

test("TOML values read and written", () => {
  assert.deepEqual(parseValue(' [1, -2.5e1, true, "a\\"b"] # c'), [1, -25, true, 'a"b']);
  assert.equal(parseValue(" 1_000"), 1000);
  assert.equal(parseValue(" 1979-05-27"), undefined);
  assert.equal(parseValue(' "a" extra'), undefined);
  assert.equal(parseValue("{ a = 1 }"), undefined);
  assert.deepEqual(parseValue('{ a = 1, "b c" = { d = [2] } }', true), { a: 1, "b c": { d: [2] } });
  assert.equal(formatValue([1, 2.5], "[1.0, 2.0]"), "[1.0, 2.5]");
  assert.equal(formatValue(3, "2"), "3");
  assert.equal(formatValue(3, "2.5"), "3.0");
  assert.equal(formatValue(0.123456), "0.1235");
  assert.equal(formatValue('say "hi"'), '"say \\"hi\\""');
  assert.equal(formatValue({ a: 1 }), null);
  assert.equal(inlineTable({ type: "lamp", uv: { scale: 2 }, on: false }), '{ type = "lamp", uv = { scale = 2 }, on = false }');
  assert.deepEqual(entries("v = [\n  1.5, # x\n  2,\n]\ns = 'lit # not a comment' # one\n\n[more]\nx = 1"), [
    { key: "v", text: "[\n  1.5,\n  2,\n]" },
    { key: "s", text: "'lit # not a comment'" },
  ]);
  const tracks = '[[track]]\nentity = "[[track]]"\nkeys = [{ time = 0, value = [1, 2] }]\n\n[[track]]\nentity = "b"\n';
  assert.deepEqual(tables(tracks), [{ entity: "[[track]]", keys: [{ time: 0, value: [1, 2] }] }, { entity: "b" }]);
  assert.deepEqual(tables(""), []);
});

const CUBE = { Transform: "scale = [2, 2, 2]\ntranslation = [0, 0, 0]", MeshDraw: 'mesh = "meshes/cube.mesh.toml"' };

test("an entity's components and values, those it leaves out at their defaults", () => {
  const copy = scene([["camera", null, { Camera: "" }], ["cube", 0, CUBE]]);
  assert.deepEqual(model.entityModel(copy, 1), {
    entity: 1,
    name: "cube",
    icon: "symbol-misc",
    parent: "camera",
    components: [
      {
        name: "Transform",
        fields: [
          { key: "scale", value: [2, 2, 2], text: "[2, 2, 2]" },
          { key: "translation", value: [0, 0, 0], text: "[0, 0, 0]" },
        ],
      },
      { name: "MeshDraw", fields: [{ key: "mesh", value: "meshes/cube.mesh.toml", text: '"meshes/cube.mesh.toml"' }] },
    ],
    behaviours: [],
    runs: null,
  });
  assert.equal(model.entityModel(copy, 7), null);
  assert.equal(model.entityModel(copy, null), null);
  assert.equal(model.entityModel(null, 0), null, "not opened");

  // In the component's order (fields with no default, a mesh's path, first).
  const defaults = {
    Transform: [
      { field: "translation", value: "[0.0, 0.0, 0.0]" },
      { field: "rotation_degrees", value: "[0.0, 0.0, 0.0]" },
      { field: "scale", value: "1.0" },
    ],
    MeshDraw: [{ field: "color", value: "[1.0, 1.0, 1.0, 1.0]" }],
  };
  const full = model.entityModel(copy, 1, undefined, defaults).components;
  assert.deepEqual(full.map((c) => c.fields.map((f) => [f.key, f.text, !!f.default])), [
    [["translation", "[0, 0, 0]", false], ["rotation_degrees", "[0.0, 0.0, 0.0]", true], ["scale", "[2, 2, 2]", false]],
    [["mesh", '"meshes/cube.mesh.toml"', false], ["color", "[1.0, 1.0, 1.0, 1.0]", true]],
  ]);
  const quaternion = model.entityModel(scene([[null, null, { Transform: "rotation = [0, 0, 0, 1]" }]]), 0, undefined, defaults);
  assert.deepEqual(quaternion.components[0].fields.map((f) => f.key), ["rotation", "translation", "scale"], "no Euler default beside it");
});

test("what tracks animate is marked, in their animation", () => {
  const track = [
    '[[track]]\nentity = "cam"\nfield = "Light.tint"\nkeys = [{ time = 0, value = [0, 1, 2] }]\n',
    '[[track]]\nanimation = "fly"\nentity = "cam"\nfield = "Transform"\nkeys = [{ time = 0, translation = [1, 1, 1] }]\n',
  ].join("\n");
  const copy = scene([["cam", null, { Light: "color = [0, 0, 0]", Transform: "scale = 1\ntranslation = [0, 0, 0]" }]], { track });
  const animated = (animation) => {
    const { components } = model.entityModel(copy, 0, animation, { Light: [{ field: "tint", value: "[0.0, 2.0, 6.0]" }] });
    return components.flatMap((c) => c.fields.filter((f) => f.animated).map((f) => [f.key, !!f.default]));
  };
  assert.deepEqual(animated("main"), [["tint", true]]);
  assert.deepEqual(animated("fly"), [["translation", false]]);
  assert.equal(animated(undefined).length, 2);
  assert.ok(model.isAnimated(model.entityModel(copy, 0, "fly")) && !model.isAnimated(model.entityModel(copy, 0, "walk")));
});

test("the scene's behaviours and their variables; those an entity runs, in either form", () => {
  const behaviours = [
    '[behaviours.door.nodes]\ngo = { op = "on_tick" }',
    "[behaviours.door.variables]\nspeed = 1.0\nopen = false",
    "[behaviours.blink.variables]\nrate = [1, 2, 3]",
    '[behaviours."big gate".nodes]',
  ].join("\n\n");
  const runs = (Behaviour) => model.entityModel(scene([["door", null, { Behaviour }]], { behaviours }), 0);
  const one = runs('graph = "door"\nspeed = 2.5');
  assert.deepEqual(one.behaviours, [
    { name: "door", variables: [{ key: "speed", value: 1, text: "1.0" }, { key: "open", value: false, text: "false" }] },
    { name: "blink", variables: [{ key: "rate", value: [1, 2, 3], text: "[1, 2, 3]" }] },
    { name: "big gate", variables: [] },
  ]);
  assert.deepEqual(one.runs, [{ graph: "door", values: { speed: 2.5 } }]);
  assert.deepEqual(runs('run = [{ graph = "door", speed = 2.5 }, { graph = "blink" }]').runs, [
    { graph: "door", values: { speed: 2.5 } },
    { graph: "blink", values: {} },
  ]);
  assert.deepEqual([runs("run = []").runs, runs("").runs], [[], []]);
  assert.equal(runs("run = 3").runs, null, "not readable: its text is shown");
});

test("fields of collision layers are given the project's; those a tool writes aren't shown", () => {
  const layers = model.layersInfo({ names: ["level", "player"], hits: { level: ["player"], player: ["level"] } });
  assert.deepEqual(model.layersInfo(null), { names: [], hits: {} });
  const collider = model.entityModel(scene([["a", null, { Collider: 'layers = ["player"]', ...CUBE }]]), 0);
  const given = model.withLayers(collider, { Collider: ["layers", "mask"] }, layers);
  assert.deepEqual(given.components[0].fields.map((f) => [f.key, f.default || false, f.layers === layers]), [["layers", false, true], ["mask", true, true]]);
  assert.equal(given.components[1], collider.components[1], "others as they were");

  const grid = model.entityModel(scene([["grid", null, { VoxelGrid: 'cell = [1, 1, 1]\nchunk = [8, 8, 8]\ncells = "AQgAAA"', BrushSets: 'sets = ["blocks"]\npalette = { 1 = "block" }' }]]), 0);
  assert.deepEqual(model.withoutToolFields(grid, { VoxelGrid: ["cells"], BrushSets: ["palette"] }).components.map((c) => c.fields.map((f) => f.key)), [["cell", "chunk"], ["sets"]]);
  assert.deepEqual(model.withoutToolFields(grid, {}), grid);

  // The Timeline's entities, each its icon in the scene tree.
  const yard = scene([["yard", null, {}], ["lamp", 0, { Light: "" }], ["box", 0, {}], [null, null, { Camera: "" }]]);
  assert.deepEqual(model.cameraNames(yard), []);
  assert.deepEqual(model.entityIcons(yard), { yard: "symbol-namespace", lamp: "lightbulb", box: "symbol-misc" });

  // One the helper says is a colour is told so; a range changes nothing here.
  const lamp = model.entityModel(scene([["lamp", null, { Lamp: "glow = [1, 0, 0]\npower = 2" }]]), 0);
  const marked = model.withMarks(lamp, { Lamp: { glow: { kind: "color" }, power: { kind: "range", min: 0, max: 5 } } });
  assert.deepEqual(marked.components[0].fields.map((f) => f.color), [true, undefined]);
  assert.deepEqual(marked.components[0].fields.map((f) => f.range), [undefined, [0, 5]]);
  assert.deepEqual(model.withMarks(lamp, {}), lamp);
});

test("a sprite shows both its texture and its material, the one it hasn't got empty", () => {
  const looks = (text) => {
    const [sprite, light] = model.withSpriteLooks(model.entityModel(scene([["it", null, { SpriteDraw: text, Light: "" }]]), 0)).components;
    assert.deepEqual(light.fields, []);
    return sprite.fields.map((f) => [f.key, f.value, f.asset]);
  };
  assert.deepEqual(looks('size = [1, 2]\nmaterial = "a.material.toml"'), [["texture", "", "texture"], ["material", "a.material.toml", undefined], ["size", [1, 2], undefined]]);
  assert.deepEqual(looks('texture = "a.png"'), [["texture", "a.png", undefined], ["material", "", "material"]]);
  assert.deepEqual(looks("").map(([key]) => key), ["texture", "material"]);
});

test("a texture collection's textures are fields naming their files", () => {
  const rows = (/** @type {string} */ text) =>
    model.withTextures(model.entityModel(scene([["land", null, { TextureCollection: text }]]), 0)).components[0].fields.map((f) => [f.key, f.label, f.value, f.asset]);
  const height = ["textures.height", "height", "a.heightmap.png", undefined];
  assert.deepEqual(rows('textures = { height = { file = "a.heightmap.png", use = "height" } }'), [height]);
  assert.deepEqual(rows(""), [["textures.height", "height", "", "heightmap"]]);
  assert.deepEqual(rows('textures = { plants = { file = "", use = "density" } }'), [["textures.plants", "plants", "", "density"]]);
});

test("an entity has the same icon in Properties as in the scene tree", () => {
  const copy = scene([["rig", null, {}], ["eye", 0, { Camera: "" }], ["sun", 0, { Light: "" }], ["box", 0, { MeshDraw: "" }]]);
  assert.deepEqual([0, 1, 2, 3].map((id) => model.entityModel(copy, id)?.icon), ["symbol-namespace", "device-camera", "lightbulb", "symbol-misc"]);
});

test("a component with no value to show says how much there is, or nothing", () => {
  const entity = { Points: "positions = [[0, 0, 0], [1, 0, 0], [0, 1, 0]]\nbrush = [0, 1, 0]", EdgeTopology: "edges = [[0, 1]]", FaceTopology: "", Client: "", Odd: "", VoxelGrid: "cell = [1, 1, 1]" };
  const tool = { Points: ["positions", "brush"], EdgeTopology: ["edges"], FaceTopology: ["faces"], VoxelGrid: ["cells"] };
  const shown = model.withNotes(model.entityModel(scene([["it", null, entity]]), 0), tool, { Client: [], Points: [], VoxelGrid: [] });
  assert.deepEqual(
    Object.fromEntries(shown.components.map((c) => [c.name, c.note])),
    {
      Points: "3 points, edited in the viewport",
      EdgeTopology: "1 edge, edited in the viewport",
      FaceTopology: "0 faces, edited in the viewport",
      Client: "",
      Odd: undefined,
      VoxelGrid: undefined,
    },
  );
});

test("an entity a brush made, and an override with what its brush made, dimmed", () => {
  const copy = scene([["grid", null, { VoxelGrid: "" }], ["top (0, 0, 0)", 0, { BrushOverride: 'cell = [0, 0, 0]\nname = "top"', Tile: 'paint = "blue"' }]]);
  const made = { grid: 0, cell: [1, 0, -1], name: "top" };
  const world = [
    { name: "Tile", text: 'paint = "white"\ngoal = "none"' },
    { name: "Transform", text: "translation = [0, 0.5, 0]\nscale = [0.86, 0.86, 0.06]" },
    { name: "BrushOverride", text: "cell = [0, 0, 0]" },
  ];
  const shown = model.madeModel(copy, made, world.slice(0, 2));
  assert.deepEqual([shown.entity, shown.name, shown.parent, shown.made], [0, "top", "grid", made]);
  assert.deepEqual(shown.components.map((c) => [c.name, c.fields.map((f) => f.key)]), [["Tile", ["paint", "goal"]], ["Transform", ["translation", "scale"]]]);

  const override = model.withBrushComponents(model.entityModel(copy, 1), world);
  assert.deepEqual(
    override.components.map((c) => [c.name, !!c.brush, c.fields.map((f) => !!f.default)]),
    [["BrushOverride", false, [false, false]], ["Tile", false, [false]], ["Transform", true, [true, true]]],
    "its own first, then the brush's",
  );
});

test("an emitter's settings: its effect's own where it sets none, one it hasn't warned of", () => {
  const effects = {
    "effects/embers.particles.toml": { rate: "45.0", values: [{ field: "color", value: "[1.0, 0.7, 0.25, 1.0]" }, { field: "heat", value: "1.0" }, { field: "swirls", value: "2.5" }] },
    "scenes/a.scene.toml#sparks.particles": { rate: "10.0", values: [{ field: "heat", value: "1.0" }] },
  };
  const copy = scene([
    ["fire", null, { ParticleEmitter: 'particles = "effects/embers.particles.toml"\nrate = 25.0\nvalues = { color = [0.4, 0.85, 1.0, 1.0], heat = 1.0, old = 2.0 }' }],
    ["plain", null, { ParticleEmitter: 'particles = "#sparks.particles"' }],
  ]);
  const fields = (id, given = effects) => model.withEffects(model.entityModel(copy, id), given, "scenes/a.scene.toml").components[0].fields;
  assert.deepEqual(fields(0).map((f) => [f.key, f.value, !!f.default, !!f.warning]), [
    ["particles", "effects/embers.particles.toml", false, false],
    ["rate", 25, false, false],
    ["values.color", [0.4, 0.85, 1, 1], false, false],
    ["values.heat", 1, false, false],
    ["values.swirls", 2.5, true, false],
    ["values.old", 2, false, true],
  ]);
  // An output of the scene's own, nothing set.
  assert.deepEqual(fields(1).slice(1).map((f) => [f.key, f.value, !!f.default]), [["rate", 10, true], ["values.heat", 1, true]]);
  assert.deepEqual(fields(0, {}).map((f) => f.key), ["particles", "rate", "values"], "not loaded: as the scene has it");
});

const ROOM = 'palette = { 1 = { type = "material", material = "#tiles.material", uv = { scale = 2.0 } }, 2 = { type = "lamp", color = [1, 0.5, 0.2] } }';
const FLOOR = { Csg: 'op = "union"', FaceTopology: 'faces = [[0, 2, 4], [6, 8, 10], [1, 3, 5], [7, 9, 11]]\nnames = ["top", "bottom", "left", "front"]\nbrush = [1, 0, 2, 7]' };
const LAMP = { name: "lamp", grid: "faces", properties: { color: [1, 1, 1], intensity: 4, range: 6 } };

test("a selected face is a section of Properties: its number, then that brush's fields", () => {
  const copy = scene([["room", null, { Csg: "brush = 1", BrushSets: ROOM }], ["floor", 0, FLOOR], ["ball", null, { FaceTopology: FLOOR.FaceTopology }]]);
  const face = (name) => model.faceModel(copy, 1, name, [LAMP]);
  const byKey = (m) => Object.fromEntries(m.fields.map((f) => [f.key, f]));
  const top = byKey(face("top"));
  assert.equal(face("top").name, "Face: top");
  assert.deepEqual([top.brush.value, top.brush.choices], ["1: tiles (the object's, 1 face)", ["object", "1: tiles (the object's, 1 face)", "2: lamp (1 face)", "make unique"]]);
  assert.deepEqual([top.type.choices, top.type.value, top.material.value], [["material", "lamp"], "material", "#tiles.material"]);
  assert.ok(top["uv.scale"].value === 2 && !top["uv.scale"].default, "written");
  assert.ok(top.emit.default && top.emit.value === true, "unwritten: the default, dimmed");
  // A game type's: its properties' defaults where not written.
  const left = byKey(face("left"));
  assert.deepEqual(left.color.value, [1, 0.5, 0.2]);
  assert.ok(left.intensity.default && left.intensity.value === 4);
  // No number: the object's. One the palette lacks: said as it is.
  assert.deepEqual(face("bottom").fields.map((f) => [f.key, f.value, !!f.default]), [["brush", "object", true]]);
  assert.deepEqual(face("front").fields.map((f) => f.value), ["7"]);
  assert.equal(face("back"), null, "no such face");
  assert.equal(model.faceModel(copy, 0, "top", []), null, "the object itself");
  assert.equal(model.faceModel(copy, 2, "top", []), null, "a mesh of no object");
});

test("the Brush Palette's own brushes are the object's, whichever of its pieces is selected", () => {
  const copy = scene([["room", null, { Csg: "brush = 1", BrushSets: ROOM }], ["floor", 0, FLOOR], ["lamp", null, { Light: "" }]]);
  const of = (id) => model.csgBrushes(copy, id, "scenes/a.scene.toml");
  const want = [
    { number: 1, label: "tiles", type: "material", material: "scenes/a.scene.toml#tiles.material" },
    { number: 2, label: "lamp", type: "lamp", material: null },
  ];
  assert.deepEqual([of(0), of(1), of(2), of(null)], [want, want, [], []]);
});

test("a CSG object's palette tells a material's brushes apart, and reads one written as its type alone", () => {
  const palette = 'palette = { 1 = { type = "material", material = "#planks.material" }, 2 = { type = "material", material = "#planks.material", uv = { rotation = 90 } }, 3 = "lamp" }';
  const copy = scene([["room", null, { Csg: "", BrushSets: palette }]]);
  assert.deepEqual(model.csgBrushes(copy, 0, "a.scene.toml").map((b) => [b.number, b.label, b.type]), [[1, "planks", "material"], [2, "planks 90°", "material"], [3, "lamp", "lamp"]]);
});

test("a face's type is one of its object's brush sets', or what it is already", () => {
  const types = [{ ...LAMP, sets: ["lamps"] }, { name: "ivy", grid: "faces", properties: {}, sets: ["plants"] }, { name: "plain", grid: "faces", properties: {} }];
  const choices = (sets, face) => {
    const copy = scene([["room", null, { Csg: "brush = 1", BrushSets: `${sets}\n${ROOM}` }], ["floor", 0, FLOOR]]);
    return model.faceModel(copy, 1, face, types).fields.find((f) => f.key === "type").choices;
  };
  assert.deepEqual(choices("sets = []", "top"), ["material", "lamp", "ivy", "plain"], "no sets named: every type");
  assert.deepEqual(choices('sets = ["plants"]', "top"), ["material", "ivy"]);
  assert.deepEqual(choices('sets = ["plants"]', "left"), ["material", "ivy", "lamp"], "a lamp already");
});

test("an entity's brush sets carry those it can use, and the others by what they're for", () => {
  const known = {
    grids: [
      { name: "maze", grids: ["voxels"] },
      { name: "tiles", grids: ["pixels"] },
      { name: "both", grids: ["voxels", "pixels"] },
      { name: "a/b.brushes.toml" }, // made in content: the content folder's listing has it
    ],
    faces: ["lamps", "lamps", "both"],
  };
  const options = (components, more = {}) => {
    const shown = model.withSetOptions(model.entityModel(scene([["it", null, components]]), 0), { ...known, ...more });
    return shown.components.at(-1).fields.find((f) => f.key === "sets");
  };
  const voxels = (...names) => ({ what: "voxel grids", names });
  const pixels = (...names) => ({ what: "pixel grids", names });
  const faces = { what: "CSG objects", names: ["lamps"] };
  assert.deepEqual(options({ Csg: "", BrushSets: 'sets = ["lamps"]' }).brush_sets, {
    names: ["lamps", "both"],
    built_in: ["material brushes"],
    content: false,
    elsewhere: [voxels("maze"), pixels("tiles")],
  });
  assert.deepEqual(options({ VoxelGrid: "", BrushSets: "" }).brush_sets, { names: ["maze", "both"], built_in: [], content: false, elsewhere: [pixels("tiles"), faces] });
  assert.deepEqual(options({ PixelGrid: "", BrushSets: "" }).brush_sets, { names: ["tiles", "both"], built_in: [], content: true, elsewhere: [voxels("maze"), faces] });
  assert.equal(options({ VoxelGrid: "", BrushSets: "" }, { voxelContent: true }).brush_sets.content, true, "the game has content brushes for voxels");
  const alone = options({ BrushSets: "" });
  assert.deepEqual([alone.value, alone.default], [[], true], "not written: none");
  assert.deepEqual(alone.brush_sets, { names: ["maze", "both", "tiles", "lamps"], built_in: [], content: true, elsewhere: [] }, "nothing to paint yet: every set");
});
