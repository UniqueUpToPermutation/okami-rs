// okami's file icons in the vscode-icons theme.
//
// VS Code shows a language's icon (package.json `languages[].icon`) only
// for files the file icon theme has none for, and vscode-icons has one for
// every `.toml`: there, scenes, prefabs, generators and functions look like
// any TOML file. vscode-icons takes custom icons instead: SVGs named
// `file_type_<icon>.svg` in a `vsicons-custom-icons` folder under
// `vsicons.customIconFolderPath`, matched by `vsicons.associations.files`.
// With vscode-icons the active theme, okami puts its icons there and adds
// its associations (the user's own kept); vscode-icons then offers a
// restart. Nothing is done under any other theme.

// @ts-check
"use strict";

const fs = require("fs");
const path = require("path");

const FOLDER = "vsicons-custom-icons";

/** okami's icons: vscode-icons' icon name, our SVG, the extensions matched. */
const ICONS = [
  { icon: "okami_scene", svg: "scene.svg", extensions: ["scene.toml"] },
  { icon: "okami_prefab", svg: "prefab.svg", extensions: ["prefab.toml"] },
  { icon: "okami_generator", svg: "material.svg", extensions: ["gen.toml"] },
  { icon: "okami_function", svg: "function.svg", extensions: ["function.toml"] },
];

/**
 * `existing` (the user's `vsicons.associations.files`) with okami's
 * associations in, each once; the user's others kept as they are. Null if
 * nothing would change.
 * @param {any[]} existing
 */
function withAssociations(existing) {
  const list = Array.isArray(existing) ? existing.slice() : [];
  let changed = false;
  for (const { icon, extensions } of ICONS) {
    const want = { icon, extensions, format: "svg" };
    const at = list.findIndex((a) => a && a.icon === icon);
    if (at < 0) {
      list.push(want);
      changed = true;
    } else if (JSON.stringify(list[at]) !== JSON.stringify(want)) {
      list[at] = want;
      changed = true;
    }
  }
  return changed ? list : null;
}

/**
 * Copies okami's SVGs into `<parent>/vsicons-custom-icons` as vscode-icons
 * names them; true if any file was new or different.
 * @param {string} media the extension's `media/icons`
 * @param {string} parent
 */
function copyIcons(media, parent) {
  const dir = path.join(parent, FOLDER);
  fs.mkdirSync(dir, { recursive: true });
  let changed = false;
  for (const { icon, svg } of ICONS) {
    const from = fs.readFileSync(path.join(media, svg));
    const to = path.join(dir, `file_type_${icon}.svg`);
    let old = null;
    try {
      old = fs.readFileSync(to);
    } catch {
      // Not there yet.
    }
    if (!old || !old.equals(from)) {
      fs.writeFileSync(to, from);
      changed = true;
    }
  }
  return changed;
}

/**
 * @param {import("vscode").ExtensionContext} context
 * @param {(line: string) => void} log
 */
async function apply(context, log) {
  const vscode = require("vscode");
  if (vscode.workspace.getConfiguration("workbench").get("iconTheme") !== "vscode-icons") return;
  const vsicons = vscode.workspace.getConfiguration("vsicons");
  // The user's own folder if they have one (ours go beside theirs), else ours.
  let parent = vsicons.get("customIconFolderPath") || "";
  const ours = context.globalStorageUri.fsPath;
  let changed = false;
  if (!parent) {
    parent = ours;
    await vsicons.update("customIconFolderPath", parent, vscode.ConfigurationTarget.Global);
    changed = true;
  }
  try {
    changed = copyIcons(path.join(context.extensionPath, "media", "icons"), parent) || changed;
  } catch (e) {
    log(`okami icons for vscode-icons: couldn't write into ${parent}: ${e}`);
    return;
  }
  const files = withAssociations(vsicons.get("associations.files"));
  if (files) {
    await vsicons.update("associations.files", files, vscode.ConfigurationTarget.Global);
    changed = true;
  }
  if (changed) {
    log(`okami icons for vscode-icons: in ${path.join(parent, FOLDER)}`);
    // vscode-icons rebuilds its theme from the settings and asks to restart.
    await vscode.commands.executeCommand("vscode-icons.regenerateIcons").then(undefined, () => {});
  }
}

/**
 * @param {import("vscode").ExtensionContext} context
 * @param {(line: string) => void} log
 */
function register(context, log) {
  const vscode = require("vscode");
  apply(context, log).catch((e) => log(`okami icons for vscode-icons: ${e}`));
  context.subscriptions.push(
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration("workbench.iconTheme")) apply(context, log).catch((err) => log(`okami icons for vscode-icons: ${err}`));
    }),
  );
}

module.exports = { register, withAssociations, copyIcons, ICONS };
