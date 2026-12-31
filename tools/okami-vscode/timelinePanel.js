// @ts-check
// The Timeline view (docs/design/timeline.md §5): a webview in a tab of its
// own in the bottom panel (beside Content's), running okami-webview's TimelineApp
// (crates/okami-webview/src/timeline.rs). It shows the active scene
// editor's animation tracks (sceneEditor.js `currentEditor`) and its
// playhead. The view only reads; what it changes comes back by kind and is
// asked of the scene editor's helper, which holds the scene and makes it
// (okami-editor `scene::animations`), as one edit of the scene editor's
// document (its undo, its save). With a particle effect in the inspector
// in front (effectTracks.js), it shows that effect's tracks instead, and
// makes those edits itself, in the file's text; the inspector applies them.
//
//   Timeline ──time { seconds, animation }──▶ the editor's playhead (its helper draws that animation there)
//            ──track_edit { edit }───────────▶ the helper's `track` change
//            ──key { edit }──────────────────▶ `key`
//            ──animation_edit { edit }───────▶ `animation`
//            ──fps { fps }───────────────────▶ `fps`
//            ──undo · redo───────────────────▶ the scene editor's undo
//            ◀─scene { file, text, time, animation, marks, entity_icons, component_icons } · clear── whenever the editor or its scene changes
//            ◀─effect { file, output, text, tracks }── an effect's, instead of `scene`
//            ──effect_edit { before, after }─▶ the inspector's `put_text` (its undo, its save)
//                (`text`: its tracks and animations; `marks`: which fields are colours or have a range, from the helper;
//                the icons: Codicons, the entities' as in the scene tree)
"use strict";

const vscode = require("vscode");
const path = require("path");
const { webviewHtml } = require("./webviewHtml");
const effectTracks = require("./effectTracks");
const sceneEditor = require("./sceneEditor");
const sceneModel = require("./sceneModel");
const sceneParts = require("./sceneParts");

/** The scene's own tables it shows. */
const PARTS = ["timeline", "animation", "track"];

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
  /** The effect or scene the view shows, or `clear`. */
  const send = () => {
    const effect = effectTracks.current();
    if (effect) {
      const { file, output, text, tracks } = effect;
      post({ type: "effect", file, output, text, tracks });
      return;
    }
    const editor = sceneEditor.currentEditor();
    if (!editor) {
      post({ type: "clear" });
      return;
    }
    const file = path.basename(editor.document.uri.fsPath);
    const { copy } = editor.document.session;
    post({
      type: "scene",
      file,
      text: sceneEditor.partsOf(editor.document, PARTS),
      time: editor.time,
      animation: editor.animation,
      marks: editor.fieldMarks,
      entity_icons: copy ? sceneModel.entityIcons(copy) : {},
      component_icons: editor.componentIcons,
    });
    // What the content browser asked to see, once this scene is shown.
    const asked = ready ? sceneParts.take("animation", editor.document.uri.fsPath) : null;
    if (asked !== null) post({ type: "show", name: asked });
  };
  const following = sceneEditor.onDidChange(send);
  const asking = sceneParts.onDidRequest(send);
  view.onDidDispose(() => asking.dispose());
  view.onDidDispose(() => following.dispose());
  const effects = effectTracks.onDidChange(send);
  view.onDidDispose(() => effects.dispose());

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
    const effect = effectTracks.current();
    if (effect) {
      if (message.type === "effect_edit" && typeof message.before === "string" && typeof message.after === "string") {
        effect.edit(message.before, message.after);
      } else if (message.type === "undo" || message.type === "redo") {
        effect.history(message.type);
      }
      return;
    }
    const editor = sceneEditor.currentEditor();
    if (!editor) return;
    /** @param {import("./sceneCopy").EditChange} change */
    const ask = async (change) => {
      if (!(await editor.change(() => [change]))) send(); // the view's own copy back to the scene's
    };
    switch (message.type) {
      case "time":
        editor.setTime(Number(message.seconds), typeof message.animation === "string" ? message.animation : undefined);
        return;
      case "track_edit":
        await ask({ change: "track", edit: message.edit });
        return;
      case "key":
        await ask({ change: "key", edit: message.edit });
        return;
      case "animation_edit":
        await ask({ change: "animation", edit: message.edit });
        return;
      case "fps":
        await ask({ change: "fps", fps: Number(message.fps) });
        return;
      case "undo":
      case "redo":
        await editor.history(message.type);
        return;
    }
  });
}

module.exports = { register };
