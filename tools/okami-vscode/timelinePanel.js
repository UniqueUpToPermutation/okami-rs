// @ts-check
// The Timeline view (docs/design/timeline.md §5): a webview in a tab of its
// own in the bottom panel (beside Content's), running okami-webview's TimelineApp
// (crates/okami-webview/src/timeline.rs). It shows the active scene
// editor's animation tracks (sceneEditor.js `currentEditor`) and its
// playhead. The view only reads; what it changes comes back by kind and is
// made here, in the scene's text (sceneText.js `editTrack`, `keyTrack`,
// `editAnimation`, `setFps`), as one edit of the scene editor's document
// (its undo, its save).
//
//   Timeline ──time { seconds, animation }──▶ the editor's playhead (its helper draws that animation there)
//            ──track_edit { edit }───────────▶ sceneText.editTrack
//            ──key { animation, entity, field, time, value }─▶ sceneText.keyTrack
//            ──animation_edit { edit }───────▶ sceneText.editAnimation
//            ──fps { fps }───────────────────▶ sceneText.setFps
//            ──undo · redo───────────────────▶ the scene editor's undo
//            ◀─scene { file, text, time, animation } · clear── whenever the editor or its text changes
"use strict";

const vscode = require("vscode");
const path = require("path");
const { webviewHtml } = require("./webviewHtml");
const sceneEditor = require("./sceneEditor");
const sceneParts = require("./sceneParts");
const sceneText = require("./sceneText");

/**
 * Register the Timeline view (at activation).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  context.subscriptions.push(
    vscode.window.registerWebviewViewProvider(
      "okami.timeline",
      {
        resolveWebviewView(view) {
          view.webview.options = { enableScripts: true, localResourceRoots: [media] };
          attach(view, log);
          view.webview.html = webviewHtml(view.webview, media, "timeline");
        },
      },
      // Keep the WebAssembly app (its zoom, what's selected) while hidden.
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
    post({ type: "scene", file, text: sceneEditor.textOf(editor.document), time: editor.time, animation: editor.animation });
    // What the content browser asked to see, once this scene is shown.
    const asked = ready ? sceneParts.take("animation", editor.document.uri.fsPath) : null;
    if (asked !== null) post({ type: "show", name: asked });
  };
  const following = sceneEditor.onDidChange(send);
  const asking = sceneParts.onDidRequest(send);
  view.onDidDispose(() => asking.dispose());
  view.onDidDispose(() => following.dispose());

  view.webview.onDidReceiveMessage(async (message) => {
    if (!message || typeof message.type !== "string") return;
    if (message.type === "ready") {
      ready = true;
      send();
      return;
    }
    if (message.type === "error") {
      log.appendLine(`timeline: ${message.message}`);
      require("./notify").errors().error("timeline", `the Timeline: ${message.message}`);
      return;
    }
    const editor = sceneEditor.currentEditor();
    if (!editor) return;
    switch (message.type) {
      case "time":
        editor.setTime(Number(message.seconds), typeof message.animation === "string" ? message.animation : undefined);
        return;
      case "track_edit": {
        const done = await editor.change((text) => sceneText.editTrack(text, message.edit));
        if (!done) send(); // the view's own copy back to the text's
        return;
      }
      case "key": {
        const { animation, entity, field, time, value } = message;
        const done = await editor.change((text) => sceneText.keyTrack(text, String(animation), String(entity), String(field), Number(time), value));
        if (!done) send();
        return;
      }
      case "animation_edit": {
        const done = await editor.change((text) => sceneText.editAnimation(text, message.edit));
        if (!done) send();
        return;
      }
      case "fps": {
        const done = await editor.change((text) => sceneText.setFps(text, Number(message.fps)));
        if (!done) send();
        return;
      }
      case "undo":
      case "redo":
        await editor.history(message.type);
        return;
    }
  });
}

module.exports = { register };
