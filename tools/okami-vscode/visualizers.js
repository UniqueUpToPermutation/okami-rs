// @ts-check
// The debug visualizers: what an okami draws over its scene to show how it
// works (navigation graphs, colliders…), turned on in the Debugging tab's
// Visualizers view, or with *okami: Debug Visualizers…*. What's on is the
// workspace's, and told to every okami connected (`visualizers`,
// crates/okami-protocol): a running game, and the scene editor, editing and
// playing. Without `vscode` at the top, so `Visualizers` is testable with
// plain Node (`npm test`).
"use strict";

/**
 * Those there are: their names are okami's (crates/okami-vscode
 * `visualizers`); one an older okami doesn't know, it ignores.
 */
const ALL = [
  { name: "navigation", label: "Navigation graphs", doc: "Every NavGraph: its nodes, and the edges joining them." },
  { name: "colliders", label: "Colliders", doc: "Every Collider's shape: what raycasts and the game's rules meet." },
  { name: "collision_trees", label: "Collision trees (TLAS)", doc: "Each scene's tree of boxes in the sim's collision world: leaves yellow, branches by height; a placed scene is one leaf of the scene above, and turns with it." },
  { name: "bounds", label: "Culling bounds", doc: "The box round each thing drawn: what the renderer decides by whether it's in view." },
  { name: "bounds_tree", label: "Culling bounds (TLAS)", doc: "Each scene's tree of boxes the renderer finds what's in view with: leaves yellow (each thing's box, a little bigger, so small moves leave the tree alone), branches by height." },
  { name: "mesh_levels", label: "Mesh levels", doc: "Each mesh coloured by which of its simpler versions is drawn: green the mesh as it is, then yellow, red and violet for coarser ones; cyan a flat card standing in for something far away." },
  { name: "occlusion", label: "Ambient occlusion", doc: "How open each pixel is, white to black, in place of the picture: how dark corners and creases are made. Only in scenes that ask for it (an Ambient's occlusion_radius)." },
];

/** Which are on: remembered, and told to each session. */
class Visualizers {
  /**
   * @param {{ get: (key: string) => any, update: (key: string, value: any) => any }} store
   * @param {() => Iterable<{ connected: boolean, hello: any, send: (message: any) => void }>} sessions
   */
  constructor(store, sessions) {
    this.store = store;
    this.sessions = sessions;
    const saved = store.get("okami.visualizers");
    /** @type {Set<string>} */
    this.on = new Set(Array.isArray(saved) ? saved.filter((name) => ALL.some((v) => v.name === name)) : []);
  }

  /** Those on from now on. @param {Iterable<string>} names */
  set(names) {
    this.on = new Set(names);
    this.store.update("okami.visualizers", [...this.on]);
    for (const session of this.sessions()) {
      if (session.connected && session.hello) this.tell(session);
    }
  }

  /** @param {string} name @param {boolean} on */
  turn(name, on) {
    const names = new Set(this.on);
    if (on) names.add(name);
    else names.delete(name);
    this.set(names);
  }

  /** What's on, to one session (it just said hello). @param {{ send: (message: any) => void }} session */
  tell(session) {
    session.send({ type: "visualizers", shown: [...this.on] });
  }
}

/**
 * The view and the command (at activation).
 * @param {import("vscode").ExtensionContext} context
 * @param {() => Iterable<import("./sessions").Session>} sessions
 * @returns {Visualizers}
 */
function register(context, sessions) {
  const vscode = require("vscode");
  const visualizers = new Visualizers(context.workspaceState, sessions);
  const changed = new vscode.EventEmitter();
  const view = vscode.window.createTreeView("okami.visualizers", {
    treeDataProvider: {
      onDidChangeTreeData: changed.event,
      getChildren: (/** @type {any} */ parent) => (parent ? [] : ALL),
      getTreeItem: (/** @type {typeof ALL[number]} */ { name, label, doc }) => {
        const item = new vscode.TreeItem(label);
        item.id = name;
        item.tooltip = doc;
        const on = visualizers.on.has(name);
        item.checkboxState = on ? vscode.TreeItemCheckboxState.Checked : vscode.TreeItemCheckboxState.Unchecked;
        return item;
      },
    },
  });
  context.subscriptions.push(
    changed,
    view,
    view.onDidChangeCheckboxState(({ items }) => {
      for (const [{ name }, state] of items) visualizers.turn(name, state === vscode.TreeItemCheckboxState.Checked);
    }),
    vscode.commands.registerCommand("okami.visualizers", async () => {
      const picks = ALL.map(({ name, label, doc }) => ({ name, label, detail: doc, picked: visualizers.on.has(name) }));
      const picked = await vscode.window.showQuickPick(picks, {
        canPickMany: true,
        title: "Debug Visualizers",
        placeHolder: "Drawn over the scene, in running games and the scene editor",
      });
      if (!picked) return;
      visualizers.set(picked.map((p) => p.name));
      changed.fire(undefined);
    }),
  );
  return visualizers;
}

module.exports = { ALL, Visualizers, register };
