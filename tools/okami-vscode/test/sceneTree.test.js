// @ts-nocheck
// The Scene panel (sceneTree.js) with fakes for `vscode`, its page and the
// scene editor: its rows, what the page says done in the editor (hovered,
// selected, dropped), and the editor's selection shown.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const Module = require("node:module");
const { sceneRows } = require("../sceneRows");

/** sceneTree.js loaded with `vscode` and `./sceneEditor` faked, its page opened. */
function load(editor) {
  const emitter = () => {
    const listeners = [];
    return { event: (fn) => (listeners.push(fn), { dispose() {} }), fire: (value) => listeners.forEach((fn) => fn(value)) };
  };
  const [changed, picked, selected, messages, visibility, disposed] = Array.from({ length: 6 }, emitter);
  const hub = { current: editor };
  const posted = [];
  const ran = [];
  const registered = {};
  const view = {
    visible: true,
    webview: { cspSource: "", asWebviewUri: (uri) => uri, onDidReceiveMessage: messages.event, postMessage: (m) => posted.push(m) },
    onDidChangeVisibility: visibility.event,
    onDidDispose: disposed.event,
    show() {},
  };
  const vscode = {
    Uri: { joinPath: (...parts) => parts.join("/") },
    window: {
      registerWebviewViewProvider: (_id, provider) => (provider.resolveWebviewView(view), { dispose() {} }),
      showInformationMessage: (text) => ran.push(text),
    },
    commands: { registerCommand: (name, does) => ((registered[name] = does), { dispose() {} }), executeCommand: async (...command) => ran.push(command) },
  };
  const sceneEditor = { currentEditor: () => hub.current, onDidChange: changed.event, onDidPick: picked.event, onDidSelect: selected.event };
  const original = Module._load;
  Module._load = function (request, parent, isMain) {
    if (request === "vscode") return vscode;
    if (request === "./sceneEditor") return sceneEditor;
    return original.call(this, request, parent, isMain);
  };
  try {
    const path = require.resolve("../sceneTree");
    delete require.cache[path];
    require(path).register({ subscriptions: [], extensionUri: "" }, { appendLine: (line) => assert.fail(line) });
  } finally {
    Module._load = original;
  }
  messages.fire({ type: "ready" });
  return { hub, posted, ran, registered, view, changed, picked, selected, visibility, say: messages.fire };
}

/** The scene with `entities`, as the helper would tell it. */
function copyOf(entities) {
  const { SceneCopy } = require("../sceneCopy");
  const told = entities.map(([name, components = [], parent], id) => ({ id, name, parent, components: components.map((c) => ({ name: c, text: "" })) }));
  return new SceneCopy({ entities: told });
}

/** A scene editor of it: what's asked of it kept in `asked`. */
function editorOf(entities, more = {}) {
  const asked = [];
  const session = { copy: copyOf(entities), edit: async (make) => asked.push(["edit", make(session.copy)]) };
  const editor = {
    document: { session, uri: { path: "/x/main.scene.toml", toString: () => "file:///x/main.scene.toml" } },
    selected: null,
    selection: [],
    made: null,
    madeList: [],
    run: (ask) => ask(session),
    hover: (over) => asked.push(["hover", over]),
    selectMade: (ref) => {
      editor.made = { ref, components: [] };
      asked.push(["made", ref]);
    },
    select: (id) => asked.push(["select", id === null ? [] : [id], id]),
    selectMany: (ids, active) => {
      Object.assign(editor, { selection: ids, selected: active, made: null });
      asked.push(["select", ids, active]);
    },
    ...more,
  };
  return { editor, asked };
}

const BOX = { grid: 1, cell: [0, 0, 2], name: "box" };
const LID = { grid: 1, cell: [0, 0, 2], name: "lid" };
const FLOOR = { grid: 1, chunk: [0, 0, 0], generator: "Maze", name: "floor" };
const MADE = [{ made: BOX }, { made: LID, parent: "box" }, { made: FLOOR }];
const SCENE = [["camera", ["Camera"]], ["grid", ["VoxelGrid"]], ["lamp", ["Light"], 1]];

test("rows: entities under their parents, what brushes made under its grid, a group per cell or chunk", () => {
  const rows = sceneRows(copyOf(SCENE).list(), MADE);
  const seen = rows.map((r) => `${"  ".repeat(r.depth)}${r.label}${r.description ? ` (${r.description})` : ""}`);
  assert.deepStrictEqual(seen, [
    "camera",
    "grid",
    "  lamp",
    "  cell 0, 0, 2 (made)",
    "    box (made)",
    "      lid (made)",
    "  chunk 0, 0, 0 (made by Maze)",
    "    floor (made)",
  ]);
  assert.strictEqual(new Set(rows.map((r) => r.id)).size, rows.length, "each its own id");
  assert.deepStrictEqual(rows.map((r) => r.children), [false, true, false, true, true, false, true, false]);
  assert.deepStrictEqual(rows.map((r) => r.folded), [false, false, false, true, true, true, true, true], "what's made starts folded");
  assert.deepStrictEqual(rows.map((r) => r.entity), [0, 1, 2, ...Array(5).fill(undefined)], "the file's only");
  assert.deepStrictEqual(rows.slice(0, 3).map((r) => r.icon), ["device-camera", "symbol-namespace", "lightbulb"]);
});

test("what a grid's brushes made isn't shown under another entity that has its place now; a mark says so", () => {
  const rows = sceneRows(copyOf([["camera"], ["player 2", ["Server", "Disabled"]], [null, ["VoxelGrid"]]]).list(), [{ made: BOX }]);
  assert.deepStrictEqual(rows.map((r) => [r.label, r.description]), [["camera", undefined], ["player 2", "server, disabled"], ["entity 3", undefined]]);
});

const PINE = { grid: 0, point: 7, name: "pine" };
const PLACED = [{ made: PINE }, { made: { ...PINE, name: "trunk" }, parent: "pine" }, { made: { ...PINE, point: 9 } }, { made: { ...PINE, point: 9, name: "trunk" }, parent: "pine" }];

test("what's placed on a terrain is one group, each by its number with what it's made of; Delete takes its point", async () => {
  const { editor, asked } = editorOf([["land", ["Terrain", "PointBrushes"]]], { madeList: PLACED });
  const { posted, registered } = load(editor);
  const { rows } = posted.find((m) => m.type === "tree");
  const seen = rows.map((r) => `${"  ".repeat(r.depth)}${r.label} (${r.description})`);
  assert.deepStrictEqual(seen, ["land (undefined)", "  placed (2)", "    pine 7 (made)", "      trunk 7 (made)", "    pine 9 (made)", "      trunk 9 (made)"]);
  assert.strictEqual(new Set(rows.map((r) => r.id)).size, rows.length);
  const { ICONS } = await import("../media/menuIcons.js");
  for (const row of rows) assert.ok(ICONS[row.icon], row.icon);
  await registered["okami.sceneDelete"]({ made: rows[4].made }); // (its row's button)
  editor.made = { ref: PINE, components: [] };
  await registered["okami.sceneDelete"]({ entity: undefined, made: undefined }); // (the key, on the one selected)
  const edits = asked.filter(([what]) => what === "edit").map(([, changes]) => changes);
  assert.deepStrictEqual(edits, [[{ change: "remove_point", entity: 0, point: 9 }], [{ change: "remove_point", entity: 0, point: 7 }]]);
});

test("the page has every icon a row can have", async () => {
  const { ICONS } = await import("../media/menuIcons.js");
  const rows = sceneRows(copyOf([...SCENE, ["plain"]]).list(), MADE);
  for (const icon of [...rows.map((r) => r.icon), "chevron-right", "add", "trash"]) assert.ok(ICONS[icon], icon);
});

test("the row under the pointer is hovered in the editor, until it's left, hidden or another scene's", () => {
  const { editor, asked } = editorOf(SCENE, { madeList: MADE });
  const { hub, posted, say, view, visibility, changed } = load(editor);
  const { rows } = posted.find((m) => m.type === "tree");
  const id = (label) => rows.find((r) => r.label === label).id;
  say({ type: "hover", id: id("lamp") });
  say({ type: "hover", id: id("lid") });
  say({ type: "hover", id: id("cell 0, 0, 2") });
  say({ type: "hover", id: null });
  assert.deepStrictEqual(asked.splice(0), [
    ["hover", { entity: 2 }],
    ["hover", { made: LID, group: false }],
    ["hover", { made: BOX, group: true }],
    ["hover", null],
  ]);
  assert.deepStrictEqual([editor.selection, editor.made], [[], null], "nothing selected by it");
  say({ type: "hover", id: id("camera") });
  view.visible = false;
  visibility.fire();
  assert.deepStrictEqual(asked.splice(0), [["hover", { entity: 0 }], ["hover", null]], "the panel hidden");
  say({ type: "hover", id: id("camera") });
  hub.current = editorOf([["other"]]).editor;
  changed.fire();
  assert.deepStrictEqual(asked.splice(0), [["hover", { entity: 0 }], ["hover", null]], "another scene shown");
});

test("chosen in the page: the editor's; the editor's selection: shown, and in view when it's picked there", () => {
  const { editor, asked } = editorOf(SCENE, { madeList: MADE });
  const { posted, say, selected, picked, changed } = load(editor);
  const { rows } = posted.find((m) => m.type === "tree");
  const id = (label) => rows.find((r) => r.label === label).id;
  posted.length = 0;
  say({ type: "select", ids: [id("camera"), id("lamp")], active: id("lamp") });
  say({ type: "select", ids: [id("lid")], active: id("lid") });
  say({ type: "select", ids: [], active: null });
  assert.deepStrictEqual(asked, [["select", [0, 2], 2], ["made", LID], ["select", [], null]]);
  selected.fire(editor);
  changed.fire();
  assert.deepStrictEqual(posted, [], "the page has it already");
  // Picked in the viewport, several of them.
  editor.selectMany([2, 0], 0);
  selected.fire(editor);
  picked.fire({ editor, index: 0 });
  const both = { type: "selected", ids: [id("lamp"), id("camera")], active: id("camera") };
  assert.deepStrictEqual(posted.splice(0), [both, { ...both, reveal: true }]);
  // A click on nothing there.
  editor.selectMany([], null);
  selected.fire(editor);
  assert.deepStrictEqual(posted, [{ type: "selected", ids: [], active: null }]);
});

test("dropped on a row: under it, but never under itself; a key's command run", async () => {
  const { editor, asked } = editorOf(SCENE);
  const { say, ran } = load(editor);
  say({ type: "drop", entities: [0], parent: 2 });
  say({ type: "drop", entities: [2], parent: null });
  assert.deepStrictEqual(asked, [
    ["edit", [{ change: "reparent", entity: 0, parent: 2 }]],
    ["edit", [{ change: "reparent", entity: 2, parent: null }]],
  ]);
  say({ type: "drop", entities: [1], parent: 2 });
  assert.strictEqual(asked.length, 2, "the grid isn't put under its lamp");
  assert.match(ran.pop(), /can't go under itself/);
  say({ type: "command", command: "delete", entity: 2 });
  say({ type: "command", command: "constructor" });
  assert.deepStrictEqual(ran, [["okami.sceneDelete", { entity: 2 }]]);
});
