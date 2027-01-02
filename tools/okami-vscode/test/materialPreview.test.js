// @ts-check
// `npm test`: the live preview's process side (materialPreview.js), with
// Node standing in for the project's helper.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const path = require("node:path");
const preview = require("../materialPreview");

test("lines come whole, however they're split", () => {
  const lines = new preview.Lines();
  assert.deepStrictEqual(lines.push('{"a":'), []);
  assert.deepStrictEqual(lines.push('1}\r\n\n{"b"'), ['{"a":1}']);
  assert.deepStrictEqual(lines.push(":2}\n"), ['{"b":2}']);
});

test("previews are told of every unsaved generator and function file of their content folder", () => {
  const root = path.resolve("game", "content");
  const at = (/** @type {string[]} */ ...names) => ({ fsPath: path.join(root, ...names), text: () => names[names.length - 1] });
  const files = preview.unsavedFiles(root, [
    at("materials", "rock.material.toml"),
    at("particles", "embers_update.wgsl"),
    at("functions", "rings.function.toml"),
    at("functions", "stripes.rs"),
    at("scenes", "main.scene.toml"),
    at("notes.md"),
    at("..", "elsewhere", "rock.texture.toml"),
  ]);
  assert.deepStrictEqual(files, {
    "materials/rock.material.toml": "rock.material.toml",
    "particles/embers_update.wgsl": "embers_update.wgsl",
    "functions/rings.function.toml": "rings.function.toml",
    "functions/stripes.rs": "stripes.rs",
    "scenes/main.scene.toml": "main.scene.toml",
  });
});

// A stand-in preview: says it loaded, answers each command with a frame
// naming it, and exits when stdin closes.
const STAND_IN = `
process.stdout.write(JSON.stringify({ type: "loaded", domain: "mesh" }) + "\\n");
let rest = "";
process.stdin.on("data", (d) => {
  const parts = (rest + d).split("\\n");
  rest = parts.pop();
  for (const p of parts) process.stdout.write(JSON.stringify({ type: "frame", jpeg: JSON.parse(p).type }) + "\\n");
});
process.stdin.on("end", () => process.exit(0));
`;

/** @param {string} script @param {(events: any[]) => boolean} until */
function run(script, until) {
  /** @type {any[]} */
  const events = [];
  /** @type {(value?: any) => void} */
  let done = () => {};
  const finished = new Promise((resolve) => (done = resolve));
  const handle = preview.startPreview({
    command: process.execPath,
    args: ["-e", script],
    cwd: process.cwd(),
    onEvent: (event) => {
      events.push(event);
      if (until(events)) done();
    },
  });
  return { handle, events, finished };
}

test("events come from stdout, commands go to stdin, and it stops", async () => {
  const { handle, events, finished } = run(STAND_IN, (e) => e.some((x) => x.type === "stopped"));
  handle.send({ type: "home" });
  await new Promise((resolve) => setTimeout(resolve, 200));
  handle.stop();
  await finished;
  assert.deepStrictEqual(events, [
    { type: "loaded", domain: "mesh" },
    { type: "frame", jpeg: "home" },
    { type: "stopped" },
  ]);
});

test("it gets the environment it's given", async () => {
  /** @type {any[]} */
  const events = [];
  await new Promise((resolve) => {
    preview.startPreview({
      command: process.execPath,
      args: ["-e", 'console.log(JSON.stringify({ type: "loaded", domain: process.env.OKAMI_EDITOR }))'],
      cwd: process.cwd(),
      env: { OKAMI_EDITOR: "scenes/main.scene.toml" },
      onEvent: (event) => {
        events.push(event);
        if (event.type === "stopped") resolve(undefined);
      },
    });
  });
  assert.deepStrictEqual(events[0], { type: "loaded", domain: "scenes/main.scene.toml" });
});

test("a failed start says why, from stderr", async () => {
  const { events, finished } = run('console.error("error: could not compile"); process.exit(101)', (e) =>
    e.some((x) => x.type === "stopped"),
  );
  await finished;
  assert.deepStrictEqual(events, [{ type: "stopped", message: "error: could not compile" }]);
});

// A stand-in that answers `request_snapshot` as okami does (hello, then a
// snapshot) and says whether it was given OKAMI_VSCODE.
const INSPECTED = `
process.stdout.write(JSON.stringify({ type: "loaded", vscode: process.env.OKAMI_VSCODE ?? null }) + "\\n");
let rest = "";
process.stdin.on("data", (d) => {
  const parts = (rest + d).split("\\n");
  rest = parts.pop();
  for (const p of parts) {
    if (JSON.parse(p).type !== "request_snapshot") continue;
    process.stdout.write(JSON.stringify({ type: "hello", protocol: 1, app: "stand-in", pid: 1 }) + "\\n");
    process.stdout.write(JSON.stringify({ type: "snapshot", engine: { revision: 1, workstreams: [] } }) + "\\n");
  }
});
process.stdin.on("end", () => process.exit(0));
`;

test("its engine goes to a piped session, not the panel, and it isn't told a socket", async () => {
  /** @type {any[]} */
  const events = [];
  /** @type {string[]} */
  const inspected = [];
  let ended = false;
  process.env.OKAMI_VSCODE = "127.0.0.1:1";
  const handle = preview.startPreview({
    command: process.execPath,
    args: ["-e", INSPECTED],
    cwd: process.cwd(),
    onEvent: (event) => events.push(event),
    pipe: (write) => {
      write('{"type":"request_snapshot"}\n');
      return { line: (line) => inspected.push(JSON.parse(line).type), end: () => (ended = true) };
    },
  });
  delete process.env.OKAMI_VSCODE;
  for (let i = 0; i < 100 && inspected.length < 2; i++) await new Promise((resolve) => setTimeout(resolve, 20));
  handle.stop();
  for (let i = 0; i < 100 && !ended; i++) await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepStrictEqual(inspected, ["hello", "snapshot"]);
  assert.deepStrictEqual(events.map((e) => e.type), ["loaded", "stopped"]);
  assert.strictEqual(events[0].vscode, null, "OKAMI_VSCODE not passed on");
  assert.ok(ended, "the session ended with it");
});

test("a hidden preview's frames are held, the newest shown when it's shown again", () => {
  const held = new preview.HeldFrames();
  assert.ok(held.pass({ type: "frame", jpeg: "a" }), "shown: frames pass");
  held.hide();
  assert.ok(held.pass({ type: "error", message: "x" }), "other events pass");
  assert.ok(!held.pass({ type: "frame", jpeg: "b" }));
  assert.ok(!held.pass({ type: "frame", jpeg: "c" }));
  const shown = held.show();
  assert.deepStrictEqual(shown, { newest: { type: "frame", jpeg: "c" }, acknowledge: 1 });
  assert.ok(held.pass({ type: "frame", jpeg: "d" }));
  assert.deepStrictEqual(held.show(), { newest: null, acknowledge: 0 });
});

test("materials and texture graphs have a preview, functions don't", () => {
  assert.strictEqual(preview.hasPreview("scenes/main.gen.toml"), true);
  assert.strictEqual(preview.hasPreview("textures/Library.Gen.toml"), true);
  assert.strictEqual(preview.hasPreview("materials/a.material.toml"), true);
  assert.strictEqual(preview.hasPreview("functions/f.function.toml"), false);
});
