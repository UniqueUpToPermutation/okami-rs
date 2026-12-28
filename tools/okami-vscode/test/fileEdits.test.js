// @ts-check
// `npm test`: whole-text edits that never overwrite newer changes (fileEdits.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { FileEdits, CHANGED, NOT_UNDONE, NOT_WRITTEN } = require("../fileEdits");

/** A file in memory, slow to write. @param {string} text */
function file(text) {
  const it = {
    text: /** @type {string | null} */ (text),
    /** @type {string[]} */ said: [],
    fails: false,
    read: async () => it.text,
    write: async (/** @type {string} */ to) => {
      await new Promise((r) => setTimeout(r, 2));
      if (!it.fails) it.text = to;
      return !it.fails;
    },
    refused: (/** @type {string} */ why) => void it.said.push(why),
  };
  return it;
}

test("an old copy never overwrites a newer file", async () => {
  const f = file("midi = true\n");
  const edits = new FileEdits(f);
  // The settings were read, then the file changed elsewhere (a branch).
  f.text = "audio = true\n";
  await edits.edit("midi = true\n", "midi = true\ntick_rate = 60\n");
  assert.deepStrictEqual([f.text, f.said], ["audio = true\n", [CHANGED]]);
  await edits.edit("audio = true\n", "audio = true\ntick_rate = 60\n");
  assert.strictEqual(f.text, "audio = true\ntick_rate = 60\n");
  // Not known what it has (the editor's and the disk's differ).
  f.text = null;
  await edits.edit("audio = true\ntick_rate = 60\n", "x");
  assert.deepStrictEqual([f.text, f.said.length], [null, 2]);
});

test("edits made quickly, each from the last, are all written", async () => {
  const f = file("0");
  const edits = new FileEdits(f);
  await Promise.all([edits.edit("0", "1"), edits.edit("1", "2"), edits.edit("2", "3")]);
  assert.deepStrictEqual([f.text, f.said], ["3", []]);
  await Promise.all([edits.undo(), edits.undo()]);
  assert.strictEqual(f.text, "1");
  await edits.redo();
  assert.strictEqual(f.text, "2");
  // A new edit: nothing left to redo.
  await edits.edit("2", "4");
  await edits.redo();
  assert.deepStrictEqual([f.text, f.said], ["4", []]);
});

test("undo leaves a file changed since alone, and works again once it's back", async () => {
  const f = file("a");
  const edits = new FileEdits(f);
  await edits.edit("a", "b");
  f.text = "newer";
  await edits.undo();
  assert.deepStrictEqual([f.text, f.said], ["newer", [NOT_UNDONE]]);
  f.text = "b";
  await edits.undo();
  assert.strictEqual(f.text, "a");
  await edits.undo();
  assert.deepStrictEqual([f.text, f.said.length], ["a", 1], "nothing left to undo");
});

test("a file that can't be written is said, and isn't an edit", async () => {
  const f = file("a");
  const edits = new FileEdits(f);
  f.fails = true;
  await edits.edit("a", "b");
  assert.deepStrictEqual([f.text, f.said], ["a", [NOT_WRITTEN]]);
  f.fails = false;
  await edits.undo();
  assert.strictEqual(f.text, "a");
});
