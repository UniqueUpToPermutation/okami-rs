// @ts-check
// `npm test`: finding a Rust type's definition from its path (typeSource.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { shortName, rank, definitionsIn, openType } = require("../typeSource");

test("the name is the path's last segment", () => {
  assert.strictEqual(shortName("okami_visual::scene::RenderSceneGlobals"), "RenderSceneGlobals");
  assert.strictEqual(shortName("Plain"), "Plain");
});

test("the file matching the crate and modules wins", () => {
  const places = [
    { file: "/w/crates/okami-sim/src/blocks.rs" },
    { file: "/w/crates/okami-visual/src/text/mod.rs" },
    { file: "/w/crates/okami-visual/src/scene.rs" },
  ];
  assert.strictEqual(rank("okami_visual::scene::RenderSceneGlobals", places)[0].file, "/w/crates/okami-visual/src/scene.rs");
  // A module that's a folder (`text/mod.rs`).
  assert.strictEqual(rank("okami_visual::text::TextDraw", places)[0].file, "/w/crates/okami-visual/src/text/mod.rs");
  // Nothing matches: the first found stays first.
  assert.strictEqual(rank("other::Thing", places)[0].file, "/w/crates/okami-sim/src/blocks.rs");
});

test("definitions are found by keyword and whole name", () => {
  const text = [
    "use crate::RenderSceneGlobals;",
    "/// The globals.",
    "#[derive(Debug)]",
    "pub struct RenderSceneGlobals {",
    "    pub(crate) struct SceneGlobalsMore;",
    "pub(crate) enum Mode { A }",
    "pub type RenderSet = (A, B);",
    "trait Component {}",
  ].join("\n");
  assert.deepStrictEqual(definitionsIn(text, "RenderSceneGlobals"), [{ line: 3, column: 11 }]);
  assert.deepStrictEqual(definitionsIn(text, "Mode"), [{ line: 5, column: 16 }]);
  assert.deepStrictEqual(definitionsIn(text, "RenderSet"), [{ line: 6, column: 9 }]);
  assert.deepStrictEqual(definitionsIn(text, "Component"), [{ line: 7, column: 6 }]);
  assert.deepStrictEqual(definitionsIn(text, "Missing"), []);
});

test("a definition opens in a tab of its own, beside Properties: a preview tab would close the scene's", async () => {
  /** @type {any[]} */
  const shown = [];
  const text = "/// A card.\npub struct Card {}\n";
  const vscode = /** @type {any} */ ({
    ViewColumn: { One: 1, Two: 2 },
    SymbolKind: {},
    Position: class {
      constructor(/** @type {number} */ line, /** @type {number} */ character) {
        Object.assign(this, { line, character });
      }
    },
    Range: class {
      constructor(/** @type {any} */ start) {
        this.start = start;
      }
    },
    commands: { executeCommand: async () => [] },
    workspace: { findFiles: async () => [{ fsPath: "/w/crates/menu/src/cards.rs" }], fs: { readFile: async () => Buffer.from(text) } },
    window: { showTextDocument: async (/** @type {any} */ uri, /** @type {any} */ options) => shown.push({ uri, options }) },
  });
  await openType(vscode, "menu::cards::Card", 2);
  assert.strictEqual(shown.length, 1);
  assert.strictEqual(shown[0].uri.fsPath, "/w/crates/menu/src/cards.rs");
  assert.deepStrictEqual([shown[0].options.viewColumn, shown[0].options.preview], [1, false]);
  assert.deepStrictEqual({ ...shown[0].options.selection.start }, { line: 1, character: 11 });
});
