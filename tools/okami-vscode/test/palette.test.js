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

test("a content brush is found at its tile in its generator's tileset", () => {
  const text = [
    "[generators.look.nodes.sheet.tiles]",
    '0 = { name = "coin", type = "sprite" }   # another generator\'s',
    "[generators.tiles.nodes.sheet]",
    'op = "tileset"',
    "",
    "[generators.tiles.nodes.sheet.tiles]",
    '0 = { name = "ground", type = "collider", look = "subtiles" }',
    '6 = { name = "coin", type = "pickup", value = 1 }',
  ].join("\n");
  assert.strictEqual(palette.brushLine(text, "tiles", "coin"), 7, "its own generator's, not another's");
  assert.strictEqual(palette.brushLine(text, "tiles", "ground"), 6);
  assert.strictEqual(palette.brushLine(text, "tiles", "mud"), 2, "not there: the generator");
  assert.strictEqual(palette.brushLine(text, "gone", "coin"), -1);
  assert.strictEqual(palette.brushLine(text.replace(/\n/g, "\r\n"), "tiles", "coin"), 7, "CRLF too");
  assert.deepStrictEqual(palette.contentSet("levels/a.gen.toml#tiles.brushes"), {
    file: "levels/a.gen.toml",
    generator: "tiles",
    output: "tiles.brushes",
  });
  assert.strictEqual(palette.brushTile(text, "tiles", "coin"), 6, "its tile's number");
  assert.strictEqual(palette.brushTile(text, "tiles", "ground"), 0);
  assert.strictEqual(palette.brushTile(text, "tiles", "mud"), null, "not a tile: none");
  assert.deepStrictEqual(palette.contentSet("levels/tiles.brushes.toml"), { file: "levels/tiles.brushes.toml", generator: null, output: null });
  const alone = text.split("\n").slice(2).join("\n");
  assert.strictEqual(palette.brushTile(alone, null, "coin"), 6, "the file's only generator's");
  assert.strictEqual(palette.contentSet("maze"), null, "a Rust set");
  assert.strictEqual(palette.contentSet(null), null);
});

test("a Rust brush is found where it's registered", () => {
  const found = (kind, text) => palette.rustBrushPattern(kind).test(text);
  assert.ok(found("wall", 'game.voxel_brush("wall", 0, make)'));
  assert.ok(found("wall", 'game\n    .pixel_brush_fn(\n        "wall",'));
  assert.ok(found("wall", 'types.brush_of::<Voxels, _>("wall", 1, f)'));
  assert.ok(!found("wall", 'let name = "wall";'), "a string alone isn't");
  assert.ok(!found("wall", 'game.voxel_brush("wallpaper", 0, make)'), "another brush");
  assert.ok(found("a.b", 'voxel_brush("a.b"') && !found("a.b", 'voxel_brush("axb"'), "its name taken literally");
});

test("a Rust brush registered by a loop or a constant is found where its name is", () => {
  const best = (kind, files) => {
    for (const pattern of palette.rustBrushPatterns(kind)) {
      for (const [name, text] of files) if (pattern.test(text)) return name;
    }
    return null;
  };
  const lib = ["lib.rs", "for kind in THINGS {\n    game.voxel_brush(kind, 0, make);\n}\ngame.voxel_brush(level::BLOCK, 1, f);"];
  const build = ["build.rs", '// "wall" in a comment\npub const THINGS: [&str; 2] = ["wall", "goal"];\nmatch kind {\n    "wall" => solid(),\n    "plateau" | "goal" => flat(),\n}'];
  const level = ["level.rs", 'pub const BLOCK: &str = "block";'];
  const direct = ["direct.rs", 'game.pixel_brush_fn("wall", 0, f);'];
  assert.strictEqual(best("wall", [lib, build, level]), "build.rs", "its match arm");
  assert.strictEqual(best("goal", [lib, build, level]), "build.rs", "an arm of several");
  assert.strictEqual(best("block", [lib, build, level]), "level.rs", "its constant");
  assert.strictEqual(best("wall", [lib, build, direct]), "direct.rs", "written out in a registration: first");
  assert.strictEqual(best("mud", [lib, build, level]), null);
  const mention = palette.rustBrushPatterns("wall")[3];
  assert.ok(!mention.test('// "wall" in a comment'), "comments aren't mentions");
});

test("the palette asks for a grid until brush mode has one to paint", () => {
  assert.strictEqual(palette.paletteEmpty({ paintBase: null }, [{ items: [1] }]), "Select a grid, a CSG object or a terrain.", "nothing selected: no brushes shown");
  assert.strictEqual(palette.paletteEmpty({ paintBase: "voxels" }, [{ items: [1] }]), null);
  assert.match(palette.paletteEmpty({ paintBase: "csg" }, []), /No face brushes/);
  assert.match(palette.paletteEmpty({ paintBase: "csg", csgMode: "object" }, [{ items: [1] }]), /^Object mode/);
  assert.match(palette.paletteEmpty({ paintBase: "csg", csgMode: "vertex" }, [{ items: [1] }]), /^Vertex mode/);
  assert.match(palette.paletteEmpty({ paintBase: "csg", csgMode: "face", elements: [] }, [{ items: [1] }]), /^Click a face/);
  assert.match(palette.paletteEmpty({ paintBase: "csg", csgMode: "face", elements: [{ entity: 1, face: "top" }] }, [{ items: [1] }]), /^A face selected/);
  assert.match(palette.paletteEmpty({ paintBase: "mesh" }, []), /no CSG object/);
  assert.match(palette.paletteEmpty({ paintBase: "terrain" }, []), /sculpts it.*no layers/);
  assert.strictEqual(palette.paletteEmpty({ paintBase: "terrain" }, [{ items: [1] }]), null);
  assert.strictEqual(palette.paletteEmpty({ paintBase: "pixels", paintSets: ["walls"] }, []), "No brushes in this grid's sets (Brush Sets, in Properties).");
  assert.strictEqual(palette.paletteEmpty({ paintBase: "voxels", paintSets: [] }, []), "The game has no brushes.");
});

test("a terrain's palette: its material's layers, the one painted with marked, and its plants", () => {
  const editor = {
    groundLayers: [{ name: "grass", image: "@textures/1" }, { name: "rock", image: "t/rock.png" }],
    groundPlants: [{ name: "rock", image: "t/pebble.mesh.toml" }],
    groundPlaced: [{ number: 3, name: "oak", image: "trees/oak.prefab.toml" }],
    groundKind: "layer:rock",
    iconFile: (/** @type {string} */ image) => (image === "t/rock.png" ? "/rock.png" : null),
  };
  const [group, plants, placed, ...rest] = palette.layerGroups(editor, { 2: "layer:rock", 3: "wall" }, (file) => `src:${file}`);
  assert.deepStrictEqual(rest, []);
  assert.deepStrictEqual(group.items.map((i) => [i.kind, i.label, i.src, i.key, i.current]), [["layer:grass", "grass", null, null, false], ["layer:rock", "rock", "src:/rock.png", "2", true]]);
  assert.deepStrictEqual([plants.set, plants.items.map((i) => [i.kind, i.label, i.current])], ["plants", [["plant:rock", "rock", false]]]);
  assert.deepStrictEqual([placed.set, placed.items.map((i) => [i.kind, i.label])], ["placed", [["place:3", "oak"], ["place:+", "add prefab…"]]]);
  assert.deepStrictEqual(["plant:a", "layer:a", "place:3", "brush:1"].map(palette.isGroundKind), [true, true, true, false]);
  assert.deepStrictEqual([palette.layerOf("layer:a:b"), palette.layerOf("wall")], ["a:b", null]);
  assert.deepStrictEqual(palette.layerGroups({ iconFile: () => null }, {}, String).map((g) => g.set), ["placed"], "a prefab can be added to any");
});

test("a CSG object's palette: its material brushes, always there, then its brush sets'", () => {
  const editor = {
    faceTypes: [{ name: "lamp", sets: ["lamps"] }, { name: "ivy", sets: ["plants"] }, { name: "plain" }],
    brushes: [
      { number: 1, label: "rock", type: "material", material: "rock.gen.toml#rock.material" },
      { number: 3, label: "lamp", type: "lamp", material: null },
    ],
    iconFile: (/** @type {string} */ image) => (image.startsWith("rock") ? "/thumbs/rock.png" : null),
  };
  const groups = palette.csgGroups(editor, { 3: "type:lamp", 5: "brush:1" }, (file) => `src:${file}`);
  assert.deepStrictEqual(
    groups.map((g) => [g.set, g.builtIn, g.items.map((i) => [i.kind, i.label, i.src, i.key])]),
    [
      ["material brushes", true, [["brush:1", "1: rock", "src:/thumbs/rock.png", "5"]]],
      ["lamps", false, [["brush:3", "3: lamp", null, null], ["type:lamp", "lamp", null, "3"]]],
      ["plants", false, [["type:ivy", "ivy", null, null]]],
      [null, false, [["type:plain", "plain", null, null]]],
    ],
    "no sets named: every one, then the types in none",
  );
  const kinds = (/** @type {any} */ e) => palette.csgGroups(e, {}, String).map((g) => [g.set, g.items.map((i) => i.kind)]);
  assert.deepStrictEqual(
    kinds({ ...editor, sets: ["plants"] }),
    [["material brushes", ["brush:1"]], ["plants", ["type:ivy"]], [null, ["brush:3"]]],
    "its sets only; a brush it has already still shown",
  );
  const bare = palette.csgGroups({ ...editor, faceTypes: [], brushes: [] }, {}, String);
  assert.deepStrictEqual(bare.map((g) => g.set), ["material brushes"], "there with nothing in it");
  assert.match(String(palette.paletteEmpty({ paintBase: "csg", csgMode: "face" }, bare)), /drop a material on a face/);
  assert.strictEqual(palette.allowedKinds({ paintBase: "csg", paintSets: ["lamps"], voxelSets: [] }), null, "its sets are no grid's");
  // What each tile writes: a number of the object's, or a brush (a scene's own material as `#gen.out`).
  const file = "scenes/court.scene.toml";
  assert.strictEqual(palette.faceBrushOf("brush:12", file), 12);
  assert.strictEqual(palette.faceBrushOf("brush:0", file), null);
  assert.deepStrictEqual(palette.faceBrushOf("type:lamp", file), { type: "lamp" });
  assert.deepStrictEqual(palette.faceBrushOf("material:rock.gen.toml#rock.material", file), { type: "material", material: "rock.gen.toml#rock.material" });
  assert.deepStrictEqual(palette.faceBrushOf(`material:${file}#stone.material`, file), { type: "material", material: "#stone.material" });
  assert.strictEqual(palette.faceBrushOf("crate", file), null, "a grid's brush names no face brush");
  assert.deepStrictEqual(["brush:1", "type:lamp", "material:a", "crate"].map(palette.isFaceKind), [true, true, true, false]);
});

test("a face brush type is found where the game's Rust registers it", () => {
  const pattern = palette.rustFaceTypePattern("lamp");
  assert.ok(pattern.test('game.face_brush_type::<Lamp>("lamp", |p, face| {'));
  assert.ok(pattern.test('face_brush_type( "lamp", make)'));
  assert.ok(pattern.test('game.face_brush_output::<Lamp>("lamp", 0, |p, face| {'));
  assert.ok(!pattern.test('game.pixel_brush_type::<Lamp>("lamp")'), "a content brush's isn't");
  assert.ok(!pattern.test('face_brush_type::<Lamp>("lamppost")'));
});
