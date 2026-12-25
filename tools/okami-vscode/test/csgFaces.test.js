// `npm test`: CSG face brushes in the scene's text (sceneText.js; okami's
// docs/design/csg.md): read, set, taken away, and set by a material
// dropped on a face.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const sceneText = require("../sceneText");

const SCENE = `[[entity]]
name = "room"
[entity.Csg]

[[entity]]
name = "floor"
parent = "room"
[entity.CsgShape]
shape = { box = { size = [6, 1, 6] } }
faces.top = { type = "material", material = "#tiles.material", uv = { scale = 2.0 } }
faces.left = { type = "lamp", color = [1, 0.5, 0.2] }
`;

test("a primitive resized: its shape's size and its translation written, its faces kept", () => {
  const text = sceneText.setCsgSize(SCENE, 1, "box", [6, 1.5, 6], [0, 0.25, 0]);
  assert.ok(text.includes("shape = { box = { size = [6, 1.5, 6] } }"), text);
  assert.ok(text.includes("faces.top = { type = \"material\""), "faces kept");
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

test("a face brush is set, replaced and taken away", () => {
  const added = sceneText.setFaceBrush(SCENE, 1, "front", { type: "material", emit: false });
  assert.ok(added);
  assert.match(added, /faces\.left = .*\nfaces\.front = \{ type = "material", emit = false \}\n/);
  const replaced = sceneText.setFaceBrush(added, 1, "top", { type: "lamp", intensity: 3 });
  assert.ok(replaced);
  assert.match(replaced, /faces\.top = \{ type = "lamp", intensity = 3 \}/);
  assert.doesNotMatch(replaced, /tiles/);
  const gone = sceneText.setFaceBrush(replaced, 1, "left", null);
  assert.ok(gone);
  assert.doesNotMatch(gone, /faces\.left/);
  assert.deepStrictEqual(Object.keys(sceneText.faceBrushes(gone, 1)), ["top", "front"]);
  assert.strictEqual(sceneText.setFaceBrush(SCENE, 0, "top", { type: "material" }), null, "no CsgShape");
  const inline = SCENE.replace(/faces\.top = .*\nfaces\.left = .*\n/, 'faces = { top = { type = "material" } }\n');
  assert.strictEqual(sceneText.setFaceBrush(inline, 1, "top", { type: "lamp" }), null, "faces written otherwise: left alone");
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

test("a selected face is a section of Properties: its type, then its brush's fields", () => {
  const top = sceneText.faceModel(SCENE, 1, "top", [LAMP]);
  assert.strictEqual(top.name, "Face: top");
  const byKey = Object.fromEntries(top.fields.map((f) => [f.key, f]));
  assert.deepStrictEqual(byKey.type.choices, ["object", "material", "lamp"]);
  assert.strictEqual(byKey.type.value, "material");
  assert.strictEqual(byKey.material.value, "#tiles.material");
  assert.strictEqual(byKey["uv.scale"].value, 2.0);
  assert.ok(!byKey["uv.scale"].default, "written");
  assert.ok(byKey.emit.default && byKey.emit.value === true, "unwritten: the default, dimmed");
  // A game type's: its properties' defaults where not written.
  const left = Object.fromEntries(sceneText.faceModel(SCENE, 1, "left", [LAMP]).fields.map((f) => [f.key, f]));
  assert.deepStrictEqual(left.color.value, [1, 0.5, 0.2]);
  assert.ok(left.intensity.default && left.intensity.value === 4);
  // No brush: the object's.
  const bottom = sceneText.faceModel(SCENE, 1, "bottom", [LAMP]);
  assert.deepStrictEqual(bottom.fields.map((f) => [f.key, f.value, !!f.default]), [["type", "object", true]]);
  assert.strictEqual(sceneText.faceModel(SCENE, 0, "top", []), null, "not a primitive");
});

test("a face's fields edited: a brush made, its properties set inside tables, its type changed or taken away", () => {
  const brushes = (text) => sceneText.faceBrushes(text, 1);
  // A field of a face without a brush: a material brush with it.
  let text = sceneText.setFaceField(SCENE, 1, "bottom", "uv.rotation", 90);
  assert.deepStrictEqual(brushes(text).bottom, { type: "material", uv: { rotation: 90 } });
  text = sceneText.setFaceField(text, 1, "top", "uv.offset", [0.5, 0]);
  assert.deepStrictEqual(brushes(text).top.uv, { scale: 2.0, offset: [0.5, 0] });
  text = sceneText.setFaceField(text, 1, "top", "uv.scale", null);
  assert.deepStrictEqual(brushes(text).top.uv, { offset: [0.5, 0] }, "taken out");
  text = sceneText.setFaceField(text, 1, "top", "type", "lamp");
  assert.deepStrictEqual(brushes(text).top, { type: "lamp" });
  assert.strictEqual(sceneText.setFaceField(text, 1, "top", "type", "lamp"), text, "the same type: unchanged");
  text = sceneText.setFaceField(text, 1, "top", "type", "object");
  assert.ok(!("top" in brushes(text)), "the object's brush");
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
  // Another type replaces the brush whole; null takes it away.
  const lamp = sceneText.setFaceBrushes(stone, [{ entity: 1, face: "top" }], { type: "lamp" });
  assert.deepStrictEqual(sceneText.faceBrushes(/** @type {string} */ (lamp), 1).top, { type: "lamp" });
  const bare = sceneText.setFaceBrushes(stone, faces, null);
  assert.deepStrictEqual(Object.keys(sceneText.faceBrushes(/** @type {string} */ (bare), 1)), ["left"]);
  assert.strictEqual(sceneText.setFaceBrushes(SCENE, [{ entity: 1, vertex: 2 }], null), null, "no face: nothing to write");
  assert.strictEqual(sceneText.setFaceBrushes(SCENE, [{ entity: 0, face: "top" }], { type: "lamp" }), null, "not a primitive");
});

test("the palette's materials are the object's own: its brush's and its faces'", () => {
  const scene = [
    '[[entity]]\nname = "room"\n[entity.Csg]\nbrush = { type = "material", material = "#stone.material" }\n',
    '[[entity]]\nname = "floor"\nparent = "room"\n[entity.CsgShape]\nshape = { box = { size = [1, 1, 1] } }\n' +
      'faces.top = { type = "material", material = "materials/tiles.gen.toml#tiles.material" }\n' +
      'faces.left = { type = "lamp" }\nfaces.right = { material = "#stone.material" }\n',
    '[[entity]]\nname = "lamp"\n[entity.Light]\n',
  ].join("\n");
  const want = ["scenes/a.scene.toml#stone.material", "materials/tiles.gen.toml#tiles.material"];
  assert.deepStrictEqual(sceneText.csgMaterials(scene, 0, "scenes/a.scene.toml"), want, "the object");
  assert.deepStrictEqual(sceneText.csgMaterials(scene, 1, "scenes/a.scene.toml"), want, "a primitive: its object's");
  assert.deepStrictEqual(sceneText.csgMaterials(scene, 2, "scenes/a.scene.toml"), [], "not a CSG object");
  assert.deepStrictEqual(sceneText.csgMaterials(scene, null, "scenes/a.scene.toml"), []);
});
