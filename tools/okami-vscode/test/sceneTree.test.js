// @ts-nocheck
// The Scene panel (sceneTree.js) with fakes for `vscode` and the scene
// editor: what brushes made shows under its grid, a group per cell or
// chunk, and choosing one selects it by name.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const Module = require("node:module");

/** A fake `vscode`, enough for sceneTree.js; the tree view it made. */
function fakeVscode() {
  const made = { view: null, provider: null };
  class EventEmitter {
    constructor() {
      this.listeners = [];
      this.event = (fn) => {
        this.listeners.push(fn);
        return { dispose() {} };
      };
    }
    fire(value) {
      for (const fn of this.listeners) fn(value);
    }
  }
  class TreeItem {
    constructor(label, collapsibleState) {
      this.label = label;
      this.collapsibleState = collapsibleState;
    }
  }
  const vscode = {
    EventEmitter,
    TreeItem,
    TreeItemCollapsibleState: { None: 0, Collapsed: 1, Expanded: 2 },
    ThemeIcon: class {
      constructor(id, color) {
        this.id = id;
        this.color = color;
      }
    },
    ThemeColor: class {
      constructor(id) {
        this.id = id;
      }
    },
    DataTransferItem: class {
      constructor(value) {
        this.value = value;
      }
    },
    window: {
      createTreeView(_id, options) {
        made.provider = options.treeDataProvider;
        const selection = new EventEmitter();
        made.view = {
          selection: [],
          visible: true,
          onDidChangeSelection: selection.event,
          choose(elements) {
            this.selection = elements;
            selection.fire({ selection: elements });
          },
          revealed: [],
          reveal(element) {
            this.revealed.push(element);
            return Promise.resolve();
          },
          dispose() {},
        };
        return made.view;
      },
      showInformationMessage() {},
    },
    commands: { registerCommand: () => ({ dispose() {} }) },
  };
  return { vscode, made };
}

/** sceneTree.js loaded with `vscode` and `./sceneEditor` faked. */
function load(editor) {
  const { vscode, made } = fakeVscode();
  const changed = new vscode.EventEmitter();
  const picked = new vscode.EventEmitter();
  const sceneEditor = {
    currentEditor: () => editor,
    onDidChange: changed.event,
    onDidPick: picked.event,
  };
  const original = Module._load;
  Module._load = function (request, parent, isMain) {
    if (request === "vscode") return vscode;
    if (request === "./sceneEditor") return sceneEditor;
    return original.call(this, request, parent, isMain);
  };
  try {
    const path = require.resolve("../sceneTree");
    delete require.cache[path];
    require(path).register({ subscriptions: [] }, { appendLine() {} });
  } finally {
    Module._load = original;
  }
  return { made, changed, picked };
}

/** A document of the scene with `entities`, as the helper would tell it. */
function documentOf(entities) {
  const { SceneCopy } = require("../sceneCopy");
  const component = (name) => ({ name, text: "" });
  const told = entities.map(([name, ...components], id) => ({ id, name, components: components.map(component) }));
  return { session: { copy: new SceneCopy({ entities: told }) }, uri: { path: "/x/main.scene.toml" } };
}

const SCENE = [["camera"], ["grid", "VoxelGrid"]];

test("what brushes made is under its grid, a group per cell or chunk; choosing one selects it by name", () => {
  const box = { grid: 1, cell: [0, 0, 2], name: "box" };
  const lid = { grid: 1, cell: [0, 0, 2], name: "lid" };
  const floor = { grid: 1, chunk: [0, 0, 0], generator: "Maze", name: "floor" };
  const chosen = [];
  const editor = {
    document: documentOf(SCENE),
    selected: null,
    selection: [],
    made: null,
    madeList: [{ made: box }, { made: lid, parent: "box" }, { made: floor }],
    selectMade(ref) {
      chosen.push(ref);
      editor.made = { ref, components: [] };
    },
    selectMany() {},
    select() {},
  };
  const { made, picked } = load(editor);
  const { provider, view } = made;
  const [camera, grid] = provider.getChildren(undefined);
  assert.deepStrictEqual(provider.getChildren(camera), []);
  const groups = provider.getChildren(grid);
  assert.strictEqual(groups.length, 2, "a cell's group and a chunk's");
  const labels = groups.map((g) => provider.getTreeItem(g).label);
  assert.deepStrictEqual(labels, ["cell 0, 0, 2", "chunk 0, 0, 0"]);
  assert.strictEqual(provider.getTreeItem(groups[1]).description, "made by Maze");
  assert.strictEqual(provider.getTreeItem(grid).collapsibleState, 2, "the grid opens onto them");

  // In the cell's group: the box, the lid under it (its parent by name).
  const [boxElement] = provider.getChildren(groups[0]);
  const boxItem = provider.getTreeItem(boxElement);
  assert.strictEqual(boxItem.label, "box");
  assert.strictEqual(boxItem.contextValue, "sceneMade", "none of the file's commands");
  assert.strictEqual(boxItem.iconPath.color.id, "disabledForeground", "greyed");
  const [lidElement] = provider.getChildren(boxElement);
  assert.strictEqual(provider.getTreeItem(lidElement).label, "lid");
  assert.strictEqual(provider.getParent(lidElement), boxElement);
  assert.strictEqual(provider.getParent(boxElement), groups[0]);
  assert.strictEqual(provider.getParent(groups[0]), grid);

  // Chosen: selected by name; a group alone selects nothing.
  view.choose([groups[0]]);
  assert.deepStrictEqual(chosen, []);
  view.choose([lidElement]);
  assert.deepStrictEqual(chosen, [lid]);

  // Picked in the viewport: shown selected here, not chosen again.
  picked.fire({ editor, index: null, made: box });
  assert.strictEqual(view.revealed.at(-1), boxElement);
  editor.made = { ref: box, components: [] };
  view.choose([boxElement]);
  assert.deepStrictEqual(chosen, [lid], "shown, not chosen");
});

test("what a grid's brushes made isn't shown under another entity that has its place now; a mark says so", () => {
  const editor = {
    // The grid is gone: what it made isn't told gone yet.
    document: documentOf([SCENE[0], ["player 2", "Server", "Disabled"], SCENE[1]]),
    selected: null,
    selection: [],
    made: null,
    madeList: [{ made: { grid: 1, cell: [0, 0, 2], name: "box" } }],
    selectMade() {},
    selectMany() {},
    select() {},
  };
  const { provider } = load(editor).made;
  const [camera, player, grid] = provider.getChildren(undefined);
  assert.deepStrictEqual([camera, player, grid].map((e) => provider.getChildren(e).length), [0, 0, 0]);
  assert.deepStrictEqual([camera, player].map((e) => provider.getTreeItem(e).description), [undefined, "server, disabled"]);
});
