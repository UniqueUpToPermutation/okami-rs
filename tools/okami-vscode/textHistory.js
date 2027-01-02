// @ts-check
// A file's texts as they were: undo and redo for an editor whose changes
// come from two views (the Animation Tree editor and the Properties tab),
// where VS Code's own undo reaches only the active one. No `vscode` import,
// so it's testable with plain Node (`npm test`).
"use strict";

/** Changes coming closer together than this are one step (a value dragged). */
const TOGETHER_MS = 300;
/** As many steps as are kept. */
const STEPS = 200;

class TextHistory {
  /** @param {string} text */
  constructor(text) {
    this.text = text;
    /** @type {string[]} */
    this.past = [];
    /** @type {string[]} */
    this.future = [];
    this.last = -Infinity;
  }

  /**
   * It's `text` now (at `now`, in ms).
   * @param {string} text @param {number} now
   */
  changed(text, now) {
    if (text === this.text) return;
    if (now - this.last > TOGETHER_MS || this.past.length === 0) {
      this.past.push(this.text);
      if (this.past.length > STEPS) this.past.shift();
    }
    this.last = now;
    this.future = [];
    this.text = text;
  }

  /** The text a step back, which it then is; null: there's none. */
  undo() {
    return this.step(this.past, this.future);
  }

  /** The text a step forward again; null: there's none. */
  redo() {
    return this.step(this.future, this.past);
  }

  /** @param {string[]} from @param {string[]} to */
  step(from, to) {
    const text = from.pop();
    if (text === undefined) return null;
    to.push(this.text);
    this.text = text;
    this.last = -Infinity;
    return text;
  }
}

module.exports = { TextHistory, TOGETHER_MS };
