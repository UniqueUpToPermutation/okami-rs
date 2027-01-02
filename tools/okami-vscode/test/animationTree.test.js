// @ts-check
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { gltfInfo, modelsNamed } = require("../gltfInfo");
const { TextHistory, TOGETHER_MS } = require("../textHistory");

test("a character's clips and joints are read from its glTF file", () => {
  const gltf = {
    accessors: [{ max: [1.5] }, { max: [2] }],
    animations: [{ name: "Walk", samplers: [{ input: 0 }, { input: 1 }] }, { samplers: [] }, { name: "Still" }],
    nodes: [{ name: "mesh" }, { name: "hips" }, { name: "head" }],
    skins: [{ joints: [1, 2] }],
  };
  const expected = { clips: [{ name: "Walk", seconds: 2 }, { name: "Still", seconds: 0 }], joints: ["hips", "head"] };
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "okami-gltf-"));
  const text = path.join(dir, "a.gltf");
  fs.writeFileSync(text, JSON.stringify(gltf));
  assert.deepStrictEqual(gltfInfo(text), expected);
  const json = Buffer.from(JSON.stringify(gltf));
  const head = Buffer.alloc(20);
  head.write("glTF", 0);
  head.writeUInt32LE(2, 4);
  head.writeUInt32LE(json.length, 12);
  head.write("JSON", 16);
  const binary = path.join(dir, "a.glb");
  fs.writeFileSync(binary, Buffer.concat([head, json, Buffer.from("the rest")]));
  assert.deepStrictEqual(gltfInfo(binary), expected);
  fs.writeFileSync(binary, Buffer.concat([head, json.subarray(0, 10)]));
  assert.throws(() => gltfInfo(binary), /cut short/);
  // A real one.
  const mannequin = gltfInfo(path.join(__dirname, "../../../crates/okami-examples/projects/third_person/content/models/mannequin.glb"));
  assert.ok(mannequin.clips.some((c) => c.name === "Walk_Loop" && c.seconds > 0.5));
  assert.ok(mannequin.joints.includes("foot_l"));
});

test("a tree's character is the glTF file it names", () => {
  const text = `clips = "models/a.glb"\n[nodes.b]\nop = "clip"\nclip = "models/b.gltf#anim.Walk"\nc = 'models/a.glb#anim.Run'\n`;
  assert.deepStrictEqual(modelsNamed(text), ["models/a.glb", "models/b.gltf"]);
  assert.deepStrictEqual(modelsNamed("root = \"body\""), []);
});

test("undo goes back a step, a drag being one", () => {
  const history = new TextHistory("a");
  assert.strictEqual(history.undo(), null);
  history.changed("b", 1000);
  history.changed("c", 1000 + TOGETHER_MS);
  history.changed("d", 5000);
  assert.strictEqual(history.undo(), "c");
  // (The document says it changed: to what's known.)
  history.changed("c", 5001);
  assert.strictEqual(history.undo(), "a");
  assert.strictEqual(history.undo(), null);
  assert.strictEqual(history.redo(), "c");
  assert.strictEqual(history.redo(), "d");
  history.undo();
  history.changed("e", 9000);
  assert.strictEqual(history.redo(), null, "what was undone is gone");
});
