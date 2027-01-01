// @ts-check
// A content folder as asset fields and their pickers in Properties take it
// (`assets { listing }`: properties.rs), listed again a little after it
// changes: for a scene editor's entities (sceneEditor.js) and a project's
// default scene (projectSettings.js).
"use strict";

const vscode = require("vscode");
const content = require("./content");
const projects = require("./projects");

/** How long after a change it's listed again: a save touches several files. */
const SETTLE_MS = 300;

/** The sound files okami plays (okami-asset's importer). */
const SOUND_FILE = /\.(wav|ogg|mp3|flac)$/i;

/**
 * The Properties message listing the content folder `root`, built into
 * `out`. Scenes' and libraries' texts go too (their generators' outputs are
 * assets to pick), and the built thumbnails' index (outputs' pictures). The
 * key matches the content browser's, which its drags carry.
 * @param {string} root @param {string} out
 * @param {{ file: string, text: string }} [edited] a file as it is in an editor, instead of on disk
 */
function assets(root, out, edited) {
  const { dirs, files } = content.scanContent(root);
  const generators = (/** @type {string} */ p) => /\.(scene|prefab|gen)\.toml$/.test(p);
  const listed = files.map(({ path, size, mtime, text }) => {
    if (!generators(path)) return { path, size, mtime };
    return { path, size, mtime, text: edited && path === edited.file ? edited.text : text };
  });
  const { items } = content.readThumbnails(out);
  return { type: "assets", listing: { root: projects.pathKey(root), dirs, files: listed, thumbnails: items } };
}

/**
 * Of a content folder's `listing`, its sound files (what the Timeline's
 * picker offers), and every folder.
 * @param {{ root: string, dirs: string[], files: { path: string }[] }} listing
 */
function sounds({ root, dirs, files }) {
  return { root, dirs, files: files.filter(({ path }) => SOUND_FILE.test(path)) };
}

/**
 * Calls `changed` a little after something in the content folder `root`
 * changes, or its thumbnails (in `out`) are drawn again, until disposed.
 * @param {string} root @param {string} out @param {() => void} changed
 * @returns {{ dispose: () => void }}
 */
function watch(root, out, changed) {
  /** @type {NodeJS.Timeout | undefined} */
  let timer;
  const soon = () => {
    clearTimeout(timer);
    timer = setTimeout(changed, SETTLE_MS);
  };
  const watchers = [
    new vscode.RelativePattern(vscode.Uri.file(root), "**/*"),
    new vscode.RelativePattern(vscode.Uri.file(out), `${content.THUMBNAILS}/index.json`),
  ].map((pattern) => vscode.workspace.createFileSystemWatcher(pattern));
  for (const watcher of watchers) {
    watcher.onDidCreate(soon);
    watcher.onDidDelete(soon);
    watcher.onDidChange(soon);
  }
  return {
    dispose() {
      clearTimeout(timer);
      for (const watcher of watchers) watcher.dispose();
    },
  };
}

module.exports = { assets, sounds, watch };
