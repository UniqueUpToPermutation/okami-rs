// @ts-check
// `npm test`: a project's settings described without a scene open
// (describeSettings.js), with Node standing in for the project's app.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { describeSettings, describeBrushTypes } = require("../describeSettings");

const SECTIONS = [{ module: "render", path: ["shadows"], title: "Shadows", properties: [] }];

/** A stand-in app running `script`. @param {string} script */
const app = (script) => ({ command: process.execPath, args: ["-e", script], cwd: process.cwd() });

test("an app with the describe mode: its settings line", async () => {
  const run = app(`
    if (process.env.OKAMI_DESCRIBE !== "settings") process.exit(3);
    if ("OKAMI_VSCODE" in process.env) process.exit(4);
    console.log("Compiling app");
    console.log(JSON.stringify({ type: "settings", settings: ${JSON.stringify(SECTIONS)}, configs: [{ kind: "pulse" }] }));
  `);
  assert.deepStrictEqual(await describeSettings(run), { sections: SECTIONS, configs: [{ kind: "pulse" }] });
});

test("an older app runs as the helper: its ready's settings, and it's stopped", async () => {
  // Like the helper, it runs until stdin closes.
  const run = app(`
    if (!process.env.OKAMI_EDITOR) process.exit(3);
    console.log(JSON.stringify({ type: "ready", components: [], settings: ${JSON.stringify(SECTIONS)} }));
    process.stdin.resume();
    process.stdin.on("end", () => process.exit(0));
  `);
  assert.deepStrictEqual(await describeSettings(run), { sections: SECTIONS, configs: [] });
});

test("an app that fails: its error lines say why", async () => {
  const run = app(`
    console.error("   Compiling app");
    console.error("error: the project's settings couldn't be described: no okami.toml");
    process.exit(1);
  `);
  await assert.rejects(describeSettings(run), /no okami\.toml/);
});

test("an app that never answers is given up on", async () => {
  const run = app(`setInterval(() => {}, 1000);`);
  await assert.rejects(describeSettings(run, { timeoutMs: 200 }), /no answer/);
});

const TYPES = [{ name: "collider", grid: "pixels", properties: { layers: "all" }, layer_fields: ["layers", "mask"] }];
const FACES = [{ name: "lamp", grid: "faces", properties: { intensity: 4 } }];

test("brush types: the app's brush_types line", async () => {
  const run = app(`
    if (process.env.OKAMI_DESCRIBE !== "brush_types") process.exit(3);
    console.log(JSON.stringify({ type: "brush_types", types: ${JSON.stringify(TYPES)}, face_types: ${JSON.stringify(FACES)},
      collision_layers: { names: ["level"], hits: { level: [] } } }));
  `);
  assert.deepStrictEqual(await describeBrushTypes(run), {
    types: TYPES,
    faceTypes: FACES,
    layers: { names: ["level"], hits: { level: [] } },
  });
});

test("brush types: an app too old to say them is asked to be built again", async () => {
  const run = app(`
    console.log(JSON.stringify({ type: "ready", components: [], settings: [] }));
    process.stdin.resume();
    process.stdin.on("end", () => process.exit(0));
  `);
  await assert.rejects(describeBrushTypes(run), /build it again/);
});
