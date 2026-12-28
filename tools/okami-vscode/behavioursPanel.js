// @ts-check
// The Behaviours view (docs/design/behaviours.md): a webview in a tab of
// its own in the bottom panel (beside the Timeline and State Machines),
// running okami-webview's BehavioursApp (crates/okami-webview/src/behaviours.rs)
// on the graph canvas. It shows the active scene editor's behaviours. Every
// change is made by the view itself, in the scene's text, and comes back
// whole with the text it was made from: written as one edit of the scene
// editor's document (its undo, its save) only if the document still has
// that text (otherwise the view gets the text again). The selected node is
// shown in the Properties view, whose changes go to the view to be made.
//
//   Behaviours ──text { base, text }──▶ the scene editor's document (if still `base`)
//              ──select { item? }─────▶ the Properties view (a form for it; its behaviour_edit back)
//              ──undo · redo──────────▶ the scene editor's undo
//              ◀─blocks { blocks, tags, signals, game_enums, fields } the game's own nodes, and the names pins choose from (the scene editor's helper says them)
//              ◀─scene { file, text } · clear── whenever the editor or its text changes
//              ◀─apply { edit }───────── the Properties form's changes
"use strict";

const vscode = require("vscode");
const path = require("path");
const { webviewHtml } = require("./webviewHtml");
const sceneEditor = require("./sceneEditor");
const sceneParts = require("./sceneParts");
const properties = require("./propertiesView");
const { textIfStill } = require("./sceneText");

/**
 * Register the Behaviours view (at activation).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  context.subscriptions.push(
    vscode.window.registerWebviewViewProvider(
      "okami.behaviours",
      {
        resolveWebviewView(view) {
          view.webview.options = { enableScripts: true, localResourceRoots: [media] };
          attach(view, log);
          view.webview.html = webviewHtml(view.webview, media, "behaviours");
        },
      },
      // Keep the WebAssembly app (its pan, what's selected) while hidden.
      { webviewOptions: { retainContextWhenHidden: true } },
    ),
  );
}

/** @param {vscode.WebviewView} view @param {vscode.OutputChannel} log */
function attach(view, log) {
  let ready = false;
  /** The game's blocks the view has. @type {any[] | null} */
  let blocksSent = null;
  /** @param {any} message */
  const post = (message) => {
    if (ready) view.webview.postMessage(message);
  };
  /** The scene the view shows, or `clear`. */
  const send = () => {
    const editor = sceneEditor.currentEditor();
    if (!editor) {
      post({ type: "clear" });
      return;
    }
    // The game's own blocks, once its helper has said them.
    if (ready && editor.behaviourBlocks && editor.behaviourBlocks !== blocksSent) {
      blocksSent = editor.behaviourBlocks;
      post({ type: "blocks", blocks: blocksSent, tags: editor.tags, signals: editor.signals, game_enums: editor.gameEnums, fields: editor.componentFields });
    }
    post({ type: "scene", file: path.basename(editor.document.uri.fsPath), text: sceneEditor.textOf(editor.document) });
    // What the content browser asked to see, once this scene is shown.
    const asked = ready ? sceneParts.take("behaviour", editor.document.uri.fsPath) : null;
    if (asked !== null) post({ type: "show", name: asked });
  };
  const following = sceneEditor.onDidChange(send);
  const asking = sceneParts.onDidRequest(send);
  view.onDidDispose(() => asking.dispose());

  // The selected node, in the Properties view; its changes are made by the view.
  /** @type {import("./propertiesView").Source} */
  const source = {
    state: null,
    handle(message) {
      if (message && message.type === "behaviour_edit" && message.edit) post({ type: "apply", edit: message.edit });
    },
    undo: () => sceneEditor.currentEditor()?.history("undo"),
    redo: () => sceneEditor.currentEditor()?.history("redo"),
  };
  view.onDidDispose(() => {
    following.dispose();
    properties.forget(source);
  });

  view.webview.onDidReceiveMessage(async (message) => {
    if (!message || typeof message.type !== "string") return;
    switch (message.type) {
      case "ready":
        ready = true;
        blocksSent = null; // a view made again has none
        send();
        return;
      case "error":
        log.appendLine(`behaviours: ${message.message}`);
        require("./notify").errors().error("behaviours", `the Behaviours view: ${message.message}`);
        return;
      case "select": {
        const item = message.item ?? null;
        properties.update(source, { type: "behaviour", item });
        // Something picked here: Properties follows it (nothing: it stays),
        // but isn't opened (a double-click does: `show_properties`).
        if (item) properties.follow(source);
        return;
      }
      case "show_properties":
        properties.follow(source);
        properties.reveal();
        return;
      case "text": {
        const editor = sceneEditor.currentEditor();
        if (!editor) return;
        const done = await editor.change((text) => textIfStill(text, message));
        if (!done) send(); // made from an older text: the view's copy again
        return;
      }
      case "undo":
      case "redo":
        await sceneEditor.currentEditor()?.history(message.type);
        return;
    }
  });
}

module.exports = { register };
