// The palette's logic (palette.js): what it shows, the keys given.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const palette = require("../palette");

test("the palette shows every brush type, in order, with its picture (none: a plain brush), key and whether it's painted", () => {
  const editor = {
    voxelKinds: ["wall", "plain", "crate", "goal"],
    voxelIcons: [
      { kind: "wall", image: "icons.png", part: [0, 0, 0.25, 0.5] },
      { kind: "crate", image: "maze.gen.toml#crate.material" },
      { kind: "goal", image: "missing.png", part: [0, 0, 0.5, 1] },
      { kind: "old", image: "icons.png" },
    ],
    paintKind: "crate",
    iconFile: (image) => ({ "icons.png": "/p/content/icons.png", "maze.gen.toml#crate.material": "/p/target/content/@thumbnails/a.png" })[image] ?? null,
  };
  const items = palette.paletteItems(editor, { 3: "crate", 5: "plain" }, (file) => `src:${file}`);
  assert.deepStrictEqual(
    items.map(({ kind, image, src, part, key, current }) => [kind, image, src, part, key, current]),
    [
      ["wall", "icons.png", "src:/p/content/icons.png", [0, 0, 0.25, 0.5], null, false],
      ["plain", null, null, null, "5", false],
      ["crate", "maze.gen.toml#crate.material", "src:/p/target/content/@thumbnails/a.png", null, "3", true],
      ["goal", "missing.png", null, null, null, false],
      ["old", "icons.png", "src:/p/content/icons.png", null, null, false],
    ],
    "no icon: no picture; an icon not built yet: no picture either; one with an icon not in the kinds still shown",
  );
});

test("a part of no size is all of the picture", () => {
  assert.strictEqual(palette.validPart([0, 0, 0, 1]), null);
  assert.deepStrictEqual(palette.validPart([0, 0, 1, 1]), [0, 0, 1, 1]);
});

test("a digit goes to one brush: taken from another, the brush's old one freed, the same again takes it away", () => {
  let keys = palette.assignKey({}, "wall", "1");
  assert.deepStrictEqual(keys, { 1: "wall" });
  keys = palette.assignKey(keys, "crate", "2");
  keys = palette.assignKey(keys, "wall", "3");
  assert.deepStrictEqual(keys, { 2: "crate", 3: "wall" }, "wall's 1 freed");
  keys = palette.assignKey(keys, "goal", "2");
  assert.deepStrictEqual(keys, { 2: "goal", 3: "wall" }, "crate lost its 2");
  keys = palette.assignKey(keys, "goal", "2");
  assert.deepStrictEqual(keys, { 3: "wall" }, "the same digit again: none");
  keys = palette.assignKey(keys, "wall", null);
  assert.deepStrictEqual(keys, {});
  assert.deepStrictEqual(palette.assignKey({}, "wall", "0"), {}, "only 1–9");
});

test("a part of a picture fills the tile", () => {
  assert.deepStrictEqual(palette.partStyle(null), { size: "contain", position: "center" });
  // The second of four across, the first of two down.
  assert.deepStrictEqual(palette.partStyle([0.25, 0, 0.25, 0.5]), { size: "400% 200%", position: `${(0.25 / 0.75) * 100}% 0%` });
  assert.deepStrictEqual(palette.partStyle([0.75, 0.5, 0.25, 0.5]), { size: "400% 200%", position: "100% 100%" });
});

test("the palette groups brushes by set: the painted grid's sets only, else every set and then the rest", () => {
  const editor = {
    voxelKinds: ["block", "wall", "crate", "loose"],
    voxelIcons: [],
    voxelSets: [
      { name: "blocks", kinds: ["block"] },
      { name: "maze", kinds: ["wall", "crate"] },
    ],
    paintSets: /** @type {string[]} */ ([]),
    paintKind: null,
    iconFile: () => null,
  };
  const groups = () => palette.paletteGroups(editor, {}, (f) => f).map((g) => [g.set, g.items.map((i) => i.kind)]);
  assert.deepStrictEqual(groups(), [
    ["blocks", ["block"]],
    ["maze", ["wall", "crate"]],
    [null, ["loose"]],
  ]);
  assert.strictEqual(palette.allowedKinds(editor), null, "a grid naming no sets: every brush");
  editor.paintSets = ["maze"];
  assert.deepStrictEqual(groups(), [["maze", ["wall", "crate"]]]);
  assert.deepStrictEqual(palette.allowedKinds(editor), ["wall", "crate"]);
  editor.paintSets = ["maze", "blocks", "unknown"];
  assert.deepStrictEqual(groups(), [["maze", ["wall", "crate"]], ["blocks", ["block"]], ["unknown", []]], "in the grid's order");
  assert.deepStrictEqual(palette.allowedKinds(editor), ["wall", "crate", "block"]);
});

test("a content brush set joins the kinds, sets and icons: its tiles the icons, said again it replaces itself", () => {
  const editor = {
    voxelKinds: ["wall"],
    voxelSets: [{ name: "maze", kinds: ["wall"] }],
    voxelIcons: [{ kind: "wall", image: "icons.png" }],
  };
  const name = "platformer.gen.toml#tiles.brushes";
  const first = palette.withBrushSets(
    editor,
    [{ name, kinds: ["ground", "coin"] }, { name: 3 }],
    [{ kind: "coin", image: "icons/platformer.png", part: [0.75, 0, 0.25, 0.5] }, { kind: 1 }],
  );
  assert.deepStrictEqual(first.voxelKinds, ["wall", "ground", "coin"]);
  assert.deepStrictEqual(first.voxelSets.map((s) => s.name), ["maze", name], "the malformed one left out");
  assert.deepStrictEqual(first.voxelIcons.map((i) => i.kind), ["wall", "coin"]);
  const again = palette.withBrushSets({ ...editor, ...first }, [{ name, kinds: ["ground", "spike"] }], []);
  assert.deepStrictEqual(again.voxelSets.find((s) => s.name === name)?.kinds, ["ground", "spike"], "replaced");
  assert.deepStrictEqual(again.voxelKinds, ["wall", "ground", "coin", "spike"]);
  // Shown under its set when the painted grid names it.
  const groups = palette.paletteGroups({ ...first, paintKind: null, paintSets: [name], iconFile: () => "x.png" }, {}, (f) => f);
  assert.deepStrictEqual(groups.map((g) => [g.set, g.items.map((i) => [i.kind, i.part])]), [
    [name, [["ground", null], ["coin", [0.75, 0, 0.25, 0.5]]]],
  ]);
});
