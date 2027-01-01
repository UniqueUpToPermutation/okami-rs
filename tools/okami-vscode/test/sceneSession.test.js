// @ts-nocheck
// An open scene as the helper tells it (sceneCopy.js), and what's asked of
// the helper (sceneSession.js), with a fake one.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { SceneCopy } = require("../sceneCopy");
const { SceneSession } = require("../sceneSession");

const opened = () => ({
  type: "scene_opened",
  entities: [
    { id: 0, name: "yard", components: [] },
    { id: 4, name: "lamp", parent: 0, components: [{ name: "Transform", text: "translation = [0, 2, 0]" }, { name: "Light", text: 'kind = "point"\nintensity = 4.0' }] },
    { id: 2, name: "wall", parent: 0, components: [{ name: "Csg", text: "" }, { name: "BrushSets", text: 'palette = { 1 = { type = "material", uv = { scale = 2 } } }' }] },
  ],
  parts: { track: '[[track]]\nentity = "lamp"\nfield = "Light.intensity"\nkeys = [{ time = 0.0, value = 4.0 }]\n', generators: "[generators.rock.outputs.material]\nin = 1\n" },
});

test("the scene as told, and what changed of it", () => {
  const copy = new SceneCopy(opened());
  const first = copy.revision;
  assert.deepStrictEqual(copy.list().map((e) => [e.index, e.name, e.parent]), [[0, "yard", null], [4, "lamp", "yard"], [2, "wall", "yard"]]);
  assert.match(copy.partsText(["track", "machine"]), /^\[\[track\]\]\nentity = "lamp"[^]*\]\n\n$/, "those it has, of those asked");
  assert.match(copy.partsText(), /generators/);
  copy.changed({ entities: [{ id: 7, parent: 0, components: [] }], gone: [4], order: [7, 0, 2], parts: { track: null, machine: "[[machine]]\nname = \"door\"\n" } });
  assert.notStrictEqual(copy.revision, first);
  assert.notStrictEqual(new SceneCopy(opened()).revision, first, "another scene's isn't it");
  assert.deepStrictEqual([copy.top, copy.list().map((e) => [e.index, e.name])], [7, [[7, null], [0, "yard"], [2, "wall"]]]);
  assert.deepStrictEqual([...copy.parts.keys()], ["generators", "machine"]);
  assert.deepStrictEqual(copy.tops([0, 7, 2]), [0], "the others are under it");
});

/** A session with a helper that answers with `answer(command)`, a moment later. */
function session(answer) {
  const told = { steps: 0, refused: [], sent: [] };
  const s = new SceneSession({ onTold() {}, onStep: () => told.steps++, onRefused: (m) => told.refused.push(m) });
  const send = (command) => {
    told.sent.push(command);
    const event = answer(command);
    if (event) setImmediate(() => s.event(event));
  };
  s.start(send, { file: "/a.scene.toml", path: "a.scene.toml" });
  return { s, told };
}

/** A helper that keeps steps, as the real one does. */
function helper() {
  const done = [];
  const undone = [];
  const changed = () => ({ type: "scene_changed", entities: [], step: done.at(-1) });
  return (command) => {
    switch (command.type) {
      case "load_file":
        return opened();
      case "edit":
        if (command.changes[0].entity === 99) return { type: "refused", message: "there's no entity 99" };
        if (done.at(-1) !== command.step) done.push(command.step);
        return changed();
      case "undo":
        undone.push(done.pop());
        return changed();
      case "redo":
        done.push(undone.pop());
        return changed();
      case "save":
        return { type: "saved", file: "/a.scene.toml", backup: false };
    }
  };
}

test("each edit is a step to undo, a drag one; undo and redo aren't; saved, it's clean", async () => {
  const { s, told } = session(helper());
  await new Promise(setImmediate);
  const edit = (entity, key) => s.edit(() => [{ change: "remove", entity, component: "X" }], key);
  assert.ok(!s.dirty);
  assert.deepStrictEqual(await Promise.all([edit(0, "a"), edit(0, "a"), edit(0, "b"), edit(0)]), [true, true, true, true]);
  assert.strictEqual(told.steps, 3);
  assert.ok(s.dirty);
  await s.save();
  assert.ok(!s.dirty);
  await s.history("undo");
  assert.ok(s.dirty, "not as saved");
  await s.history("redo");
  assert.ok(!s.dirty, "as saved again");
  assert.strictEqual(told.steps, 3);
  assert.strictEqual(await edit(99), false);
  assert.deepStrictEqual(told.refused, ["there's no entity 99"]);
});

test("a helper gone answers what was asked with nothing, and saving says so", async () => {
  const { s } = session((command) => (command.type === "load_file" ? opened() : null));
  await new Promise(setImmediate);
  const edit = s.edit(() => [{ change: "despawn", entity: 0 }]);
  await new Promise(setImmediate);
  s.stop();
  assert.strictEqual(await edit, false);
  await assert.rejects(s.save(), /helper isn't running/);
});

test("a stroke that comes in before the undo asked for is an edit of its own", async () => {
  const s = new SceneSession({ onTold() {}, onStep: () => steps++, onRefused() {} });
  let steps = 0;
  s.start((command) => {
    if (command.type !== "undo") return;
    setImmediate(() => {
      s.event({ type: "scene_changed", entities: [], step: 900 }); // the stroke
      s.event({ type: "scene_changed", entities: [], step: null }); // undone
    });
  }, { file: "/a.scene.toml", path: "a.scene.toml" });
  s.event(opened());
  await s.history("undo");
  assert.deepStrictEqual([steps, s.at], [1, null], "one to undo, and it's undone");
});
