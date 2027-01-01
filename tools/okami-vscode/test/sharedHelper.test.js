// @ts-check
// `npm test`: one scene editor helper per project, shared by its tabs
// (sharedHelper.js), with a fake process standing in for the helper.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const shared = require("../sharedHelper");

/** A fake helper process: what it was sent, and a way to make it speak. */
function fakes() {
  /** @type {{ options: any, sent: any[], stopped: boolean, say(event: any): void }[]} */
  const made = [];
  const start = (/** @type {any} */ options) => {
    const process = {
      options,
      sent: /** @type {any[]} */ ([]),
      stopped: false,
      send(/** @type {any} */ message) {
        this.sent.push(message);
      },
      stop() {
        this.stopped = true;
      },
      say(/** @type {any} */ event) {
        options.onEvent(event);
      },
    };
    made.push(process);
    return process;
  };
  return { made, start };
}

const tick = () => new Promise((resolve) => setImmediate(resolve));

test("tabs of one project share a helper; commands name their tab, events reach theirs", async () => {
  shared.stopAll();
  const { made, start } = fakes();
  /** @type {any[]} */
  const a = [];
  /** @type {any[]} */
  const b = [];
  const one = shared.attach({ key: "/p", run: { command: "cargo" }, path: "scenes/a.scene.toml", onEvent: (e) => a.push(e), start });
  const two = shared.attach({ key: "/p", run: { command: "cargo" }, path: "scenes/b.scene.toml", onEvent: (e) => b.push(e), start });
  assert.strictEqual(made.length, 1, "one process");
  assert.deepStrictEqual(made[0].options.env, { OKAMI_EDITOR: "" }, "no default tab");
  assert.deepStrictEqual(made[0].sent, [
    { type: "open", path: "scenes/a.scene.toml", tab: one.id },
    { type: "open", path: "scenes/b.scene.toml", tab: two.id },
  ]);

  two.send({ type: "scene", text: "x" });
  assert.deepStrictEqual(made[0].sent.at(-1), { type: "scene", text: "x", tab: two.id });

  made[0].say({ type: "ready", collision_layers: [] });
  made[0].say({ type: "frame", tab: one.id, width: 1 });
  made[0].say({ type: "picked", tab: two.id, entity: 0 });
  assert.deepStrictEqual(a.map((e) => e.type), ["ready", "frame"]);
  assert.deepStrictEqual(b.map((e) => e.type), ["ready", "picked"]);

  // A third tab after `ready`: opened, and told the kept `ready`
  // (layers as last said) once the caller has its handle.
  made[0].say({ type: "collision_layers", collision_layers: ["level"] });
  made[0].say({ type: "choices", choices: { RenderProfile: { name: ["low"] } }, choice_icons: { Sound: { bus: { music: "music" } } } });
  /** @type {any[]} */
  const c = [];
  const three = shared.attach({ key: "/p", run: {}, path: "scenes/c.scene.toml", onEvent: (e) => c.push(e), start });
  assert.deepStrictEqual(made[0].sent.at(-1), { type: "open", path: "scenes/c.scene.toml", tab: three.id });
  assert.deepStrictEqual(c, []);
  await tick();
  assert.deepStrictEqual(c, [{ type: "ready", collision_layers: ["level"], choices: { RenderProfile: { name: ["low"] } }, choice_icons: { Sound: { bus: { music: "music" } } } }]);

  // Another project: a helper of its own.
  shared.attach({ key: "/q", run: {}, path: "scenes/a.scene.toml", onEvent: () => {}, start });
  assert.strictEqual(made.length, 2);
  shared.stopAll();
});

test("the last tab closed, the helper is kept a while; a tab opened meanwhile keeps it", async (t) => {
  shared.stopAll();
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { made, start } = fakes();
  const one = shared.attach({ key: "/p", run: {}, path: "a", onEvent: () => {}, start });
  one.stop();
  assert.deepStrictEqual(made[0].sent.at(-1), { type: "close", tab: one.id });
  one.send({ type: "scene", text: "after" });
  assert.notStrictEqual(made[0].sent.at(-1).type, "scene", "a closed tab sends nothing");
  t.mock.timers.tick(shared.KEEP_MS / 2);
  const two = shared.attach({ key: "/p", run: {}, path: "b", onEvent: () => {}, start });
  t.mock.timers.tick(shared.KEEP_MS);
  assert.strictEqual(made.length, 1, "kept, and reused");
  assert.ok(!made[0].stopped);
  two.stop();
  t.mock.timers.tick(shared.KEEP_MS);
  assert.ok(made[0].stopped, "stopped once unused that long");
  assert.deepStrictEqual(shared.running(), []);
  shared.stopAll();
});

test("restart opens every tab in a new helper; a helper that stops tells every tab", () => {
  shared.stopAll();
  const { made, start } = fakes();
  /** @type {any[]} */
  const a = [];
  /** @type {any[]} */
  const b = [];
  const one = shared.attach({ key: "/p", run: {}, path: "a", onEvent: (e) => a.push(e), start });
  const two = shared.attach({ key: "/p", run: {}, path: "b", onEvent: (e) => b.push(e), start });
  one.restart();
  assert.strictEqual(made.length, 2);
  assert.ok(made[0].stopped, "the old one stopped");
  assert.deepStrictEqual(made[1].sent, [
    { type: "open", path: "a", tab: one.id },
    { type: "open", path: "b", tab: two.id },
  ]);
  made[0].say({ type: "stopped" });
  assert.deepStrictEqual(a, [], "the old one's events dropped");

  made[1].say({ type: "stopped", message: "crashed" });
  assert.deepStrictEqual(a, [{ type: "stopped", message: "crashed" }]);
  assert.deepStrictEqual(b, [{ type: "stopped", message: "crashed" }]);
  two.restart();
  assert.strictEqual(made.length, 2, "a handle of a stopped helper starts nothing");
  shared.attach({ key: "/p", run: {}, path: "a", onEvent: () => {}, start });
  assert.strictEqual(made.length, 3, "the next tab starts another");
  shared.stopAll();
});

test("an inspector's preview is a tab of the same helper, its commands wrapped", () => {
  shared.stopAll();
  const { made, start } = fakes();
  /** @type {any[]} */
  const a = [];
  /** @type {any[]} */
  const p = [];
  let output = "rock.normal";
  const scene = shared.attach({ key: "/p", run: {}, path: "a", onEvent: (e) => a.push(e), start });
  const preview = shared.attachPreview({
    key: "/p",
    run: {},
    opening: () => [{ type: "open", path: `g.gen.toml#${output}` }, { type: "set", name: "size", value: [2] }],
    onEvent: (e) => p.push(e),
    start,
  });
  assert.strictEqual(made.length, 1, "one process");
  const opened = (/** @type {string} */ path) => [
    { type: "preview", command: { type: "open", path }, tab: preview.id },
    { type: "preview", command: { type: "set", name: "size", value: [2] }, tab: preview.id },
  ];
  assert.deepStrictEqual(made[0].sent.slice(1), opened("g.gen.toml#rock.normal"));
  preview.send({ type: "home" });
  assert.deepStrictEqual(made[0].sent.at(-1), { type: "preview", command: { type: "home" }, tab: preview.id });

  // Its own events, and of those naming no tab only what concerns it.
  made[0].say({ type: "ready" });
  made[0].say({ type: "loaded", tab: preview.id });
  made[0].say({ type: "error", message: "render: mesh scenes/x failed to load" });
  made[0].say({ type: "error", message: "render: shader @shaders/ab: no" });
  assert.deepStrictEqual(p.map((e) => e.type), ["loaded", "error"]);
  assert.deepStrictEqual(a.map((e) => e.type), ["ready", "error", "error"]);

  // A new helper: opened as it is now.
  output = "rock.albedo";
  scene.restart();
  assert.deepStrictEqual(made[1].sent.slice(1), opened("g.gen.toml#rock.albedo"));
  preview.stop();
  assert.deepStrictEqual(made[1].sent.at(-1), { type: "preview", command: { type: "close" }, tab: preview.id });
  shared.stopAll();
});
