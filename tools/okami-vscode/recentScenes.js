// @ts-check
// "okami: Open Recent Scene": the scenes opened in the scene editor, most
// recent first, in a quick pick (this window's project: workspaceState).
"use strict";

const path = require("path");
const { sceneStem } = require("./sceneFiles");
const fs = require("fs");

/** workspaceState key: the scenes' paths, most recent first. */
const KEY = "okami.recentScenes";
/** How many are kept. */
const MAX = 30;

/**
 * `list` with `file` first (moved there if it was in it), at most `max`.
 * @param {string[]} list @param {string} file @param {number} [max]
 */
function remember(list, file, max = MAX) {
  return [file, ...list.filter((f) => f !== file)].slice(0, max);
}

/**
 * What the quick pick offers: `list` without the scene open now (`active`,
 * so the first is the one before it) and without files gone; each by name,
 * its folder beside it (relative to `root` when inside it).
 * @param {string[]} list @param {string | null} active @param {string | null} root
 * @param {(file: string) => boolean} exists
 */
function items(list, active, root, exists) {
  return list
    .filter((file) => file !== active && exists(file))
    .map((file) => {
      const folder = path.dirname(file);
      const rel = root && !path.relative(root, folder).startsWith("..") ? path.relative(root, folder) : folder;
      return { label: sceneStem(file), description: rel || ".", file };
    });
}

/** @type {import("vscode").ExtensionContext | null} */
let state = null;

/**
 * Register the command; scenes are remembered by `record`.
 * @param {import("vscode").ExtensionContext} context
 */
function register(context) {
  const vscode = require("vscode");
  state = context;
  context.subscriptions.push(
    vscode.commands.registerCommand("okami.recentScenes", async () => {
      const list = context.workspaceState.get(KEY, /** @type {string[]} */ ([]));
      const tab = vscode.window.tabGroups.activeTabGroup.activeTab;
      const input = tab && tab.input;
      const active = input instanceof vscode.TabInputCustom && input.viewType === "okami.sceneEditor" ? input.uri.fsPath : null;
      const root = vscode.workspace.workspaceFolders ? vscode.workspace.workspaceFolders[0].uri.fsPath : null;
      const offered = items(list, active, root, (f) => fs.existsSync(f));
      if (offered.length === 0) {
        vscode.window.showInformationMessage("No other scenes opened yet.");
        return;
      }
      const pick = await vscode.window.showQuickPick(offered, { placeHolder: "Open a recent scene", matchOnDescription: true });
      if (pick) await vscode.commands.executeCommand("vscode.openWith", vscode.Uri.file(pick.file), "okami.sceneEditor");
    }),
  );
}

/** The scene `file` was opened or brought forward: first in the list. @param {string} file */
function record(file) {
  if (!state) return;
  const list = state.workspaceState.get(KEY, /** @type {string[]} */ ([]));
  if (list[0] !== file) state.workspaceState.update(KEY, remember(list, file)).then(undefined, () => {});
}

module.exports = { register, record, remember, items };
