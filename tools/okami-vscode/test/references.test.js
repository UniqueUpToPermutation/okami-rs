// @ts-check
// `npm test`: what names a moved file follows it (references.js, undo.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const references = require("../references");
const { contentSteps, makeStash } = require("../undo");

const LEVEL = `# scenes/player.scene.toml is the player
[[entity]]
name = "scenes/player.scene.toml"   # a name, not a path
mesh = "blocks.gen.toml#block.mesh" # blocks.gen.toml
local = "#cube.mesh"
[entity.PrefabInstance]
prefab = 'scenes/player.scene.toml'
note = """
"scenes/player.scene.toml" """
list = ["textures/a.png", "textures/gone.png"]
[entity."textures/a.png"]
color = { op = "functions/ridged", bumps = "bumps", image = "textures/a.png" }
far = { op = "engine:functions/ridged" }
behaviour = { graph = "textures" }
`;

function project() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "okami-refs-"));
  const files = {
    "okami.toml": "[project]\nname = \"p\"\n",
    "config/engine.toml": "[modules.sim]\nscene = \"scenes/level.scene.toml\" # first\n",
    "content/blocks.gen.toml": "",
    "content/scenes/level.scene.toml": LEVEL,
    "content/scenes/player.scene.toml": "mesh = \"blocks.gen.toml#player.mesh\"\r\nself = \"#x.mesh\"\r\n",
    "content/textures/a.png": "png",
    "content/functions/ridged.function.toml": "",
    "crates/game/src/lib.rs": "fn f() {\n  load(\"blocks.gen.toml#tile.mesh\");\n  include_str!(\"../../../content/scenes/player.scene.toml\");\n}\n",
  };
  for (const [rel, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true });
    fs.writeFileSync(path.join(dir, rel), text);
  }
  const stash = makeStash(os.tmpdir());
  /** @type {{ unsaved: string | null }} */
  const state = { unsaved: null };
  const steps = contentSteps(path.join(dir, "content"), stash.dir, async () => {}, stash.id, (paths) =>
    state.unsaved && paths.some((p) => p.endsWith(/** @type {string} */ (state.unsaved))) ? state.unsaved : null,
  );
  return { dir, steps, state, read: (/** @type {string} */ rel) => fs.readFileSync(path.join(dir, ...rel.split("/")), "utf8") };
}

test("a moved file's path changes where it's a value, and nowhere else", async () => {
  const { steps, read } = project();
  const step = await steps.move([["scenes/player.scene.toml", "player.scene.toml"]]);
  assert.strictEqual(read("content/scenes/level.scene.toml"), LEVEL.replace("'scenes/player.scene.toml'", "'player.scene.toml'"));
  assert.deepStrictEqual((step.inCode || []).map((c) => [c.name, c.line]), [["scenes/player.scene.toml", 2]]);
  await step.undo();
  assert.strictEqual(read("content/scenes/level.scene.toml"), LEVEL);
});

test("parts, functions, folders, the config, and files that move themselves", async () => {
  const { dir, steps, read } = project();
  fs.mkdirSync(path.join(dir, "content", "lib"));
  const step = await steps.move([["blocks.gen.toml", "lib/b.gen.toml"], ["scenes", "lib/scenes"], ["functions", "lib/fx"], ["textures", "lib/textures"]]);
  const level = read("content/lib/scenes/level.scene.toml");
  assert.match(level, /mesh = "lib\/b\.gen\.toml#block\.mesh" # blocks\.gen\.toml/);
  assert.match(level, /op = "lib\/fx\/ridged", bumps = "bumps", image = "lib\/textures\/a\.png"/);
  assert.match(level, /op = "engine:functions\/ridged"/, "the engine's");
  assert.match(level, /\["lib\/textures\/a\.png", "textures\/gone\.png"\]/, "one that was never there isn't touched");
  assert.match(level, /\[entity\."textures\/a\.png"\]/, "a key");
  assert.match(level, /graph = "textures"/, "a word that's also a folder");
  assert.strictEqual(read("content/lib/scenes/player.scene.toml"), "mesh = \"lib/b.gen.toml#player.mesh\"\r\nself = \"#x.mesh\"\r\n");
  assert.match(read("config/engine.toml"), /scene = "lib\/scenes\/level\.scene\.toml" # first/);
  // An edit made since survives the undo.
  fs.appendFileSync(path.join(dir, "content/lib/scenes/level.scene.toml"), "# more\n");
  await step.undo();
  assert.strictEqual(read("content/scenes/level.scene.toml"), LEVEL + "# more\n");
  assert.match(read("config/engine.toml"), /"scenes\/level\.scene\.toml"/);
  await step.redo();
  assert.match(read("config/engine.toml"), /"lib\/scenes\/level\.scene\.toml"/);
});

for (const ending of [".wgsl", ".rs"]) {
  test(`a function written in code (${ending}) is followed too`, async () => {
    const { dir, steps, read } = project();
    fs.renameSync(path.join(dir, "content/functions/ridged.function.toml"), path.join(dir, `content/functions/ridged${ending}`));
    await steps.rename([[`functions/ridged${ending}`, `functions/waves${ending}`]]);
    assert.match(read("content/scenes/level.scene.toml"), /op = "functions\/waves"/);
    await assert.rejects(steps.rename([[`functions/waves${ending}`, "functions/waves.function.toml"]]), new RegExp(`has to end in \\${ending}`));
  });
}

test("a rename counts too; what can't be named, or isn't saved, stops it", async () => {
  const { dir, steps, state, read } = project();
  await steps.rename([["functions/ridged.function.toml", "functions/waves.function.toml"]]);
  assert.match(read("content/scenes/level.scene.toml"), /op = "functions\/waves"/);
  await assert.rejects(steps.move([["functions/waves.function.toml", "waves.function.toml"]]), /needs a folder/);
  await assert.rejects(steps.rename([["functions/waves.function.toml", "functions/waves.toml"]]), /has to end in/);
  state.unsaved = "level.scene.toml"; // names what's moved
  await assert.rejects(steps.move([["textures/a.png", "a.png"]]), /level\.scene\.toml has unsaved changes/);
  assert.ok(fs.existsSync(path.join(dir, "content/textures/a.png")), "nothing was moved");
});
