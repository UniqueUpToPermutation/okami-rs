// `npm test`: CSG face brushes in the scene's text (sceneText.js; okami's
// docs/design/data-and-brushes.md §4): the object's palette and its
// primitives' faces' numbers read, set, taken away, shared and made
// unique, carried between objects, and set by a material dropped on a face.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const sceneText = require("../sceneText");

const SCENE = `[[entity]]
name = "room"
[entity.Csg]
palette.1 = { type = "material", material = "#tiles.material", uv = { scale = 2.0 } }
palette.2 = { type = "lamp", color = [1, 0.5, 0.2] }

[[entity]]
name = "floor"
parent = "room"
[entity.CsgShape]
shape = { box = { size = [6, 1, 6] } }
faces.top = 1
faces.left = 2
`;

test("a primitive resized: its shape's size and its translation written, its faces kept", () => {
  const text = sceneText.setCsgSize(SCENE, 1, "box", [6, 1.5, 6], [0, 0.25, 0]);
  assert.ok(text.includes("shape = { box = { size = [6, 1.5, 6] } }"), text);
  assert.ok(text.includes("faces.top = 1"), "faces kept");
  assert.ok(/\[entity\.Transform\]\ntranslation = \[0, 0\.25, 0\]/.test(text), text);
  const wedge = sceneText.setCsgSize(text, 1, "wedge", [2, 3, 4], [1, 2, 3]);
  assert.ok(wedge.includes("shape = { wedge = { size = [2, 3, 4] } }") && wedge.includes("translation = [1, 2, 3]"), wedge);
  assert.strictEqual(sceneText.setCsgSize(SCENE, 1, "sphere", [1, 1, 1], [0, 0, 0]), null, "not a kind");
  assert.strictEqual(sceneText.setCsgSize(SCENE, 9, "box", [1, 1, 1], [0, 0, 0]), null, "no such entity");
});

test("a primitive reshaped: its shape a mesh on one line, split faces taking their face's brush", () => {
  const vertices = [[-3, -0.5, -3], [3, -0.5, -3], [-3, 0.5, -3], [3, 0.5, -3], [-3, -0.5, 3], [3, -0.5, 3], [-3, 0.5, 3], [3, 1.5, 3]];
  const faces = [[2, 6, 7], [2, 7, 3], [0, 1, 5, 4], [0, 4, 6, 2], [1, 3, 7, 5], [4, 5, 7, 6], [0, 2, 3, 1]];
  const names = ["top", "f0", "bottom", "left", "right", "front", "back"];
  const text = sceneText.setCsgMesh(SCENE, 1, vertices, faces, names, [["f0", "top"], ["f1", "front"]]);
  const shape = text.split("\n").find((line) => line.startsWith("shape = "));
  assert.ok(shape.startsWith("shape = { mesh = { vertices = [[-3, -0.5, -3], [3, -0.5, -3]"), shape);
  assert.ok(shape.endsWith('faces = [[2, 6, 7], [2, 7, 3], [0, 1, 5, 4], [0, 4, 6, 2], [1, 3, 7, 5], [4, 5, 7, 6], [0, 2, 3, 1]], names = ["top", "f0", "bottom", "left", "right", "front", "back"] } }'), shape);
  assert.ok(!text.includes("box = "), "the box is gone");
  assert.deepStrictEqual(sceneText.faceBrushes(text, 1).f0, sceneText.faceBrushes(SCENE, 1).top, "f0 takes the top's brush");
  assert.strictEqual(sceneText.faceBrushes(text, 1).f1, undefined, "the front had none: nothing to copy");
  assert.deepStrictEqual(sceneText.faceBrushes(text, 1).left, { type: "lamp", color: [1, 0.5, 0.2] }, "the others kept");
  // Again, f0 already brushed: not written twice.
  const again = sceneText.setCsgMesh(text, 1, vertices, faces, names, [["f0", "top"]]);
  assert.strictEqual(again.split("\n").filter((line) => line.startsWith("faces.f0")).length, 1);
  assert.strictEqual(sceneText.setCsgMesh(SCENE, 1, vertices, faces.slice(0, 3), names.slice(0, 3)), null, "too few faces");
  assert.strictEqual(sceneText.setCsgMesh(SCENE, 1, vertices, [[0, 1, 99], ...faces.slice(1)], names), null, "past the vertices");
  assert.strictEqual(sceneText.setCsgMesh(SCENE, 9, vertices, faces, names), null, "no such entity");
});

test("a primitive's face brushes are read from its faces.<name> lines", () => {
  assert.deepStrictEqual(sceneText.faceBrushes(SCENE, 1), {
    top: { type: "material", material: "#tiles.material", uv: { scale: 2.0 } },
    left: { type: "lamp", color: [1, 0.5, 0.2] },
  });
  assert.deepStrictEqual(sceneText.faceBrushes(SCENE, 0), {}, "the object: no CsgShape");
});

test("a face brush is a number of the object's palette: found there, or added", () => {
  const added = sceneText.setFaceBrush(SCENE, 1, "front", { type: "material", emit: false });
  assert.ok(added);
  assert.match(added, /palette\.2 = .*\npalette\.3 = \{ type = "material", emit = false \}\n/);
  assert.match(added, /faces\.left = 2\nfaces\.front = 3\n/);
  // The same brush, however it's written: its number, nothing added.
  const same = sceneText.setFaceBrush(SCENE, 1, "front", { uv: { scale: 2 }, material: "#tiles.material", type: "material" });
  assert.strictEqual(same, SCENE.replace("faces.left = 2\n", "faces.left = 2\nfaces.front = 1\n"));
  // Another for one face: the others with its number keep it.
  const replaced = sceneText.setFaceBrush(/** @type {string} */ (same), 1, "top", { type: "lamp", intensity: 3 });
  assert.deepStrictEqual(sceneText.faceNumbers(replaced, 1), { top: 3, left: 2, front: 1 });
  assert.deepStrictEqual(sceneText.faceBrushes(replaced, 1).top, { type: "lamp", intensity: 3 });
  const gone = sceneText.setFaceBrush(replaced, 1, "left", null);
  assert.deepStrictEqual(sceneText.faceNumbers(gone, 1), { top: 3, front: 1 });
  assert.ok(sceneText.csgPalette(gone, 0)[2], "its brush stays in the palette");
  assert.strictEqual(sceneText.setFaceBrush(SCENE, 0, "top", { type: "material" }), null, "no CsgShape");
  assert.strictEqual(sceneText.setFaceBrush(SCENE.replace('parent = "room"\n', ""), 1, "top", { type: "lamp" }), null, "in no object");
  const inline = SCENE.replace(/faces\.top = .*\nfaces\.left = .*\n/, "faces = { top = 1 }\n");
  assert.strictEqual(sceneText.setFaceBrush(inline, 1, "top", { type: "lamp" }), null, "faces written otherwise: left alone");
  const table = SCENE.replace(/palette\.1 = .*\npalette\.2 = .*\n/, "palette = {}\n");
  assert.strictEqual(sceneText.setFaceBrush(table, 1, "top", { type: "lamp" }), null, "a palette written otherwise too");
});

test("a new brush's number is one nothing uses, and lines go in the table, not among the next entity's comments", () => {
  const scene = `[[entity]]
name = "room"
[entity.Csg]
brush = 1
# no palette yet

# The floor.
[[entity]]
name = "floor"
parent = "room"
[entity.CsgShape]
faces.top = 2  # to come

# The end.
`;
  const text = sceneText.setFaceBrush(scene, 1, "top", { type: "lamp" });
  assert.strictEqual(text, scene.replace("brush = 1\n", 'brush = 1\npalette.3 = { type = "lamp" }\n').replace("faces.top = 2  #", "faces.top = 3  #"));
  assert.match(/** @type {string} */ (sceneText.setFaceNumber(scene, 1, "left", 2)), /to come\nfaces\.left = 2\n\n# The end/);
});

test("a material dropped on a CSG face is its brush, its uv kept", () => {
  const drop = (face) =>
    sceneText.dropAsset(SCENE, { kind: "material", path: "materials/stone.gen.toml#stone.material", point: [0, 0, 0], entity: 1, file: "scenes/a.scene.toml", face });
  const top = drop("top");
  assert.ok(!("error" in top));
  assert.deepStrictEqual(sceneText.faceBrushes(top.text, 1).top, {
    type: "material",
    material: "materials/stone.gen.toml#stone.material",
    uv: { scale: 2.0 },
  });
  // A face whose brush is another type's: a material brush now.
  const left = drop("left");
  assert.ok(!("error" in left));
  assert.deepStrictEqual(sceneText.faceBrushes(left.text, 1).left, { type: "material", material: "materials/stone.gen.toml#stone.material" });
  // No face said (no CsgShape there to hold one): a mesh's material, as before.
  assert.ok("error" in drop(null), "the floor draws no mesh of its own");
});

const LAMP = { name: "lamp", grid: "faces", properties: { color: [1, 1, 1], intensity: 4, range: 6 } };

test("a selected face is a section of Properties: its number, then that brush's fields", () => {
  const top = sceneText.faceModel(SCENE, 1, "top", [LAMP]);
  assert.strictEqual(top.name, "Face: top");
  const byKey = Object.fromEntries(top.fields.map((f) => [f.key, f]));
  assert.deepStrictEqual(byKey.brush.choices, ["object", "1: tiles (1 face)", "2: lamp (1 face)", "make unique"]);
  assert.strictEqual(byKey.brush.value, "1: tiles (1 face)");
  assert.deepStrictEqual(byKey.type.choices, ["material", "lamp"]);
  assert.strictEqual(byKey.type.value, "material");
  assert.strictEqual(byKey.material.value, "#tiles.material");
  assert.strictEqual(byKey["uv.scale"].value, 2.0);
  assert.ok(!byKey["uv.scale"].default, "written");
  assert.ok(byKey.emit.default && byKey.emit.value === true, "unwritten: the default, dimmed");
  // A game type's: its properties' defaults where not written.
  const left = Object.fromEntries(sceneText.faceModel(SCENE, 1, "left", [LAMP]).fields.map((f) => [f.key, f]));
  assert.deepStrictEqual(left.color.value, [1, 0.5, 0.2]);
  assert.ok(left.intensity.default && left.intensity.value === 4);
  // No number: the object's.
  const bottom = sceneText.faceModel(SCENE.replace("palette.1", "brush = 1\npalette.1").replace("faces.left = 2\n", ""), 1, "bottom", [LAMP]);
  assert.deepStrictEqual(bottom.fields.map((f) => [f.key, f.value, !!f.default]), [["brush", "object", true]]);
  assert.deepStrictEqual(bottom.fields[0].choices, ["object", "1: tiles (the object's, 1 face)", "2: lamp (unused)", "make unique"]);
  // A number the palette lacks is said as it is.
  assert.strictEqual(sceneText.faceModel(SCENE.replace("faces.top = 1", "faces.top = 7"), 1, "top", []).fields[0].value, "7");
  assert.strictEqual(sceneText.faceModel(SCENE, 0, "top", []), null, "not a primitive");
  const alone = '[[entity]]\nname = "box"\n[entity.CsgShape]\n';
  assert.strictEqual(sceneText.faceModel(alone, 0, "top", []), null, "a shape of no object: no palette");
});

test("a face's fields edited change its brush for every face that has it; made unique, for it alone", () => {
  const brushes = (text) => sceneText.faceBrushes(text, 1);
  const set = (text, face, key, value) => /** @type {string} */ (sceneText.setFaceField(text, 1, face, key, value));
  let text = set(SCENE, "front", "brush", "1: tiles (1 face)");
  assert.deepStrictEqual(sceneText.faceNumbers(text, 1), { top: 1, left: 2, front: 1 });
  text = set(text, "top", "uv.offset", [0.5, 0]);
  assert.deepStrictEqual(brushes(text).top.uv, { scale: 2.0, offset: [0.5, 0] });
  assert.deepStrictEqual(brushes(text).front, brushes(text).top, "one edit, both faces");
  text = set(text, "front", "brush", "make unique");
  assert.strictEqual(sceneText.faceNumbers(text, 1).front, 3);
  assert.deepStrictEqual(brushes(text).front, brushes(text).top, "a copy");
  text = set(text, "front", "uv.scale", null);
  assert.deepStrictEqual(brushes(text).front.uv, { offset: [0.5, 0] }, "taken out");
  assert.deepStrictEqual(brushes(text).top.uv, { scale: 2.0, offset: [0.5, 0] }, "the other as it was");
  text = set(text, "top", "type", "lamp");
  assert.deepStrictEqual(brushes(text).top, { type: "lamp" });
  assert.strictEqual(set(text, "top", "type", "lamp"), text, "the same type: unchanged");
  text = set(text, "top", "brush", "object");
  assert.ok(!("top" in brushes(text)), "the object's brush");
  assert.strictEqual(sceneText.setFaceField(text, 1, "top", "brush", "9: gone (unused)"), null, "no such brush");
  // Of a face with no brush: a copy of the object's, or a plain material one; never another face's.
  const plain = set(SCENE, "bottom", "brush", "make unique");
  assert.deepStrictEqual(brushes(plain).bottom, { type: "material" });
  const again = set(plain, "back", "brush", "make unique");
  assert.deepStrictEqual([sceneText.faceNumbers(again, 1).bottom, sceneText.faceNumbers(again, 1).back], [3, 4]);
  const own = set(SCENE.replace("palette.1", "brush = 1\npalette.1"), "bottom", "brush", "make unique");
  assert.deepStrictEqual(brushes(own).bottom, brushes(SCENE).top);
  assert.deepStrictEqual(brushes(set(SCENE, "bottom", "uv.rotation", 90)).bottom, { type: "material", uv: { rotation: 90 } });
});

test("the palette finishes every selected face in one edit, or takes their brushes away", () => {
  const faces = [{ entity: 1, face: "top" }, { entity: 1, vertex: 3 }, { entity: 1, face: "front" }];
  const stone = sceneText.setFaceBrushes(SCENE, faces, { type: "material", material: "#stone.material" });
  assert.ok(stone);
  assert.deepStrictEqual(sceneText.faceBrushes(stone, 1), {
    top: { type: "material", material: "#stone.material", uv: { scale: 2.0 } }, // its uv kept
    left: { type: "lamp", color: [1, 0.5, 0.2] },
    front: { type: "material", material: "#stone.material" },
  });
  // One of the object's own, by number.
  const second = /** @type {string} */ (sceneText.setFaceBrushes(stone, faces, 2));
  assert.deepStrictEqual(sceneText.faceNumbers(second, 1), { top: 2, left: 2, front: 2 });
  assert.strictEqual(sceneText.setFaceBrushes(stone, faces, 9), null, "not in this object's palette");
  // Another type replaces the brush whole; null takes it away.
  const lamp = sceneText.setFaceBrushes(stone, [{ entity: 1, face: "top" }], { type: "lamp" });
  assert.deepStrictEqual(sceneText.faceBrushes(/** @type {string} */ (lamp), 1).top, { type: "lamp" });
  const bare = sceneText.setFaceBrushes(stone, faces, null);
  assert.deepStrictEqual(Object.keys(sceneText.faceBrushes(/** @type {string} */ (bare), 1)), ["left"]);
  assert.strictEqual(sceneText.setFaceBrushes(SCENE, [{ entity: 1, vertex: 2 }], null), null, "no face: nothing to write");
  assert.strictEqual(sceneText.setFaceBrushes(SCENE, [{ entity: 0, face: "top" }], { type: "lamp" }), null, "not a primitive");
});

test("the Brush Palette's own brushes are the object's palette", () => {
  const scene = `${SCENE.replace("palette.2", 'palette.3 = { type = "material", material = "materials/rock.gen.toml#rock.material" }\npalette.4 = { type = "material" }\npalette.2')}
[[entity]]
name = "sun"
[entity.Light]
`;
  const want = [
    { number: 1, label: "tiles", type: "material", material: "scenes/a.scene.toml#tiles.material" },
    { number: 2, label: "lamp", type: "lamp", material: null },
    { number: 3, label: "rock", type: "material", material: "materials/rock.gen.toml#rock.material" },
    { number: 4, label: "material", type: "material", material: null },
  ];
  assert.deepStrictEqual(sceneText.csgBrushes(scene, 0, "scenes/a.scene.toml"), want, "the object");
  assert.deepStrictEqual(sceneText.csgBrushes(scene, 1, "scenes/a.scene.toml"), want, "a primitive: its object's");
  assert.deepStrictEqual(sceneText.csgBrushes(scene, 2, "scenes/a.scene.toml"), [], "not a CSG object");
  assert.deepStrictEqual(sceneText.csgBrushes(scene, null, "scenes/a.scene.toml"), []);
});

/** SCENE and another object, whose 1 is another brush and whose 2 is the first's 1. */
const TWO = `${SCENE}
[[entity]]
name = "tower"
[entity.Csg]
palette.1 = { type = "lamp" }
palette.2 = { type = "material", uv = { scale = 2 }, material = "#tiles.material" }
`;

test("a primitive moved to another object keeps its faces' brushes", () => {
  const moved = /** @type {string} */ (sceneText.reparentEntity(TWO, 1, 2));
  assert.deepStrictEqual(sceneText.faceBrushes(moved, 1), sceneText.faceBrushes(TWO, 1));
  assert.deepStrictEqual(sceneText.faceNumbers(moved, 1), { top: 2, left: 3 }, "one found there, one added");
  assert.deepStrictEqual(sceneText.csgPalette(moved, 0), sceneText.csgPalette(TWO, 0), "the first's as it was");
  assert.strictEqual(sceneText.reparentEntity(TWO, 1, 0), TWO, "where it was: nothing changes");
});

test("a primitive copied without its object takes its brushes along", () => {
  const clip = /** @type {string} */ (sceneText.copyEntities(TWO, 1));
  assert.match(clip, /^# brushes of "room": \{ 1 = .*, 2 = .* \}\n\n\[\[entity\]\]/);
  const into = sceneText.pasteEntities(TWO, clip, 2);
  assert.ok(!("error" in into));
  assert.deepStrictEqual(sceneText.faceBrushes(into.text, into.index), sceneText.faceBrushes(TWO, 1));
  assert.deepStrictEqual(sceneText.faceNumbers(into.text, into.index), { top: 2, left: 3 });
  assert.ok(!into.text.includes("# brushes of"), "the note isn't pasted");
  // Beside the original: its numbers.
  const beside = sceneText.pasteEntities(TWO, clip, 0);
  assert.ok(!("error" in beside));
  assert.deepStrictEqual(sceneText.faceNumbers(beside.text, beside.index), { top: 1, left: 2 });
  assert.deepStrictEqual(sceneText.csgPalette(beside.text, 0), sceneText.csgPalette(TWO, 0));
  // The object copied whole has its palette: no note.
  const whole = /** @type {string} */ (sceneText.copyEntities(TWO, 0));
  assert.ok(!whole.includes("# brushes of"));
});
