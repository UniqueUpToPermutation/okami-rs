// @ts-check
// Whole-text edits of one file, each made from a text the editor of it had:
// written only while the file still is that text, so an old copy never
// overwrites newer changes. With an Undo and Redo of its own, which hold to
// the same. One at a time, in the order asked for. No `vscode` import, so
// it's testable with plain Node (projectSettings.js gives it the file).
"use strict";

/**
 * `read`: the file's text now, or null while that can't be told (the editor
 * and the disk differ). `write`: replaces it; false if it couldn't.
 * `refused`: told why nothing was written.
 * @typedef {{ read: () => Promise<string | null>, write: (text: string) => Promise<boolean>, refused: (why: string) => void }} File
 */

const CHANGED = "The file has changed since these settings were read, so nothing was written. They show what it has now: make the change again.";
const NOT_UNDONE = "The file has changed since that edit, so it can't be undone or redone here.";
const NOT_WRITTEN = "The file couldn't be written.";

class FileEdits {
  /** @param {File} file */
  constructor(file) {
    this.file = file;
    /** What each edit made here changed, oldest first. @type {{ before: string, after: string }[]} */
    this.undoStack = [];
    /** @type {{ before: string, after: string }[]} */
    this.redoStack = [];
    this.busy = Promise.resolve();
  }

  /** The file, `before` until now, becomes `after`. @param {string} before @param {string} after */
  edit(before, after) {
    return this.next(async () => {
      if (before === after || !(await this.replace(before, after, CHANGED))) return;
      this.undoStack.push({ before, after });
      this.redoStack.length = 0;
    });
  }

  undo() {
    return this.next(async () => {
      const last = this.undoStack[this.undoStack.length - 1];
      if (!last) return;
      if (await this.replace(last.after, last.before, NOT_UNDONE)) this.redoStack.push(/** @type {any} */ (this.undoStack.pop()));
    });
  }

  redo() {
    return this.next(async () => {
      const last = this.redoStack[this.redoStack.length - 1];
      if (!last) return;
      if (await this.replace(last.before, last.after, NOT_UNDONE)) this.undoStack.push(/** @type {any} */ (this.redoStack.pop()));
    });
  }

  /** @param {string} from @param {string} to @param {string} why said if the file isn't `from` */
  async replace(from, to, why) {
    if ((await this.file.read()) !== from) {
      this.file.refused(why);
      return false;
    }
    if (await this.file.write(to)) return true;
    this.file.refused(NOT_WRITTEN);
    return false;
  }

  /** @param {() => Promise<void>} act */
  next(act) {
    const done = this.busy.then(act);
    this.busy = done.catch(() => {});
    return done;
  }
}

module.exports = { FileEdits, CHANGED, NOT_UNDONE, NOT_WRITTEN };
