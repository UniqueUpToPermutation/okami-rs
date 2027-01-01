// @ts-check
// A scene open in VS Code (docs/design/scene-session.md): a custom
// document. The scene is the helper's (sceneSession.js); VS Code is given a
// step to undo for each edit made there, whoever made it, and asks it to
// save, revert and back up. The file changed on disk (git, a text editor):
// what differs is taken as one step.
"use strict";

const vscode = require("vscode");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { SceneSession } = require("./sceneSession");

/** The file changing is looked at once it has settled this long (ms). */
const SETTLE_MS = 100;

/** Those open. @type {Set<SceneDocument>} */
const documents = new Set();
/** @type {vscode.EventEmitter<vscode.CustomDocumentEditEvent<SceneDocument>>} */
const edited = new vscode.EventEmitter();

class SceneDocument {
  /** @param {vscode.Uri} uri @param {string} [backup] edits that weren't saved when it was last open */
  constructor(uri, backup) {
    this.uri = uri;
    /** Where its last backup is. @type {string | undefined} */
    this.backupFile = backup;
    /** Its path in the content folder (the tab says). */
    this.path = "";
    this.told = new vscode.EventEmitter();
    this.refused = new vscode.EventEmitter();
    /** The scene as the helper tells it: fired with whether it was just opened. */
    this.onTold = this.told.event;
    this.onRefused = this.refused.event;
    /** Its file asked about already. */
    this.asking = false;
    this.session = new SceneSession({
      onTold: (opened) => this.told.fire(opened),
      onRefused: (message) => this.refused.fire(message),
      onStep: () =>
        edited.fire({
          document: this,
          label: "Edit scene",
          undo: () => this.session.history("undo"),
          redo: () => this.session.history("redo"),
        }),
    });
    const folder = vscode.Uri.file(path.dirname(uri.fsPath));
    this.watcher = vscode.workspace.createFileSystemWatcher(new vscode.RelativePattern(folder, path.basename(uri.fsPath)));
    /** @type {NodeJS.Timeout | undefined} */
    let timer;
    const later = () => {
      clearTimeout(timer);
      timer = setTimeout(() => this.changedOnDisk(), SETTLE_MS);
    };
    this.watcher.onDidChange(later);
    this.watcher.onDidCreate(later);
    documents.add(this);
  }

  /** The scene opened in a helper (another: with what wasn't saved). @param {(command: any) => void} send */
  open(send) {
    const unsaved = this.session.dirty || !this.session.copy;
    const backup = unsaved && this.backupFile && fs.existsSync(this.backupFile) ? this.backupFile : undefined;
    this.session.start(send, { file: this.uri.fsPath, path: this.path, ...(backup ? { backup } : {}) });
  }

  /** What isn't saved kept for the next helper, before this one is stopped. */
  async keep() {
    if (!this.session.dirty) return;
    const file = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "okami-scene-")), path.basename(this.uri.fsPath));
    if (await this.session.backup(file)) this.backupFile = file;
  }

  async changedOnDisk() {
    const { session } = this;
    if (!session.send || this.asking) return;
    // It couldn't be read before: perhaps now.
    if (!session.copy) return this.open(session.send);
    if (session.dirty) {
      this.asking = true;
      const take = "Take the File's";
      const name = path.basename(this.uri.fsPath);
      const pick = await vscode.window.showWarningMessage(`${name} changed on disk, and has unsaved edits here.`, take, "Keep Mine");
      this.asking = false;
      if (pick !== take) return;
    }
    // Then it's as its file is: saved, so VS Code says so too.
    if (await session.reload()) await vscode.workspace.save(this.uri);
  }

  dispose() {
    documents.delete(this);
    this.watcher.dispose();
    this.told.dispose();
    this.refused.dispose();
  }
}

/**
 * The custom editor's provider; `resolve` puts a scene in its tab.
 * @param {(document: SceneDocument, panel: vscode.WebviewPanel) => void} resolve
 * @returns {vscode.CustomEditorProvider<SceneDocument>}
 */
function provider(resolve) {
  return {
    onDidChangeCustomDocument: edited.event,
    openCustomDocument: (uri, context) => new SceneDocument(uri, context.backupId),
    resolveCustomEditor: resolve,
    async saveCustomDocument(document) {
      await document.session.save();
      document.backupFile = undefined;
    },
    async saveCustomDocumentAs(document, target) {
      // Another file: VS Code opens it in this one's place.
      if (!(await document.session.backup(target.fsPath, true))) throw new Error("the scene editor's helper couldn't write it");
    },
    async revertCustomDocument(document) {
      document.backupFile = undefined;
      const { send } = document.session;
      if (send) document.session.start(send, { file: document.uri.fsPath, path: document.path });
    },
    async backupCustomDocument(document, context) {
      const file = context.destination.fsPath;
      await fs.promises.mkdir(path.dirname(file), { recursive: true });
      if (!(await document.session.backup(file))) throw new Error("the scene editor's helper couldn't back it up");
      document.backupFile = file;
      return { id: file, delete: () => [file, `${file}.heights`].forEach((f) => fs.rm(f, () => {})) }; // (its sculpted heightmaps beside it)
    },
  };
}

module.exports = { SceneDocument, provider, documents };
