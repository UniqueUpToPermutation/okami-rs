// @ts-check
// The State Machines view (docs/design/state-machines.md §6): a webview in
// a tab of its own in the bottom panel (beside the Timeline), running
// okami-webview's MachinesApp (crates/okami-webview/src/machines.rs) on the
// graph canvas. It shows the active scene editor's machines
// (sceneEditor.js `currentEditor`) and previews them: it runs the machine
// itself and sends what to show each frame, which the scene editor's
// helper draws. What it changes comes back by kind and is asked
// of the helper, which makes it (okami-editor `scene::machines`), as one
// edit of the scene editor's document (its undo, its save). The selected state or
// transition is shown in the Properties view, whose changes come back here.
//
//   State Machines ──machine_edit { edit }──▶ the helper's `machine` change
//                  ──layers { layers }──────▶ the editor's helper: these animations, blended (a preview's frame)
//                  ──time { seconds, animation }─▶ the playhead again (the preview stopped)
//                  ──select { item? }───────▶ the Properties view (a form for it; its machine_edit back here)
//                  ──undo · redo────────────▶ the scene editor's undo
//                  ◀─scene { file, text, time, animation } · clear── whenever the editor or its scene changes (`text`: its machines and animations)
"use strict";

const vscode = require("vscode");
const path = require("path");
const { webviewHtml } = require("./webviewHtml");
const sceneEditor = require("./sceneEditor");
const sceneParts = require("./sceneParts");
const properties = require("./propertiesView");

/** The scene's own tables it shows. */
const PARTS = ["machine", "state", "transition", "timeline", "animation", "track", "sound", "clip"];

/**
 * Register the State Machines view (at activation).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  context.subscriptions.push(
    vscode.window.registerWebviewViewProvider(
      "okami.machines",
      {
        resolveWebviewView(view) {
          view.webview.options = { enableScripts: true, localResourceRoots: [media] };
          attach(view, log);
          view.webview.html = webviewHtml(view.webview, media, "machines");
        },
      },
      // Keep the WebAssembly app (its pan, what's selected, a preview) while hidden.
      { webviewOptions: { retainContextWhenHidden: true } },
    ),
  );
}

/** @param {vscode.WebviewView} view @param {vscode.OutputChannel} log */
function attach(view, log) {
  let ready = false;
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
    const file = path.basename(editor.document.uri.fsPath);
    post({ type: "scene", file, text: sceneEditor.partsOf(editor.document, PARTS), time: editor.time, animation: editor.animation });
    // What the content browser asked to see, once this scene is shown.
    const asked = ready ? sceneParts.take("machine", editor.document.uri.fsPath) : null;
    if (asked !== null) post({ type: "show", name: asked });
  };
  const following = sceneEditor.onDidChange(send);
  const asking = sceneParts.onDidRequest(send);
  view.onDidDispose(() => asking.dispose());

  /** A change to the machines, from this view or the Properties form. @param {any} edit */
  const edit = async (edit) => {
    const editor = sceneEditor.currentEditor();
    if (!editor) return;
    const done = await editor.change(() => [{ change: "machine", edit }]);
    if (!done) send(); // the view's own copy back to the scene's
  };

  // The selected state or transition, in the Properties view.
  /** @type {import("./propertiesView").Source} */
  const source = {
    state: null,
    handle(message) {
      if (message && message.type === "machine_edit") edit(message.edit);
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
    if (message.type === "ready") {
      ready = true;
      send();
      return;
    }
    if (message.type === "error") {
      log.appendLine(`state machines: ${message.message}`);
      require("./notify").errors().error("state machines", `the State Machines view: ${message.message}`);
      return;
    }
    if (message.type === "select") {
      const item = message.item ?? null;
      properties.update(source, { type: "machine", item });
      // Something picked here: Properties follows it (nothing: it stays),
      // but isn't opened (a double-click does: `show_properties`).
      if (item) properties.follow(source);
      return;
    }
    if (message.type === "show_properties") {
      properties.follow(source);
      properties.reveal();
      return;
    }
    if (message.type === "machine_edit") {
      await edit(message.edit);
      return;
    }
    const editor = sceneEditor.currentEditor();
    if (!editor) return;
    switch (message.type) {
      case "layers":
        if (Array.isArray(message.layers)) editor.showLayers(message.layers);
        return;
      case "time":
        editor.setTime(Number(message.seconds), typeof message.animation === "string" ? message.animation : undefined);
        return;
      case "undo":
      case "redo":
        await editor.history(message.type);
        return;
    }
  });
}

module.exports = { register };
