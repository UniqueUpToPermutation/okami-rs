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
