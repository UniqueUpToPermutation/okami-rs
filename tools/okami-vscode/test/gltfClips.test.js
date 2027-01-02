// @ts-check
// The animations listed of glTF files (gltfClips.js), and for whom.
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { test } = require("node:test");
const { clipFiles } = require("../gltfClips");
const { SceneCopy } = require("../sceneCopy");
const model = require("../sceneModel");

/** @param {any} gltf */
function glb(gltf) {
  const json = Buffer.from(JSON.stringify(gltf));
  const head = Buffer.alloc(20);
  head.write("glTF", 0, "latin1");
  head.writeUInt32LE(2, 4);
  head.writeUInt32LE(20 + json.length, 8);
  head.writeUInt32LE(json.length, 12);
  head.write("JSON", 16, "latin1");
  return Buffer.concat([head, json, Buffer.from("what follows isn't read")]);
}

test("a .glb's clips, their lengths and its joints", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "okami-clips-"));
  fs.mkdirSync(path.join(root, "models"));
  const person = {
    accessors: [{ max: [1.5] }, { max: [2] }],
    animations: [{ name: "Wave", samplers: [{ input: 0 }, { input: 1 }] }, { samplers: [] }],
    nodes: [{ name: "hips" }, { name: "mesh" }, { name: "chest" }],
    skins: [{ joints: [0, 2] }],
  };
  fs.writeFileSync(path.join(root, "models", "person.glb"), glb(person));
  fs.writeFileSync(path.join(root, "chair.glb"), glb({ nodes: [] }));
  fs.writeFileSync(path.join(root, "bad.glb"), "no");
  const files = ["models/person.glb", "chair.glb", "bad.glb", "gone.glb", "a.png"].map((p) => ({ path: p, size: 1, mtime: 1 }));
  const listed = [{ path: "models/person.glb", clips: [{ name: "Wave", seconds: 2 }], joints: ["hips", "chest"] }];
  assert.deepEqual(clipFiles(root, files), listed);
  // Read again only when it has changed.
  fs.writeFileSync(path.join(root, "models", "person.glb"), glb({ ...person, animations: [] }));
  assert.deepEqual(clipFiles(root, files), listed);
  assert.deepEqual(clipFiles(root, [{ ...files[0], mtime: 2 }]), []);
  fs.rmSync(root, { recursive: true });
});

test("clips are for the named entities that are posed, or what they're under", () => {
  const entity = (/** @type {number} */ id, /** @type {any} */ name, /** @type {any} */ parent, /** @type {string[]} */ ...components) => ({ id, name, parent, components: components.map((c) => ({ name: c, text: "" })) });
  const copy = new SceneCopy(/** @type {any} */ ({ entities: [entity(0, "player", null, "ThirdPerson"), entity(1, undefined, 0), entity(2, "person", 1, "TreePlayer"), entity(3, undefined, null, "ClipPlayer"), entity(4, "box", null)] }));
  assert.deepEqual(model.characters(copy), [{ name: "person", above: ["player"] }]);
  assert.deepEqual(model.entityIcons(copy), { player: "person", person: "person", box: "symbol-misc" });
});
