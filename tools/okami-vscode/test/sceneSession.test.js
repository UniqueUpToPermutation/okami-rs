// @ts-nocheck
// An open scene as the helper tells it (sceneCopy.js), and what's asked of
// the helper (sceneSession.js), with a fake one.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { SceneCopy } = require("../sceneCopy");
const { SceneSession } = require("../sceneSession");
const sceneText = require("../sceneText");

const opened = () => ({
  type: "scene_opened",
  entities: [
    { id: 0, name: "yard", components: [] },
    { id: 4, name: "lamp", parent: 0, components: [{ name: "Transform", text: "translation = [0, 2, 0]" }, { name: "Light", text: 'kind = "point"\nintensity = 4.0' }] },
    { id: 2, name: "wall", parent: 0, components: [{ name: "CsgShape", text: 'faces = { top = { type = "material", uv = { scale = 2 } } }\nshape = { box = { size = [1, 1, 1] } }' }] },
  ],
  parts: { track: '[[track]]\nentity = "lamp"\nfield = "Light.intensity"\nkeys = [{ time = 0.0, value = 4.0 }]\n', generators: "[generators.rock.outputs.material]\nin = 1\n" },
});

/** What `edit` of the scene's text asks. */
const asked = (edit, copy = new SceneCopy(opened())) => copy.changes(edit(copy.text()));

test("the scene laid out as text asks nothing; its entities by their ids", () => {
  const copy = new SceneCopy(opened());
  assert.deepStrictEqual(copy.changes(copy.text()), { changes: [], ids: [0, 4, 2] });
  assert.strictEqual(copy.place(2), 2);
  assert.strictEqual(copy.place(7), -1);
  assert.deepStrictEqual(sceneText.entities(copy.text()).map((e) => [e.name, e.parent]), [["yard", null], ["lamp", "yard"], ["wall", "yard"]]);
});

test("an edit of the text asks for what it changed only", () => {
  const value = asked((t) => sceneText.setComponentKey(t, 1, "Light", "intensity", "5.0"));
  assert.deepStrictEqual(value.changes, [{ change: "set", entity: 4, component: "Light", value: 'kind = "point"\nintensity = 5.0' }]);
  const face = asked((t) => sceneText.setFaceField(t, 2, "top", "uv.scale", 3));
  assert.strictEqual(face.changes[0].value, 'faces.top = { type = "material", uv = { scale = 3 } }\nshape = { box = { size = [1, 1, 1] } }');
  const removed = asked((t) => sceneText.removeComponent(t, 1, "Light"));
  assert.deepStrictEqual(removed.changes, [{ change: "remove", entity: 4, component: "Light" }, { change: "set_part", part: "track" }]);
  const machine = asked((t) => sceneText.editMachine(t, { kind: "add_machine", name: "door" }));
  assert.deepStrictEqual(machine.changes.map((c) => [c.change, c.part]), [["set_part", "machine"]]);
});

test("an object and its child added at once: numbers no entity had, the child's parent the new one", () => {
  const copy = new SceneCopy(opened());
  copy.changed({ entities: [], gone: [4], order: [0, 2] });
  const { changes, ids } = asked((t) => sceneText.addAt(t, { what: "csg_object", point: [0, 0, 0], file: "a.scene.toml" }).text, copy);
  assert.deepStrictEqual(ids, [0, 2, 5, 6]);
  assert.deepStrictEqual(changes.map((c) => [c.change, c.id, c.parent]), [["spawn", 5, undefined], ["spawn", 6, 5]]);
});

test("entities taken out of the text: only the topmost is asked to go", () => {
  const { changes } = asked(() => "");
  assert.deepStrictEqual(changes.filter((c) => c.change === "despawn"), [{ change: "despawn", entity: 0 }]);
  assert.ok(!changes.some((c) => c.part === "generators"), "those are the inspector's");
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
