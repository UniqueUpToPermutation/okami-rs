// @ts-check
// The Properties tab (a webview panel in the editor area, opened beside
// what you're working on): okami-webview's PropertiesApp
// (crates/okami-webview/src/properties.rs). It follows whichever okami tab
// was active last, its *source*:
// - a content browser (contentPanel.js) sends `inspect { model }`: the
//   selected file's or folder's settings; changes made here go back to it
//   (which writes them, as steps in the shared undo history: undoHub.js);
// - a compute graph (extension.js) gives `block { engine, block }`: the
//   selected block's details; a material inspector (materialPanel.js) too,
//   on its compile (or bake) blocks, under its live preview (`live`; the
//   selected node shown, `preview`; its process's events streamed as
//   `preview { event }`, the tab's commands coming back as
//   `preview { command }`);
// - a scene editor (sceneEditor.js) sends `entity { model, source }`: the
//   selected entity's components; changes (`entity_change`) and a behaviour
//   graph to open (`open_behaviour`) go back to it,
//   which writes them into the scene file. It has its own undo (the
//   document's): the view's Ctrl/Cmd+Z goes to it while it's followed.
// - a project's live settings (projectSettings.js) send
//   `settings { title, sections, text, source }`; edits come back as
//   `settings_edit { base, text, source }`, the file's new text and the one
//   it was made from.
// Message formats: the doc comment at the top of properties.rs.
"use strict";

const vscode = require("vscode");
const { placement, focusGroupCommand } = require("./propertiesPlacement");
const { webviewHtml } = require("./webviewHtml");
const undoHub = require("./undoHub");
const assetDrag = require("./assetDrag");
const { openType } = require("./typeSource");

/**
 * Something the Properties view can show: its latest message for the view
 * (or null: nothing yet) and what to do with the view's messages. A
 * content browser or scene editor also has a `key`, which its messages
 * carry, so a change goes to the one it was made for. A source with
 * `undo`/`redo` takes the view's Undo/Redo instead of the shared history.
 * `context`: a message sent before `state` whenever the source is followed
 * (a scene editor's content folder listing: `assets { listing }`).
 * `shown`: told when the view starts or stops showing it (followed, the
 * view open), so what it streams (`stream`) can wait meanwhile (a
 * material inspector's live preview).
 * @typedef {{ key?: string, state: any, context?: any, handle: (message: any) => void,
 *   undo?: () => void, redo?: () => void, shown?: (shown: boolean) => void }} Source
 */

/** The Properties tab, while open. @type {vscode.WebviewPanel | null} */
let view = null;
let ready = false;
/** @type {Source | null} */
let active = null;
/** @type {Map<string, Source>} sources with a key, by key */
const byKey = new Map();
/** @type {vscode.Uri} */
let media;
/** @type {vscode.OutputChannel} */
let log;

/** The newest size an okami editor reported of itself (`noteEditorSize`). @type {{ width: number, height: number } | null} */
let editorSize = null;

/**
 * An okami editor's size (the scene editor's viewport, as it resizes): the
 * editor area's shape, so a new Properties tab can open below a tall one.
 * @param {number} width @param {number} height
 */
function noteEditorSize(width, height) {
  if (width > 0 && height > 0) editorSize = { width, height };
}

/** @param {any} message */
function post(message) {
  if (view && ready) view.webview.postMessage(message);
}

/**
 * Register the `okami.showProperties` command (the tab itself is made when
 * first needed: `reveal`).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} output
 */
function register(context, output) {
  media = vscode.Uri.joinPath(context.extensionUri, "media");
  log = output;
  context.subscriptions.push(vscode.commands.registerCommand("okami.showProperties", () => reveal()));
}

/**
 * Make the Properties tab, without focus: beside the active editor, or
 * below it when it's taller than wide (its group split downward, then the
 * focus given back to it).
 */
async function create() {
  /** @type {vscode.ViewColumn} */
  let viewColumn = vscode.ViewColumn.Beside;
  const where = placement(editorSize);
  const size = editorSize ? `${editorSize.width}x${editorSize.height}` : "unknown";
  log.appendLine(`properties: opening ${where} (editor ${size}, ${vscode.window.tabGroups.all.length} group(s))`);
  /** @type {number | undefined} */
  let giveBack;
  if (where === "below") {
    try {
      giveBack = vscode.window.tabGroups.activeTabGroup.viewColumn;
      await vscode.commands.executeCommand("workbench.action.newGroupBelow");
      // The new group: the empty one (it may or may not have the focus now).
      const empty = vscode.window.tabGroups.all.find((g) => g.tabs.length === 0);
      if (empty) viewColumn = empty.viewColumn;
      else log.appendLine("properties: no empty group after splitting below; beside");
    } catch (err) {
      log.appendLine(`properties: couldn't split below (${err}); beside`);
    }
  }
  // Made meanwhile (two reveals at once): that one.
  if (view) return;
  const panel = vscode.window.createWebviewPanel(
    "okami.properties",
    "Properties",
    { viewColumn, preserveFocus: true },
    // Keep the WebAssembly app alive while the tab is hidden.
    { enableScripts: true, retainContextWhenHidden: true, localResourceRoots: [media] },
  );
  panel.iconPath = vscode.Uri.joinPath(media, "icon.svg");
  view = panel;
  ready = false;
  panel.webview.onDidReceiveMessage((message) => {
    if (message.type === "ready") {
      ready = true;
      if (active && active.context) post(active.context);
      post(active && active.state ? active.state : { type: "clear" });
      if (active && active.shown) active.shown(true);
    } else if (message.type === "undo") {
      if (active && active.undo) active.undo();
      else undoHub.undo();
    } else if (message.type === "redo") {
      if (active && active.redo) active.redo();
      else undoHub.redo();
    } else if (message.type === "error") {
      log.appendLine(`properties: ${message.message}`);
      require("./notify").errors().error("properties", `the Properties view: ${message.message}`);
    } else if (message.type === "open_type" && typeof message.name === "string") {
      // A type's name was clicked in a block's details: its source.
      openType(vscode, message.name, panel.viewColumn, log).catch((err) => log.appendLine(`open type: ${err}`));
    } else if (message.type === "entity_change" && message.source !== undefined) {
      const target = byKey.get(message.source);
      if (target) target.handle(message);
      else post({ type: "error", message: "That scene editor is closed, so its change can't be made." });
    } else if (message.type === "open_behaviour" && message.source !== undefined) {
      // A behaviour graph's open button: the scene editor it's from shows it.
      const target = byKey.get(message.source);
      if (target) target.handle(message);
    } else if (message.type === "settings_edit" && message.source !== undefined) {
      // A project's config (projectSettings.js), followed or not.
      const target = byKey.get(message.source);
      if (target) target.handle(message);
    } else if (message.type === "inspect_change" && message.source !== undefined) {
      // To the browser it names (it may not be the one followed now).
      const target = byKey.get(message.source);
      if (target) target.handle(message);
      else post({ type: "error", message: "That content browser is closed, so its change can't be made." });
    } else if (message.type === "open") {
      // An asset's open button: in another column than this tab's.
      const column = panel.viewColumn === vscode.ViewColumn.One ? vscode.ViewColumn.Two : vscode.ViewColumn.One;
      if (active) active.handle({ ...message, column });
    } else if (active) {
      active.handle(message);
    }
  });
  // Assets dragged onto its asset fields (assetDrag.js).
  const drops = assetDrag.addTarget({ post: (m) => panel.webview.postMessage(m), visible: () => panel.visible });
  panel.onDidDispose(() => {
    drops.dispose();
    view = null;
    ready = false;
    if (active && active.shown) active.shown(false);
  });
  panel.webview.html = webviewHtml(panel.webview, media, "properties");
  // Splitting moved the focus to the new group: back to the editor.
  if (giveBack !== undefined && vscode.window.tabGroups.activeTabGroup.viewColumn !== giveBack) {
    const focus = focusGroupCommand(giveBack);
    if (focus) await vscode.commands.executeCommand(focus);
  }
}

/** Make a keyed source reachable by key (until `forget`). @param {Source} source */
function track(source) {
  if (source.key !== undefined) byKey.set(source.key, source);
}

/** Follow `source` (its tab became active). @param {Source} source */
function follow(source) {
  if (active === source) return;
  if (active && active.shown) active.shown(false);
  active = source;
  if (source.context) post(source.context);
  post(source.state || { type: "clear" });
  if (view && ready && source.shown) source.shown(true);
}

/**
 * Something `source` streams (a live preview's frames): sent if it's the
 * one followed and the view is open; else dropped (it holds them while
 * not `shown`).
 * @param {Source} source @param {any} message
 */
function stream(source, message) {
  if (active === source) post(message);
}

/** `source` has something new to show (shown if it's the one followed). @param {Source} source @param {any} state */
function update(source, state) {
  source.state = state;
  if (active === source) post(state);
}

/** `source`'s context changed (sent if it's the one followed). @param {Source} source @param {any} context */
function setContext(source, context) {
  source.context = context;
  if (active === source) post(context);
}

/** `source` is gone (its tab closed). @param {Source} source */
function forget(source) {
  if (source.key !== undefined && byKey.get(source.key) === source) byKey.delete(source.key);
  if (active !== source) return;
  if (source.shown) source.shown(false);
  active = null;
  post({ type: "clear" });
}

/**
 * Show the Properties tab (made beside the active editor the first time),
 * without taking focus. Returns false: focus never moves (callers used to
 * take it back).
 * @returns {Promise<boolean>}
 */
async function reveal() {
  if (!view) await create();
  else if (!view.visible) view.reveal(view.viewColumn, true);
  return false;
}

/** Send the view a message (e.g. preview bytes it asked its source for). @param {any} message */
function send(message) {
  post(message);
}

module.exports = { register, track, follow, update, setContext, forget, send, stream, reveal, noteEditorSize };
