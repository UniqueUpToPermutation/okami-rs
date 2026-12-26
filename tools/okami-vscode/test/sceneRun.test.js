// @ts-check
// `npm test`: how the Scene panel's run and debug buttons start a scene.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { launchFor, SCENE_VAR } = require("../sceneRun");

/** A project with an app crate (or not) and a scene in content/scenes. */
function project({ app = true } = {}) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "okami-scene-run-test-")));
  fs.mkdirSync(path.join(dir, "config"), { recursive: true });
  fs.writeFileSync(path.join(dir, "okami.toml"), `[project]\nname = "game"\n`);
  fs.writeFileSync(path.join(dir, "config", "engine.toml"), `[engine]\nmodules = ["content", "sim"]\n`);
  fs.mkdirSync(path.join(dir, "content", "scenes"), { recursive: true });
  fs.writeFileSync(path.join(dir, "content", "scenes", "level.scene.toml"), "");
  fs.writeFileSync(path.join(dir, "content", "blocks.gen.toml"), "");
  if (app) fs.mkdirSync(path.join(dir, "crates", "app"), { recursive: true });
  return dir;
}

test("a project's scene runs its app, or its page, with the scene in OKAMI_SCENE", () => {
  const dir = project();
  const scene = path.join(dir, "content", "scenes", "level.scene.toml");
  const launch = launchFor(scene);
  assert.ok(typeof launch === "object", String(launch));
  assert.strictEqual(launch.dir, dir);
  assert.strictEqual(launch.command, "cargo run -p app");
  assert.strictEqual(launch.web, "cargo run --quiet --manifest-path .okami/Cargo.toml -p xtask -- web --dev --open");
  assert.deepStrictEqual(launch.env, { [SCENE_VAR]: scene });
  assert.strictEqual(launch.name, "okami: scenes/level.scene.toml");
  const debug = /** @type {any} */ (launch.debug);
  assert.strictEqual(debug.type, "lldb");
  assert.deepStrictEqual(debug.cargo.args, ["build", "-p", "app"]);
  assert.strictEqual(debug.env[SCENE_VAR], scene);
  assert.strictEqual(debug.cwd, dir);
});

test("only a project's own scenes, with an app, can be started", () => {
  const dir = project();
  assert.match(String(launchFor(path.join(dir, "content", "blocks.gen.toml"))), /isn't a scene/);
  const outside = path.join(os.tmpdir(), "nowhere", "a.scene.toml");
  assert.match(String(launchFor(outside)), /isn't in a project's content folder/);
  const noApp = project({ app: false });
  assert.match(String(launchFor(path.join(noApp, "content", "scenes", "level.scene.toml"))), /no app crate/);
});
