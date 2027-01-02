// @ts-check
// The Timeline view (docs/design/timeline.md §5): a webview in a tab of its
// own in the bottom panel (beside Content's), running okami-webview's TimelineApp
// (crates/okami-webview/src/timeline.rs). It shows the active scene
// editor's animation tracks (sceneEditor.js `currentEditor`) and its
// playhead. The view only reads; what it changes comes back by kind and is
// asked of the scene editor's helper, which holds the scene and makes it
// (okami-editor `scene::animations`), as one edit of the scene editor's
// document (its undo, its save). (A particle effect's tracks are in its
// inspector: materialPanel.js.)
//
//   Timeline ──time { seconds, animation, playing }──▶ the editor's playhead (its helper draws that animation there, and lets its sounds be heard)
//            ──track_edits { edits }─────────▶ the helper's `track` changes, one step to undo
//            ──sound_edits { edits }─────────▶ `sound` changes, likewise
//            ──key { edit }──────────────────▶ `key`
//            ──animation_edit { edit }───────▶ `animation`
//            ──fps { fps }───────────────────▶ `fps`
//            ──look_through { entity, on }───▶ the editor's view through that camera (its helper: `through`), or back
//            ──undo · redo───────────────────▶ the scene editor's undo
//            ◀─scene { file, text, time, animation, marks, entity_icons, component_icons, cameras, looking } · clear── whenever the editor or its scene changes
//            ◀─waveforms { clips } · audio { config, listing }── when those change: how its sounds look (the helper's);
//                the project's buses (config/audio.toml) and sound files
//                (`text`: its tracks, sounds and animations; `marks`: which fields are colours or have a range, from the helper;
//                the icons: Codicons, the entities' as in the scene tree;
//                `cameras`: the entities with a `Camera`; `looking`: the one the view is through)
"use strict";

const vscode = require("vscode");
const path = require("path");
const { webviewHtml } = require("./webviewHtml");
const sceneEditor = require("./sceneEditor");
const sceneModel = require("./sceneModel");
const sceneParts = require("./sceneParts");

/** The scene's own tables it shows. */
const PARTS = ["timeline", "animation", "track", "sound", "clip"];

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
  /** What it was last told of sounds: these only when they change (waveforms are big). */
  /** @type {{ editor?: any, waveforms?: any, sounds?: any, clipFiles?: any }} */
  let told = {};
  /** The scene the view shows, or `clear`. */
  const send = () => {
    const editor = sceneEditor.currentEditor();
    if (!editor) {
      told = {};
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
      characters: copy ? sceneModel.characters(copy) : [],
      cameras: copy ? sceneModel.cameraNames(copy) : [],
      looking: (copy && editor.looking !== null && copy.nameOf(editor.looking)) || null,
    });
    if (ready) {
      const { waveforms, sounds, clipFiles } = editor;
      if (told.editor !== editor || told.waveforms !== waveforms) post({ type: "waveforms", clips: waveforms });
      if (told.editor !== editor || told.sounds !== sounds) post({ type: "audio", ...sounds });
      if (told.editor !== editor || told.clipFiles !== clipFiles) post({ type: "clips", files: clipFiles });
      told = { editor, waveforms, sounds, clipFiles };
    }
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
      told = {};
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
    /** One step to undo. @param {import("./sceneCopy").EditChange[]} changes */
    const ask = async (...changes) => {
      if (!(await editor.change(() => changes))) send(); // the view's own copy back to the scene's
    };
    switch (message.type) {
      case "time":
        editor.setTime(Number(message.seconds), typeof message.animation === "string" ? message.animation : undefined, message.playing === true);
        return;
      case "track_edits":
        if (Array.isArray(message.edits)) await ask(...message.edits.map((/** @type {any} */ edit) => ({ change: "track", edit })));
        return;
      case "sound_edits":
        if (Array.isArray(message.edits)) await ask(...message.edits.map((/** @type {any} */ edit) => ({ change: "sound", edit })));
        return;
      case "clip_edits":
        if (Array.isArray(message.edits)) await ask(...message.edits.map((/** @type {any} */ edit) => ({ change: "clip", edit })));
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
      case "look_through":
        if (!editor.lookThrough(String(message.entity), !!message.on)) send();
        return;
      case "undo":
      case "redo":
        await editor.history(message.type);
        return;
    }
  });
}

module.exports = { register };
