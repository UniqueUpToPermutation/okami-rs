// @ts-check
// `npm test`: the scene editor's file side (sceneText.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const path = require("path");
const {
  helperRun,
  setTransform,
  setTranslation,
  entityModel,
  parseValue,
  formatValue,
  setComponentKey,
  addComponent,
  removeComponent,
  withoutToolFields,
  madeModel,
  addOverride,
  withBrushComponents,
  setVoxels,
} = require("../sceneText");

const SCENE = `# a scene
[[entity]]
name = "camera"
[entity.Camera]

[[entity]]
name = "cube"
[entity.Transform]
scale = [2, 2, 2]
translation = [0, 0, 0] # the start
[entity.MeshDraw]
mesh = "meshes/cube.mesh.toml"

[[entity]]
name = "ball"
[entity.Transform]
scale = [1, 1, 1]
`;

test("a translation replaces the line, its comment kept", () => {
  const text = setTranslation(SCENE, 1, [1.25, -0.00001, 3]);
  assert.ok(text);
  assert.match(text, /\ntranslation = \[1\.25, 0, 3\] # the start\n\[entity\.MeshDraw\]/);
  assert.equal(text.split("\n").length, SCENE.split("\n").length);
});

test("added to the Transform table, or the table added at the entity's end", () => {
  const ball = setTranslation(SCENE, 2, [1, 2, 3]);
  assert.ok(ball);
  assert.match(ball, /name = "ball"\n\[entity\.Transform\]\ntranslation = \[1, 2, 3\]\nscale/);
  const camera = setTranslation(SCENE, 0, [0, 1.5, 4]);
  assert.ok(camera);
  assert.match(camera, /\[entity\.Camera\]\n\[entity\.Transform\]\ntranslation = \[0, 1\.5, 4\]\n\n\[\[entity\]\]/);
  assert.equal(setTranslation(SCENE, 3, [0, 0, 0]), null);
});

test("an array over several lines is replaced whole", () => {
  const text = "[[entity]]\n[entity.Transform]\ntranslation = [\n  1,\n  2,\n  3,\n]\nscale = [1, 1, 1]\n";
  assert.equal(setTranslation(text, 0, [4, 5, 6]), "[[entity]]\n[entity.Transform]\ntranslation = [4, 5, 6]\nscale = [1, 1, 1]\n");
});

test("a rotation in degrees replaces a quaternion; an even scale is one number", () => {
  const text = "[[entity]]\n[entity.Transform]\nrotation = [\n  0, 0, 0, 1,\n] # quaternion\nscale = [2, 2, 2]\n";
  assert.equal(
    setTransform(text, 0, { rotation_degrees: [0, 0, -45.000001] }),
    "[[entity]]\n[entity.Transform]\nrotation_degrees = [0, 0, -45]\nscale = [2, 2, 2]\n",
  );
  const degrees = "[[entity]]\n[entity.Transform]\nrotation_degrees = [10, 0, 0]\nscale = 2 # big\n";
  assert.equal(
    setTransform(degrees, 0, { rotation_degrees: [20, 0, 0], scale: [3, 3, 3] }),
    "[[entity]]\n[entity.Transform]\nrotation_degrees = [20, 0, 0]\nscale = 3 # big\n",
  );
  assert.equal(
    setTransform(degrees, 0, { scale: [1.5, 2, 2] }),
    "[[entity]]\n[entity.Transform]\nrotation_degrees = [10, 0, 0]\nscale = [1.5, 2, 2] # big\n",
  );
  assert.match(setTransform(SCENE, 0, { scale: [2, 2, 2] }) || "", /\[entity\.Camera\]\n\[entity\.Transform\]\nscale = 2\n\n/);
  assert.equal(setTransform(SCENE, 9, { scale: [2, 2, 2] }), null);
});

test("an entity's components and values, as the Properties tab shows them", () => {
  const model = entityModel(SCENE, 1);
  assert.deepEqual(model, {
    entity: 1,
    name: "cube",
    parent: null,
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
  assert.equal(entityModel(SCENE, 7), null);

  // With the helper's defaults: what the file leaves out too, dimmed, in the
  // component's order (fields with no default, a mesh's path, first).
  const defaults = {
    Transform: [
      { field: "translation", value: "[0.0, 0.0, 0.0]" },
      { field: "rotation_degrees", value: "[0.0, 0.0, 0.0]" },
      { field: "scale", value: "1.0" },
    ],
    MeshDraw: [{ field: "color", value: "[1.0, 1.0, 1.0, 1.0]" }],
  };
  const full = entityModel(SCENE, 1, undefined, defaults);
  assert.deepEqual(full && full.components, [
    {
      name: "Transform",
      fields: [
        { key: "translation", value: [0, 0, 0], text: "[0, 0, 0]" },
        { key: "rotation_degrees", value: [0, 0, 0], text: "[0.0, 0.0, 0.0]", default: true },
        { key: "scale", value: [2, 2, 2], text: "[2, 2, 2]" },
      ],
    },
    {
      name: "MeshDraw",
      fields: [
        { key: "mesh", value: "meshes/cube.mesh.toml", text: '"meshes/cube.mesh.toml"' },
        { key: "color", value: [1, 1, 1, 1], text: "[1.0, 1.0, 1.0, 1.0]", default: true },
      ],
    },
  ]);
  const quaternion = entityModel("[[entity]]\n[entity.Transform]\nrotation = [0, 0, 0, 1]\n", 0, undefined, defaults);
  assert.deepEqual(
    quaternion && quaternion.components[0].fields.map((f) => f.key),
    ["rotation", "translation", "scale"],
    "a quaternion written: no Euler default beside it",
  );
  const flying = '[[entity]]\nname = "cam"\n[entity.Light]\ncolor = [0, 0, 0]\n\n[[track]]\nentity = "cam"\nfield = "Light.tint"\nkeys = [{ time = 0, value = [0, 1, 2] }]\n';
  const camera = entityModel(flying, 0, "main", { Light: [{ field: "tint", value: "[0.0, 2.0, 6.0]" }, { field: "color", value: "[0.0, 0.0, 0.0]" }] });
  assert.deepEqual(camera && camera.components[0].fields[0], { key: "tint", value: [0, 2, 6], text: "[0.0, 2.0, 6.0]", default: true, animated: true });
  const multi = entityModel("[[entity]]\n[entity.A]\nv = [\n  1.5, # x\n  2,\n]\nt = { a = 1 }\ns = 'lit # not a comment'\n", 0);
  assert.deepEqual(multi && multi.components[0].fields, [
    { key: "v", value: [1.5, 2], text: "[\n  1.5,\n  2,\n]" },
    { key: "t", value: undefined, text: "{ a = 1 }" },
    { key: "s", value: "lit # not a comment", text: "'lit # not a comment'" },
  ]);
});

test("TOML values read and written", () => {
  assert.deepEqual(parseValue(' [1, -2.5e1, true, "a\\"b"] # c'), [1, -25, true, 'a"b']);
  assert.equal(parseValue(" 1_000"), 1000);
  assert.equal(parseValue(" 1979-05-27"), undefined);
  assert.equal(parseValue(' "a" extra'), undefined);
  assert.equal(formatValue([1, 2.5], "[1.0, 2.0]"), "[1.0, 2.5]");
  assert.equal(formatValue(3, "2"), "3");
  assert.equal(formatValue(3, "2.5"), "3.0");
  assert.equal(formatValue(0.123456), "0.1235");
  assert.equal(formatValue('say "hi"'), '"say \\"hi\\""');
  assert.equal(formatValue({ a: 1 }), null);
});

test("the painting tool's cells written into a grid, its other keys kept", () => {
  const grid = `[[entity]]\nname = "camera"\n[entity.Camera]\n\n[[entity]]\nname = "grid"\n[entity.VoxelGrid]\nchunk = [8, 8, 8]\ncells = "AAAA"\n\n[[entity]]\nname = "after"\n`;
  const text = setVoxels(grid, 1, '{ 1 = "wall", 2 = "crate" }', "AQgA+/==") || "";
  assert.match(text, /\[entity\.VoxelGrid\]\npalette = \{ 1 = "wall", 2 = "crate" \}\nchunk = \[8, 8, 8\]\ncells = "AQgA\+\/=="\n\n\[\[entity\]\]\nname = "after"/);
  // The first paint of a grid without a palette yet: both added.
  const fresh = setVoxels(grid.replace('cells = "AAAA"\n', ""), 1, "{}", "") || "";
  assert.match(fresh, /\[entity\.VoxelGrid\]\n(palette = \{\}\n|cells = ""\n){2}chunk = \[8, 8, 8\]\n/);
  // Not what the helper writes: nothing.
  assert.equal(setVoxels(grid, 1, "1 = 2", "AAAA"), null);
  assert.equal(setVoxels(grid, 1, "{}", 'x"\ny = 1'), null);
  assert.equal(setVoxels(grid, 7, "{}", "AAAA"), null, "no such entity");
  // A pixel grid's table, by its component.
  const pixels = grid.replace("VoxelGrid]\nchunk = [8, 8, 8]", "PixelGrid]\nchunk = [8, 8]");
  assert.match(setVoxels(pixels, 1, '{ 1 = "ground" }', "AQ==", "PixelGrid") || "", /\[entity\.PixelGrid\]\npalette = \{ 1 = "ground" \}\nchunk = \[8, 8\]\ncells = "AQ=="/);
  assert.equal(setVoxels(pixels, 1, "{}", "", "Transform"), null, "only grids");
});

test("a component's value set, a component added and removed", () => {
  const text = setComponentKey(SCENE, 1, "MeshDraw", "mesh", '"meshes/ball.mesh.toml"');
  assert.match(text || "", /\[entity\.MeshDraw\]\nmesh = "meshes\/ball\.mesh\.toml"\n/);
  const added = setComponentKey(SCENE, 0, "Camera", "fov_y_degrees", "50");
  assert.match(added || "", /\[entity\.Camera\]\nfov_y_degrees = 50\n\n/);
  const orbit = addComponent(SCENE, 2, "Orbit");
  assert.match(orbit || "", /scale = \[1, 1, 1\]\n\[entity\.Orbit\]\n$/);
  assert.equal(addComponent(SCENE, 1, "MeshDraw"), null, "it has one");
  const removed = removeComponent(SCENE, 1, "Transform");
  assert.match(removed || "", /name = "cube"\n\[entity\.MeshDraw\]/);
  assert.match(removeComponent(SCENE, 1, "MeshDraw") || "", /# the start\n\n\[\[entity\]\]\nname = "ball"/);
  assert.equal(removeComponent(SCENE, 1, "Nope"), null);
});

test("a key taken out, and fields of collision layers given the project's", () => {
  const { removeComponentKey, withLayers, layersInfo } = require("../sceneText");
  const text = setComponentKey(SCENE, 1, "Collider", "layers", '["player"]');
  const masked = setComponentKey(text || "", 1, "Collider", "mask", '[\n  "level",\n]');
  const back = removeComponentKey(masked || "", 1, "Collider", "mask");
  assert.equal(back, text, "the key, all its lines, out");
  assert.equal(removeComponentKey(text || "", 1, "Collider", "mask"), text, "not there: as it was");
  assert.equal(removeComponentKey(text || "", 1, "Nope", "mask"), text);
  assert.equal(removeComponentKey(SCENE, 9, "Collider", "mask"), null, "no such entity");

  const layers = layersInfo({ names: ["level", "player"], hits: { level: ["player"], player: ["level"] } });
  assert.deepEqual(layersInfo(null), { names: [], hits: {} });
  const model = {
    components: [
      { name: "Collider", fields: [{ key: "layers", value: ["player"], text: '["player"]' }] },
      { name: "Transform", fields: [{ key: "translation", value: [0, 0, 0] }] },
    ],
  };
  const given = withLayers(model, { Collider: ["layers", "mask"] }, layers);
  assert.deepEqual(given.components[0].fields.map((/** @type {any} */ f) => [f.key, f.default || false, f.layers === layers]), [
    ["layers", false, true],
    ["mask", true, true],
  ]);
  assert.equal(given.components[1], model.components[1], "others as they were");
});

test("the helper: a project's app, or an example in the okami source", () => {
  const project = path.join(path.sep, "work", "my-game");
  assert.deepEqual(helperRun(project).args, ["run", "--quiet", "-p", "app"]);
  const okami = path.resolve(__dirname, "..", "..", "..");
  const example = path.join(okami, "crates", "okami-examples", "projects", "static_mesh");
  const run = helperRun(example);
  assert.deepEqual(run.args, ["run", "--quiet", "--manifest-path", "../../../../Cargo.toml", "-p", "okami-examples", "--", "static_mesh"]);
  assert.equal(run.cwd, example);
});

const TREE = `[[entity]]
name = "ring"
[entity.Transform]

[[entity]]
name = "cube"
parent = "ring"
[entity.MeshDraw]
mesh = "meshes/cube.mesh.toml"

[[entity]]
[entity.Light]
`;

const { entities, hierarchy, addEntity, deleteEntity, renameEntity, reparentEntity } = require("../sceneText");

test("entities: names, parents, components, in file order; the hierarchy by name", () => {
  const list = entities(TREE);
  assert.deepEqual(list, [
    { index: 0, name: "ring", parent: null, components: ["Transform"] },
    { index: 1, name: "cube", parent: "ring", components: ["MeshDraw"] },
    { index: 2, name: null, parent: null, components: ["Light"] },
  ]);
  const { roots, children } = hierarchy(list);
  assert.deepEqual(roots, [0, 2]);
  assert.deepEqual(children.get(0), [1]);
  assert.deepEqual(entities(`[[entity]]\nname = 'lit "x"'\nparent = "a \\"b\\""\n`)[0], { index: 0, name: 'lit "x"', parent: 'a "b"', components: [] });
});

test("added at the end with a free name; under an unnamed parent, the parent is named", () => {
  const top = addEntity(TREE, null);
  assert.equal(top.index, 3);
  assert.ok(top.text.endsWith(`[entity.Light]\n\n[[entity]]\nname = "entity"\n`), top.text);
  const child = addEntity(top.text, 2);
  assert.deepEqual(entities(child.text).map((e) => [e.name, e.parent]), [
    ["ring", null], ["cube", "ring"], ["entity 2", null], ["entity", null], ["entity 3", "entity 2"],
  ]);
  assert.deepEqual(addEntity("", null), { text: `[[entity]]\nname = "entity"\n`, index: 0 });
});

test("deleted with everything under it", () => {
  assert.deepEqual(entities(deleteEntity(TREE, 0)).map((e) => e.components), [["Light"]]);
  assert.deepEqual(entities(deleteEntity(TREE, 1)).map((e) => e.name), ["ring", null]);
});

test("a scene's generators after its last entity are kept out of it", () => {
  const text = `${TREE}\n# The scene's generators.\n[generators.ball.outputs.mesh]\nkind = "mesh"\nvalue = { op = "sphere", radius = 0.5 }\n\n[generators.ball.layout]\nout = [1.0, 2.0]\n`;
  assert.deepEqual(entities(text)[2].components, ["Light"]);
  const gone = deleteEntity(text, 2);
  assert.ok(gone.includes("# The scene's generators.\n[generators.ball.outputs.mesh]") && gone.includes("[generators.ball.layout]"), gone);
  assert.ok(!gone.includes("[entity.Light]"), gone);
  // An array's lines aren't headers.
  const arrays = `[[entity]]\n[entity.Points]\nat = [\n  [1.0, 0.0],\n  [0.0, 1.0],\n]\n`;
  assert.equal(deleteEntity(arrays, 0).trim(), "");
});

test("renamed, its children following; a taken or empty name refused", () => {
  const text = renameEntity(TREE, 0, "orbit");
  assert.ok(text);
  assert.deepEqual(entities(text).map((e) => [e.name, e.parent]), [["orbit", null], ["cube", "orbit"], [null, null]]);
  assert.equal(renameEntity(TREE, 1, "ring"), null);
  assert.equal(renameEntity(TREE, 1, "  "), null);
  const named = renameEntity(TREE, 2, "sun");
  assert.ok(named && named.includes(`[[entity]]\nname = "sun"\n[entity.Light]`), named || "");
});

test("reparented, to the top, never under itself", () => {
  const under = reparentEntity(TREE, 2, 1);
  assert.ok(under);
  assert.deepEqual(entities(under)[2].parent, "cube");
  const top = reparentEntity(TREE, 1, null);
  assert.ok(top);
  assert.equal(entities(top)[1].parent, null);
  assert.ok(!top.includes("parent"));
  assert.equal(reparentEntity(TREE, 0, 1), null, "under its own child");
  assert.equal(reparentEntity(TREE, 0, 0), null);
});

// ---- animation tracks ----------------------------------------------------------------

const { tracks, animations, fps, trackFields, keyTrack, editTrack, editAnimation, setFps } = require("../sceneText");

const ANIMATED = `[[entity]]
name = "cube"
[entity.Transform]
translation = [0, 0, 0]
scale = 1.0

[[entity]]
name = "lamp"
[entity.Light]
intensity = 2.0

# Over and over.
[[animation]]
name = "bounce"
length = 4
loop = true

[[track]]
animation = "bounce"
entity = "cube"
field = "Mover.position"
keys = [
  { time = 0, value = [0, 0, 0] },
  { time = 2, value = [0, 1, 0], interpolation = "linear" },
]

# The lamp's flicker.
[[track]]
entity = "lamp"
field = "Light.intensity"
keys = [{ time = 0.5, value = 1.0 }, { time = 1, value = 3 }]
`;

test("tracks are read in file order, keys and all; entities end before them", () => {
  const list = tracks(ANIMATED);
  assert.deepEqual(
    list.map((t) => [t.animation, t.entity, t.field, t.keys]),
    [
      ["bounce", "cube", "Mover.position", [{ time: 0, value: [0, 0, 0] }, { time: 2, value: [0, 1, 0], interpolation: "linear" }]],
      ["main", "lamp", "Light.intensity", [{ time: 0.5, value: 1 }, { time: 1, value: 3 }]],
    ],
  );
  assert.deepEqual(entities(ANIMATED).map((e) => e.components), [["Transform"], ["Light"]]);
  assert.deepEqual([...trackFields(ANIMATED, "cube")], ["Mover.position"]);
  assert.deepEqual([...trackFields(ANIMATED, "cube", "main")], []);
  const cube = entityModel(ANIMATED, 0);
  assert.deepEqual(cube && cube.components[0].fields.map((f) => [f.key, !!f.animated]), [["translation", false], ["scale", false]]);
  // Unreadable keys: null (the Timeline says why), the rest still read.
  assert.equal(tracks(`[[track]]\nentity = "a"\nfield = "A.b"\nkeys = [{ time = 0, value = "x" }]\n`)[0].keys, null);
});

test("animations: declared ones in order, then those only tracks name; the frame rate", () => {
  assert.deepEqual(
    animations(ANIMATED).map((a) => [a.name, a.length, a.loop, a.autoplay, !!a.range]),
    [["bounce", 4, true, true, true], ["main", null, false, true, false]],
  );
  assert.equal(fps(ANIMATED), 24);
  assert.equal(fps(`[timeline]\nfps = 30\n`), 30);
  const set = setFps(ANIMATED, 30);
  assert.ok(set && set.includes(`intensity = 2.0\n\n[timeline]\nfps = 30\n\n# Over and over.\n[[animation]]`), set || "");
  assert.equal(fps(setFps(set || "", 12) || ""), 12);
  assert.equal(setFps(ANIMATED, 0), null);
  assert.equal(fps(setFps("", 60) || ""), 60);
});

test("keying: a new key, a key replaced at its time, a new track at the end", () => {
  const added = keyTrack(ANIMATED, "bounce", "cube", "Mover.position", 1, [5, 0, 0]);
  assert.ok(added);
  assert.deepEqual(tracks(added)[0].keys?.map((k) => k.time), [0, 1, 2]);
  assert.ok(added.includes(`keys = [\n  { time = 0, value = [0, 0, 0] },\n  { time = 1, value = [5, 0, 0] },\n  { time = 2, value = [0, 1, 0], interpolation = "linear" },\n]`), added);
  const replaced = keyTrack(ANIMATED, "bounce", "cube", "Mover.position", 2, [9, 9, 9]);
  assert.deepEqual(replaced && tracks(replaced)[0].keys?.[1], { time: 2, value: [9, 9, 9], interpolation: "linear" });
  const fresh = keyTrack(ANIMATED, "main", "lamp", "Light.range", 0.25, 2);
  assert.ok(fresh && fresh.endsWith(`[[track]]\nentity = "lamp"\nfield = "Light.range"\nkeys = [\n  { time = 0.25, value = 2 },\n]\n`), fresh || "");
  // Another animation's track of that field: a new one in this animation.
  const other = keyTrack(ANIMATED, "main", "cube", "Mover.position", 0, [1, 1, 1]);
  assert.ok(other && other.endsWith(`[[track]]\nentity = "cube"\nfield = "Mover.position"\nkeys = [\n  { time = 0, value = [1, 1, 1] },\n]\n`), other || "");
  const named = keyTrack(ANIMATED, "wave", "lamp", "Light.intensity", 0, 1);
  assert.ok(named && named.includes(`[[track]]\nanimation = "wave"\nentity = "lamp"`), named || "");
  assert.deepEqual(named && animations(named).map((a) => a.name), ["bounce", "main", "wave"]);
  // Shapes: a number on a track of lists is spread; a list on a track of numbers spreads its keys.
  const spread = keyTrack(ANIMATED, "bounce", "cube", "Mover.position", 3, 1);
  assert.deepEqual(spread && tracks(spread)[0].keys?.[2].value, [1, 1, 1]);
  const widened = keyTrack(ANIMATED, "main", "lamp", "Light.intensity", 2, [1, 2]);
  assert.deepEqual(widened && tracks(widened)[1].keys?.map((k) => k.value), [[1, 1], [3, 3], [1, 2]]);
  assert.equal(keyTrack(ANIMATED, "main", "cube", "translation", 0, 1), null, "not Component.field");
  assert.equal(keyTrack(ANIMATED, "main", "cube", "Mover.position", -1, [0, 0, 0]), null);
  assert.equal(keyTrack(ANIMATED, "main", "cube", "Mover.position", 0, "x"), null);
  // True and false: a track of their own kind.
  const on = keyTrack(ANIMATED, "main", "lamp", "Light.on", 0, true) || "";
  assert.ok(on.endsWith(`field = "Light.on"\nkeys = [\n  { time = 0, value = true },\n]\n`), on);
  const off = keyTrack(on, "main", "lamp", "Light.on", 1, false) || "";
  assert.deepEqual(tracks(off).at(-1)?.keys?.map((k) => k.value), [true, false]);
  assert.equal(keyTrack(on, "main", "lamp", "Light.on", 1, 0.5), null, "not numbers with them");
  const edited = editTrack(on, { kind: "set_key", key: 0, value: false, track: tracks(on).length - 1, entity: "lamp", field: "Light.on" });
  assert.deepEqual(tracks(edited || "").at(-1)?.keys?.[0].value, false);
  assert.equal(keyTrack(ANIMATED, "main", "cube", "Transform.scale", 0, true), null, "a scale isn't one");
  assert.equal(keyTrack(ANIMATED, "", "cube", "Mover.position", 0, 1), null);
});

test("timeline edits: move (onto another replaces it), change, delete; checked against the track", () => {
  const at = (/** @type {number} */ track) => ({ track, ...(track === 0 ? { entity: "cube", field: "Mover.position" } : { entity: "lamp", field: "Light.intensity" }) });
  const moved = editTrack(ANIMATED, { kind: "set_key", ...at(1), key: 0, time: 1.5 });
  assert.deepEqual(moved && tracks(moved)[1].keys, [{ time: 1, value: 3 }, { time: 1.5, value: 1 }]);
  const onto = editTrack(ANIMATED, { kind: "set_key", ...at(1), key: 0, time: 1 });
  assert.deepEqual(onto && tracks(onto)[1].keys, [{ time: 1, value: 1 }]);
  const smooth = editTrack(ANIMATED, { kind: "set_key", ...at(0), key: 1, interpolation: "bezier", value: [1, 1, 1] });
  assert.deepEqual(smooth && tracks(smooth)[0].keys?.[1], { time: 2, value: [1, 1, 1] });
  const stepped = editTrack(ANIMATED, { kind: "set_key", ...at(0), key: 0, interpolation: "constant" });
  assert.deepEqual(stepped && tracks(stepped)[0].keys?.[0], { time: 0, value: [0, 0, 0], interpolation: "constant" });
  const fewer = editTrack(ANIMATED, { kind: "delete_key", ...at(0), key: 0 });
  assert.equal(fewer && tracks(fewer)[0].keys?.length, 1);
  const none = editTrack(fewer || "", { kind: "delete_key", ...at(0), key: 0 });
  assert.deepEqual(none && tracks(none).map((t) => t.entity), ["lamp"], "its last key: the track goes");
  const gone = editTrack(ANIMATED, { kind: "delete_track", ...at(1) });
  assert.ok(gone && !gone.includes("lamp's flicker") && !gone.includes("Light.intensity\""), gone || "");
  assert.ok(gone && gone.endsWith(`]\n`) && !gone.includes("\n\n\n"), gone || "");
  // The text changed meanwhile (another track at that index): refused.
  assert.equal(editTrack(ANIMATED, { kind: "delete_track", track: 1, entity: "cube", field: "Mover.position" }), null);
  assert.equal(editTrack(ANIMATED, { kind: "set_key", ...at(0), key: 7, time: 1 }), null);
  assert.equal(editTrack(ANIMATED, { kind: "set_track", ...at(0), loop: true }), null, "loops are the animation's");
});

test("animation edits: add, set (its table made if only tracks name it), rename, delete", () => {
  const added = editAnimation(ANIMATED, { kind: "add", name: "wave" });
  assert.ok(added && added.includes(`loop = true\n\n[[animation]]\nname = "wave"\n\n[[track]]`), added || "");
  assert.equal(editAnimation(ANIMATED, { kind: "add", name: "bounce" }), null, "taken");
  assert.equal(editAnimation(ANIMATED, { kind: "add", name: " " }), null);
  const once = editAnimation(ANIMATED, { kind: "set", name: "bounce", loop: false, autoplay: false, length: null });
  assert.ok(once && once.includes(`[[animation]]\nname = "bounce"\nautoplay = false\n\n[[track]]`), once || "");
  const long = editAnimation(ANIMATED, { kind: "set", name: "bounce", length: 6.5 });
  assert.deepEqual(long && animations(long)[0].length, 6.5);
  assert.equal(editAnimation(ANIMATED, { kind: "set", name: "bounce", length: -1 }), null);
  const main = editAnimation(ANIMATED, { kind: "set", name: "main", loop: true });
  assert.deepEqual(main && animations(main).map((a) => [a.name, a.loop, !!a.range]), [["bounce", true, true], ["main", true, true]]);
  const renamed = editAnimation(ANIMATED, { kind: "rename", name: "bounce", to: "hop" });
  assert.deepEqual(renamed && tracks(renamed).map((t) => t.animation), ["hop", "main"]);
  assert.ok(renamed && renamed.includes(`name = "hop"`) && !renamed.includes("bounce"), renamed || "");
  const intoMain = editAnimation(editAnimation(ANIMATED, { kind: "rename", name: "main", to: "flicker" }) || "", { kind: "rename", name: "bounce", to: "main" });
  assert.ok(intoMain && !intoMain.includes(`animation = "main"`), intoMain || "");
  assert.deepEqual(intoMain && tracks(intoMain).map((t) => t.animation), ["main", "flicker"]);
  assert.equal(editAnimation(ANIMATED, { kind: "rename", name: "bounce", to: "main" }), null, "taken");
  const deleted = editAnimation(ANIMATED, { kind: "delete", name: "bounce" });
  assert.ok(deleted && !deleted.includes("bounce") && !deleted.includes("Over and over") && !deleted.includes("\n\n\n"), deleted || "");
  assert.deepEqual(deleted && tracks(deleted).map((t) => t.entity), ["lamp"]);
  assert.equal(editAnimation(ANIMATED, { kind: "delete", name: "nope" }), null);
});

test("a Transform is one track: a key made holds all of it; rotations near their neighbours", () => {
  const SCENE = `[[entity]]
name = "cube"
[entity.Transform]
translation = [0, 0, 0]

[[track]]
entity = "cube"
field = "Transform"
keys = [
  { time = 0, rotation_degrees = [0, 0, 0], interpolation = "linear" },
  { time = 2, rotation_degrees = [0, 180, 0] },
]
`;
  assert.deepEqual(tracks(SCENE)[0].keys, [
    { time: 0, rotation_degrees: [0, 0, 0], interpolation: "linear" },
    { time: 2, rotation_degrees: [0, 180, 0] },
  ]);
  assert.deepEqual([...trackFields(SCENE, "cube")], ["Transform.rotation_degrees"]);
  // Properties: the parts keyed are animated.
  const model = entityModel(keyTrack(SCENE, "main", "cube", "Transform.translation", 1, [0, 2, 0]) || "", 0);
  assert.deepEqual(model && model.components[0].fields.map((f) => [f.key, !!f.animated]), [["translation", true]]);
  // A translation at a new time: the whole Transform keyed, turned as the track has it, the scale the entity's.
  const moved = keyTrack(SCENE, "main", "cube", "Transform.translation", 1, [0, 2, 0]);
  assert.deepEqual(moved && tracks(moved).length, 1);
  assert.ok(moved && moved.includes(`  { time = 1, translation = [0, 2, 0], rotation_degrees = [0, 90, 0], scale = 1 },\n`), moved || "");
  assert.deepEqual(moved && [...trackFields(moved, "cube")], ["Transform.translation", "Transform.rotation_degrees", "Transform.scale"]);
  // At a key's time: that key gets it, its rotation and interpolation kept.
  const both = keyTrack(SCENE, "main", "cube", "Transform.translation", 0, [1, 0, 0]);
  assert.ok(both && both.includes(`{ time = 0, translation = [1, 0, 0], rotation_degrees = [0, 0, 0], scale = 1, interpolation = "linear" }`), both || "");
  // A rotation as the gizmo reads it (X 180, Y 45, Z 180 is Y 135): near its neighbours.
  const turned = keyTrack(SCENE, "main", "cube", "Transform.rotation_degrees", 1.5, [180, 45, 180]);
  assert.deepEqual(turned && tracks(turned)[0].keys?.[1], { time: 1.5, translation: [0, 0, 0], rotation_degrees: [0, 135, 0], scale: 1 });
  // An even scale as a number; a new track for an entity with none.
  const fresh = keyTrack(SCENE, "pop", "cube", "Transform.scale", 0, [2, 2, 2]);
  assert.ok(fresh && fresh.endsWith(`[[track]]\nanimation = "pop"\nentity = "cube"\nfield = "Transform"\nkeys = [\n  { time = 0, translation = [0, 0, 0], rotation_degrees = [0, 0, 0], scale = 2 },\n]\n`), fresh || "");
  // The entity's own Transform, a quaternion's rotation in degrees; one not in the file (a prefab's): not guessed.
  const placed = SCENE.replace("translation = [0, 0, 0]", "translation = [1, 2, 3]\nrotation = [0, 0.70710678, 0, 0.70710678]\nscale = [1, 2, 1]");
  assert.deepEqual(tracks(keyTrack(placed, "pop", "cube", "Transform.translation", 0, [4, 5, 6]) || "")[1].keys, [
    { time: 0, translation: [4, 5, 6], rotation_degrees: [0, 90, 0], scale: [1, 2, 1] },
  ]);
  assert.deepEqual(tracks(keyTrack(SCENE, "pop", "elsewhere", "Transform.scale", 0, 2) || "")[1].keys, [{ time: 0, scale: 2 }]);
  assert.equal(keyTrack(SCENE, "main", "cube", "Transform.rotation", 0, [0, 0, 0, 1]), null, "parts as files key them");
  // The Timeline: a part changed.
  const at = { track: 0, entity: "cube", field: "Transform" };
  const set = editTrack(both || "", { kind: "set_key", ...at, key: 0, part: "translation", value: [5, 0, 0] });
  assert.deepEqual(set && tracks(set)[0].keys?.[0].translation, [5, 0, 0]);
  assert.equal(editTrack(both || "", { kind: "set_key", ...at, key: 0, part: "translation", value: null }), null, "a part isn't taken away");
  assert.equal(editTrack(SCENE, { kind: "set_key", ...at, key: 0, part: "scale", value: [1, 2] }), null);
  // Removing the Transform removes its track.
  const removed = removeComponent(SCENE, 0, "Transform");
  assert.deepEqual(removed && tracks(removed), []);
});

test("renaming an entity renames its tracks; deleting it or the component deletes them", () => {
  const renamed = renameEntity(ANIMATED, 0, "box");
  assert.deepEqual(renamed && tracks(renamed).map((t) => t.entity), ["box", "lamp"]);
  assert.deepEqual(tracks(deleteEntity(ANIMATED, 1)).map((t) => t.entity), ["cube"]);
  const removed = removeComponent(ANIMATED, 1, "Light");
  assert.deepEqual(removed && tracks(removed).map((t) => t.entity), ["cube"]);
  assert.equal(removeComponent(ANIMATED, 1, "Transform"), null);
});

test("state machine edits: machines, states, transitions, and animations renamed into them", () => {
  const { editMachine, editAnimation } = require("../sceneText");
  /** @param {string | null} t */
  const ok = (t) => {
    assert.ok(t !== null);
    return /** @type {string} */ (t);
  };
  let text = `[[animation]]\nname = "open"\nlength = 1.0\n\n[[animation]]\nname = "idle"\nlength = 2.0\nloop = true\n`;
  text = ok(editMachine(text, { kind: "add_machine", name: "door" }));
  assert.equal(editMachine(text, { kind: "add_machine", name: "door" }), null, "taken");
  text = ok(editMachine(text, { kind: "add_state", machine: "door", name: "closed", place: [0, 0] }));
  text = ok(editMachine(text, { kind: "add_state", machine: "door", name: "open", place: [200, 40] }));
  assert.equal(editMachine(text, { kind: "add_state", machine: "door", name: "*", place: [0, 0] }), null);
  text = ok(editMachine(text, { kind: "set_initial", machine: "door", state: "closed" }));
  text = ok(editMachine(text, { kind: "set_animations", machine: "door", name: "open", animations: ["open"] }));
  text = ok(editMachine(text, { kind: "set_animations", machine: "door", name: "closed", animations: ["idle"] }));
  text = ok(editMachine(text, { kind: "add_transition", machine: "door", from: "closed", to: "open", trigger: "push" }));
  text = ok(editMachine(text, { kind: "add_transition", machine: "door", from: "*", to: "closed", trigger: "reset" }));
  assert.equal(editMachine(text, { kind: "add_transition", machine: "door", from: "ajar", to: "open", trigger: "x" }), null);
  text = ok(editMachine(text, { kind: "set_transition", machine: "door", index: 0, duration: 0.5, animation: "open" }));
  // From any state: only a trigger.
  assert.equal(editMachine(text, { kind: "set_transition", machine: "door", index: 1, on_finish: true }), null);
  text = ok(editMachine(text, { kind: "places", machine: "door", places: [["closed", [10, 20]]] }));
  assert.match(text, /\[\[machine\]\]\nname = "door"\ninitial = "closed"\n/);
  assert.match(text, /\[\[state\]\]\nmachine = "door"\nname = "closed"\nanimations = \["idle"\]\nplace = \[10, 20\]\n/);
  assert.match(text, /\[\[transition\]\]\nmachine = "door"\nfrom = "closed"\nto = "open"\ntrigger = "push"\nduration = 0.5\nanimation = "open"\n/);

  // A trigger or finishing: one or the other.
  let finished = ok(editMachine(text, { kind: "set_transition", machine: "door", index: 0, on_finish: true }));
  assert.match(finished, /to = "open"\non_finish = true\nduration/);
  assert.doesNotMatch(finished, /trigger = "push"/);
  finished = ok(editMachine(finished, { kind: "set_transition", machine: "door", index: 0, trigger: "shove" }));
  assert.match(finished, /to = "open"\ntrigger = "shove"\nduration/);
  assert.doesNotMatch(finished, /on_finish/);

  // Renaming a state renames it in transitions and the initial state.
  const renamed = ok(editMachine(text, { kind: "rename_state", machine: "door", name: "closed", to: "shut" }));
  assert.match(renamed, /initial = "shut"/);
  assert.match(renamed, /from = "shut"/);
  assert.match(renamed, /to = "shut"/);
  assert.doesNotMatch(renamed, /"closed"/);

  // Renaming or deleting an animation reaches the states and transitions playing it.
  const anim = ok(editAnimation(text, { kind: "rename", name: "open", to: "swing" }));
  assert.match(anim, /animations = \["swing"\]/);
  assert.match(anim, /animation = "swing"/);
  const gone = ok(editAnimation(text, { kind: "delete", name: "open" }));
  assert.doesNotMatch(gone, /"open"\]|animation = "open"/);
  assert.match(gone, /name = "open"\nplace/, "the state named open stays");
  // Machines written before the animations: still the right table goes.
  const first = text.slice(text.indexOf("[[machine]]")) + "\n" + text.slice(0, text.indexOf("[[machine]]"));
  const goneFirst = ok(editAnimation(first, { kind: "delete", name: "open" }));
  assert.match(goneFirst, /\[\[animation\]\]\nname = "idle"\nlength = 2.0\nloop = true/);
  assert.doesNotMatch(goneFirst, /length = 1.0/);

  // Deleting a state deletes its transitions and clears the initial state.
  const noClosed = ok(editMachine(text, { kind: "delete_state", machine: "door", name: "closed" }));
  assert.doesNotMatch(noClosed, /closed|initial|\[\[transition\]\]/);
  // Deleting a transition by its index in its machine.
  const one = ok(editMachine(text, { kind: "delete_transition", machine: "door", index: 0 }));
  assert.doesNotMatch(one, /push/);
  assert.match(one, /trigger = "reset"/);
  // Renaming a machine renames its tables; deleting it deletes them.
  const renamedMachine = ok(editMachine(text, { kind: "rename_machine", name: "door", to: "gate" }));
  assert.equal((renamedMachine.match(/machine = "gate"/g) || []).length, 4);
  const noMachine = ok(editMachine(text, { kind: "delete_machine", name: "door" }));
  assert.doesNotMatch(noMachine, /machine|state|transition/);
  assert.match(noMachine, /name = "idle"/);
});

test("dropping assets: a scene or mesh placed as a new entity, a material onto one", () => {
  const { dropAsset, entities } = require("../sceneText");
  const file = "scenes/main.scene.toml";
  const text = `[[entity]]\nname = "cube"\n[entity.Transform]\n[entity.MeshDraw]\nmesh = "#cube.mesh"\nmaterial = "#cube.material"\n\n[[entity]]\nname = "sun"\n[entity.Light]\n`;
  /** @param {any} result */
  const ok = (result) => {
    assert.ok(!("error" in result), result.error);
    return result;
  };
  const lamp = ok(dropAsset(text, { kind: "scene", path: "props/lamp.scene.toml", point: [1, 0, -2.00004], entity: null, file }));
  const placed = entities(lamp.text)[lamp.index];
  assert.equal(placed.name, "lamp");
  assert.deepEqual(placed.components, ["Transform", "PrefabInstance"]);
  assert.match(lamp.text, /translation = \[1, 0, -2\]\n\[entity.PrefabInstance\]\nprefab = "props\/lamp.scene.toml"/);

  // This scene's own output: written as its part; no material (the default).
  const rock = ok(dropAsset(text, { kind: "mesh", path: `${file}#rock.mesh`, point: [0, 0, 0], entity: 1, file }));
  assert.equal(entities(rock.text)[rock.index].name, "rock");
  assert.match(rock.text, /\[entity.MeshDraw\]\nmesh = "#rock.mesh"\n?$/);
  // Another file's output, in full.
  const other = ok(dropAsset(text, { kind: "mesh", path: "lib/rocks.gen.toml#boulder.mesh", point: [0, 0, 0], entity: null, file }));
  assert.match(other.text, /mesh = "lib\/rocks.gen.toml#boulder.mesh"/);

  // A material: onto the entity under the pointer, if it draws a mesh.
  const painted = ok(dropAsset(text, { kind: "material", path: "lib/rocks.gen.toml#moss.material", point: [0, 0, 0], entity: 0, file }));
  assert.equal(painted.index, 0);
  assert.match(painted.text, /material = "lib\/rocks.gen.toml#moss.material"/);
  assert.doesNotMatch(painted.text, /#cube.material/);
  assert.ok("error" in dropAsset(text, { kind: "material", path: "m.gen.toml#a.material", point: [0, 0, 0], entity: 1, file }), "the sun has no mesh");
  assert.ok("error" in dropAsset(text, { kind: "material", path: "m.gen.toml#a.material", point: [0, 0, 0], entity: null, file }), "nothing under it");
  assert.ok("error" in dropAsset(text, { kind: "scene", path: file, point: [0, 0, 0], entity: null, file }), "not inside itself");
  assert.ok("error" in dropAsset(text, { kind: "texture", path: "t.png", point: [0, 0, 0], entity: null, file }));
});

test("copied entities paste renamed, under their own parent or the one given", () => {
  const { copyEntities, pasteEntities, entities } = require("../sceneText");
  const scene = `[[entity]]
name = "ring"
[entity.Transform]
translation = [0, 1, 0]

[[entity]]
name = "lamp"
parent = "ring"
[entity.Light]
intensity = 2

[[entity]]
name = "bulb"
parent = "lamp"

[[entity]]
name = "floor"

# a generator after the entities
[generators.g]
`;
  const clip = /** @type {string} */ (copyEntities(scene, 1));
  assert.strictEqual(clip, `[[entity]]\nname = "lamp"\nparent = "ring"\n[entity.Light]\nintensity = 2\n\n[[entity]]\nname = "bulb"\nparent = "lamp"\n`);
  assert.strictEqual(copyEntities(scene, 9), null);

  // Nothing selected: beside the original (its parent is here).
  const same = pasteEntities(scene, clip, undefined);
  assert.ok("text" in same);
  const list = entities(same.text);
  assert.deepStrictEqual(
    list.map((e) => [e.name, e.parent]),
    [["ring", null], ["lamp", "ring"], ["bulb", "lamp"], ["floor", null], ["lamp 2", "ring"], ["bulb 2", "lamp 2"]],
  );
  assert.strictEqual(same.index, 4, "the pasted top one");
  assert.match(same.text, /\[generators\.g\]/, "the generator kept");
  assert.match(same.text, /name = "lamp 2"\nparent = "ring"\n\[entity\.Light\]\nintensity = 2/, "its components too");

  // Pasted again: the next free names; under the floor; at the top.
  const again = pasteEntities(same.text, clip, undefined);
  assert.ok("text" in again);
  assert.deepStrictEqual(entities(again.text).slice(6).map((e) => e.name), ["lamp 3", "bulb 3"]);
  const under = pasteEntities(scene, clip, 3);
  assert.ok("text" in under);
  assert.deepStrictEqual(entities(under.text)[4].parent, "floor");
  const top = pasteEntities(scene, clip, null);
  assert.ok("text" in top);
  assert.deepStrictEqual(entities(top.text)[4].parent, null);

  // Into a scene without the parent: at the top.
  const elsewhere = pasteEntities(`[[entity]]\nname = "camera"\n`, clip, undefined);
  assert.ok("text" in elsewhere);
  assert.deepStrictEqual(entities(elsewhere.text).map((e) => [e.name, e.parent]), [["camera", null], ["lamp", null], ["bulb", "lamp"]]);

  // Not entities: refused.
  assert.ok("error" in pasteEntities(scene, "hello", undefined));
  assert.ok("error" in pasteEntities(scene, "[generators.x]\nout = 1\n", undefined));
});

test("several entities copy, paste and delete together", () => {
  const { copyEntities, pasteEntities, deleteEntity, entities } = require("../sceneText");
  const scene = `[[entity]]
name = "ring"

[[entity]]
name = "lamp"
parent = "ring"

[[entity]]
name = "floor"

[[entity]]
name = "wall"
`;
  // The ring takes its lamp; the lamp chosen too isn't copied twice.
  const clip = /** @type {string} */ (copyEntities(scene, [0, 1, 3]));
  assert.deepStrictEqual(entities(clip).map((e) => e.name), ["ring", "lamp", "wall"]);
  const pasted = pasteEntities(scene, clip, undefined);
  assert.ok("text" in pasted);
  assert.deepStrictEqual(entities(pasted.text).slice(4).map((e) => [e.name, e.parent]), [["ring 2", null], ["lamp 2", "ring 2"], ["wall 2", null]]);
  assert.deepStrictEqual(pasted.tops, [4, 6], "the top ones, to select");
  assert.deepStrictEqual(entities(deleteEntity(scene, [0, 3])).map((e) => e.name), ["floor"]);
  assert.strictEqual(copyEntities(scene, []), null);
});

test("a view's whole new text is written only over the text it was made from", () => {
  assert.strictEqual(require("../sceneText").textIfStill("a", { base: "a", text: "b" }), "b");
  assert.strictEqual(require("../sceneText").textIfStill("a2", { base: "a", text: "b" }), null);
  assert.strictEqual(require("../sceneText").textIfStill("a", { text: "b" }), null);
});

test("the scene's behaviours' names, for an entity's Behaviour.graph", () => {
  const { behaviourNames } = require("../sceneText");
  const text = [
    "[[entity]]",
    "[entity.Behaviour]",
    'graph = "door"',
    "[behaviours.door]",
    "[behaviours.door.nodes]",
    "[behaviours.lamp.variables]",
    '[behaviours."big gate".nodes]',
    "# [behaviours.commented]",
  ].join("\n");
  assert.deepEqual(behaviourNames(text), ["door", "lamp", "big gate"]);
});

test("an entity's behaviours: read in either form, written as one list", () => {
  const { behaviourRuns, setBehaviours, behaviourInfo, entityModel } = require("../sceneText");
  const scene = (behaviour) =>
    [
      "[[entity]]",
      'name = "door"',
      behaviour,
      "",
      "[[entity]]",
      'name = "other"',
      "",
      "[behaviours.door.variables]",
      "speed = 1.0 # how fast",
      "open = false",
      "[behaviours.door.nodes]",
      'go = { op = "on_tick" }',
      "[behaviours.blink.variables]",
      "rate = [1, 2, 3]",
    ].join("\n");
  const one = scene('[entity.Behaviour]\ngraph = "door"\nspeed = 2.5');
  assert.deepEqual(behaviourRuns(one, 0), [{ graph: "door", values: { speed: 2.5 } }]);
  assert.equal(behaviourRuns(one, 1), null, "no Behaviour table");
  assert.deepEqual(behaviourInfo(one), [
    { name: "door", variables: [{ key: "speed", value: 1, text: "1.0" }, { key: "open", value: false, text: "false" }] },
    { name: "blink", variables: [{ key: "rate", value: [1, 2, 3], text: "[1, 2, 3]" }] },
  ]);

  // Written as a list: the single form's keys go, the next entity untouched.
  const two = setBehaviours(one, 0, [{ graph: "door", values: { speed: 2.5 } }, { graph: "blink", values: {} }]);
  assert.ok(two);
  assert.ok(two.includes('[entity.Behaviour]\nrun = [\n  { graph = "door", speed = 2.5 },\n  { graph = "blink" },\n]\n\n[[entity]]\nname = "other"'), two);
  assert.ok(!/^graph =/m.test(two));
  assert.deepEqual(behaviourRuns(two, 0), [
    { graph: "door", values: { speed: 2.5 } },
    { graph: "blink", values: {} },
  ]);
  // A number like the graph's: speed is 1.0, so 3 is written 3.0.
  const float = setBehaviours(one, 0, [{ graph: "door", values: { speed: 3 } }]);
  assert.ok(float.includes('{ graph = "door", speed = 3.0 }'), float);
  // Rewritten again over the list; none left: an empty list.
  const none = setBehaviours(two, 0, []);
  assert.deepEqual(behaviourRuns(none, 0), []);
  assert.ok(none.includes("[entity.Behaviour]\nrun = []\n"), none);
  // An entity with no table gets one; the model carries both.
  const added = setBehaviours(one, 1, [{ graph: "blink" }]);
  assert.deepEqual(behaviourRuns(added, 1), [{ graph: "blink", values: {} }]);
  const model = entityModel(added, 1);
  assert.deepEqual(model.runs, [{ graph: "blink", values: {} }]);
  assert.equal(model.behaviours.length, 2);
});

test("fields a tool writes aren't shown", () => {
  const text = `[[entity]]
name = "grid"
[entity.VoxelGrid]
cell = [1, 1, 1]
chunk = [8, 8, 8]
palette = { 1 = "block" }
cells = "AQgAAA"
`;
  const model = entityModel(text, 0);
  assert.ok(model);
  const shown = withoutToolFields(model, { VoxelGrid: ["palette", "cells"] });
  assert.deepEqual(
    shown.components.find((c) => c.name === "VoxelGrid")?.fields.map((f) => f.key),
    ["cell", "chunk"],
  );
  assert.deepEqual(withoutToolFields(model, {}), model, "nothing hidden without a list");
});

test("an entity a brush made: shown from its components, overridden under its grid", () => {
  const text = `[[entity]]
name = "grid"
[entity.VoxelGrid]
cell = [1, 1, 1]
`;
  const made = { grid: 0, cell: [1, 0, -1], name: "top" };
  const components = [
    { name: "Transform", text: "translation = [0.5, 1, 0.5]" },
    { name: "Tile", text: 'paint = "white"\ngoal = "none"' },
  ];
  const model = madeModel(made, components);
  assert.ok(model);
  assert.equal(model.name, "top");
  assert.deepEqual(model.made, made);
  assert.deepEqual(
    model.components.map((c) => [c.name, c.fields.map((f) => f.key)]),
    [["Transform", ["translation"]], ["Tile", ["paint", "goal"]]],
  );

  const added = addOverride(text, made, components, ["Tile"]);
  assert.ok(added);
  assert.equal(added.index, 1);
  const override = entityModel(added.text, 1);
  assert.ok(override);
  assert.equal(override.name, "top (1, 0, -1)");
  assert.equal(override.parent, "grid");
  assert.deepEqual(
    override.components.map((c) => [c.name, c.fields.map((f) => f.text)]),
    [["BrushOverride", ["[1, 0, -1]", '"top"']], ["Tile", ['"white"', '"none"']]],
    "only what's carried, as it was",
  );
  // A chunk generator's: its chunk and generator.
  const chunked = addOverride(text, { grid: 0, chunk: [0, 0, 0], generator: "maze", name: "wall.3" }, [], []);
  assert.ok(chunked && /chunk = \[0, 0, 0\]\ngenerator = "maze"\nname = "wall.3"/.test(chunked.text), chunked && chunked.text);
  assert.equal(addOverride(text, { ...made, grid: 5 }, components, []), null, "no grid");
});

test("an override shows its brush's components dimmed; one is copied whole", () => {
  const text = `[[entity]]
name = "top (0, 0, 0)"
[entity.BrushOverride]
cell = [0, 0, 0]
name = "top"
[entity.Tile]
paint = "blue"
`;
  const model = entityModel(text, 0);
  assert.ok(model);
  const world = [
    { name: "Tile", text: 'paint = "blue"' },
    { name: "Transform", text: "translation = [0, 0.5, 0]\nscale = [0.86, 0.86, 0.06]" },
    { name: "BrushOverride", text: "cell = [0, 0, 0]" },
  ];
  const shown = withBrushComponents(model, world);
  assert.deepEqual(
    shown.components.map((c) => [c.name, !!(/** @type {any} */ (c).brush), c.fields.map((f) => !!(/** @type {any} */ (f).default))]),
    [["BrushOverride", false, [false, false]], ["Tile", false, [false]], ["Transform", true, [true, true]]],
    "the file's own first, then the brush's, not written",
  );
  const copied = addComponent(text, 0, "Transform", world[1].text);
  assert.ok(copied);
  const after = entityModel(copied, 0);
  assert.deepEqual(after?.components.find((c) => c.name === "Transform")?.fields.map((f) => f.text), ["[0, 0.5, 0]", "[0.86, 0.86, 0.06]"]);
});

const EMITTERS = `[[entity]]
name = "fire"
[entity.ParticleEmitter]
particles = "effects/embers.particles.toml"
rate = 25.0   # fewer
values = { color = [0.4, 0.85, 1.0, 1.0], heat = 1.0, old = 2.0 }

[[entity]]
name = "plain"
[entity.ParticleEmitter]
particles = "#sparks.particles"

[[entity]]
name = "table"
[entity.ParticleEmitter]
particles = "#sparks.particles"
[entity.ParticleEmitter.values]
heat = 2.0
`;
const EFFECTS = {
  "effects/embers.particles.toml": { rate: "45.0", values: [{ field: "color", value: "[1.0, 0.7, 0.25, 1.0]" }, { field: "heat", value: "1.0" }, { field: "swirls", value: "2.5" }] },
  "scenes/a.scene.toml#sparks.particles": { rate: "10.0", values: [{ field: "heat", value: "1.0" }] },
};

test("an emitter's settings: its effect's own where it sets none, one it hasn't warned of", () => {
  const { entityModel, withEffects, valuesElsewhere } = require("../sceneText");
  const fields = (/** @type {number} */ i, effects = EFFECTS) => {
    const model = entityModel(EMITTERS, i);
    assert.ok(model);
    return withEffects(model, effects, "scenes/a.scene.toml", valuesElsewhere(EMITTERS, i)).components[0].fields;
  };
  const short = fields(0).map((/** @type {any} */ f) => [f.key, f.value, !!f.default, !!f.warning]);
  assert.deepEqual(short, [
    ["particles", "effects/embers.particles.toml", false, false],
    ["rate", 25, false, false],
    ["values.color", [0.4, 0.85, 1, 1], false, false],
    ["values.heat", 1, false, false],
    ["values.swirls", 2.5, true, false],
    ["values.old", 2, false, true],
  ]);
  // An output of the scene's own, nothing set.
  assert.deepEqual(fields(1).map((/** @type {any} */ f) => [f.key, f.value, !!f.default]).slice(1), [["rate", 10, true], ["values.heat", 1, true]]);
  // Not loaded: as the file has it. Its values a table: not shown as if it had none.
  assert.deepEqual(fields(0, /** @type {any} */ ({})).map((/** @type {any} */ f) => f.key), ["particles", "rate", "values"]);
  assert.deepEqual(fields(2).map((/** @type {any} */ f) => f.key), ["particles", "rate", "values"]);
});

test("a setting changed or given back leaves the others as written", () => {
  const { setEffectValue } = require("../sceneText");
  assert.match(setEffectValue(EMITTERS, 0, "heat", 2, "1.0") ?? "", /values = \{ color = \[0\.4, 0\.85, 1\.0, 1\.0\], heat = 2\.0, old = 2\.0 \}/);
  assert.match(setEffectValue(EMITTERS, 0, "color", null) ?? "", /values = \{ heat = 1\.0, old = 2\.0 \}/);
  const first = setEffectValue(EMITTERS, 1, "heat", 0.5, "1.0") ?? "";
  assert.match(first, /values = \{ heat = 0\.5 \}\nparticles = "#sparks\.particles"/);
  assert.equal(setEffectValue(first, 1, "heat", null), EMITTERS, "the last one given back: no `values` left");
  assert.equal(setEffectValue(EMITTERS, 2, "heat", 1), null, "a table of its own isn't rewritten");
  assert.equal(setEffectValue(EMITTERS, 0, "a b", 1), null);
});
