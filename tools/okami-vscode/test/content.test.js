// @ts-check
// `npm test`: the content browser's file side (content.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const content = require("../content");

function scratch() {
  return fs.mkdtempSync(path.join(os.tmpdir(), "okami-content-test-"));
}

/** @param {string} root @param {Record<string, string>} files */
function write(root, files) {
  for (const [rel, text] of Object.entries(files)) {
    const full = path.join(root, ...rel.split("/"));
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, text);
  }
}

test("scans like the build: sorted, / paths, hidden and Markdown skipped, TOML text included", () => {
  const root = scratch();
  write(root, {
    "b.png": "png",
    "a/textures.toml": "mips = false\n",
    "a/c.png": "png",
    ".git/config": "x",
    "a/.DS_Store": "x",
    "README.md": "# notes",
    "a/NOTES.MD": "notes",
    "a/more.markdown": "notes",
  });
  fs.mkdirSync(path.join(root, "empty"));
  const { dirs, files } = content.scanContent(root);
  assert.deepStrictEqual(dirs, ["a", "empty"]);
  assert.deepStrictEqual(
    files.map((f) => f.path),
    ["a/c.png", "a/textures.toml", "b.png"],
  );
  assert.strictEqual(files[1].text, "mips = false\n");
  assert.strictEqual(files[0].text, undefined);
  assert.strictEqual(files[2].size, 3);
});

test("a missing content folder is empty, not an error", () => {
  assert.deepStrictEqual(content.scanContent(path.join(scratch(), "nope")), { dirs: [], files: [] });
});

test("only plain paths inside content/ resolve; writes must be TOML", () => {
  const root = scratch();
  const ok = content.resolveInside(root, "a/b.png.toml", { toml: true });
  assert.strictEqual(ok, path.join(root, "a", "b.png.toml"));
  for (const bad of ["../x.toml", "a/../../x.toml", "/etc/x.toml", "C:/x.toml", "a\\b.toml", "", ".hidden.toml", "a//b.toml", 3]) {
    assert.strictEqual(content.resolveInside(root, bad, { toml: true }), null, String(bad));
  }
  assert.strictEqual(content.resolveInside(root, "a.png", { toml: true }), null);
  assert.ok(content.resolveInside(root, "a.png"));
});

test("previews are base64, with errors instead of throwing", () => {
  const root = scratch();
  write(root, { "a.png": "hello" });
  const ok = content.readPreview(root, "a.png");
  assert.strictEqual(Buffer.from(ok.data, "base64").toString(), "hello");
  assert.ok(ok.mtime > 0);
  assert.ok(content.readPreview(root, "missing.png").error);
  assert.ok(content.readPreview(root, "../a.png").error);
});

test("thumbnails come from the built folder, their index as the browser takes it", () => {
  const root = scratch();
  const out = scratch();
  write(root, { "a.png": "source" });
  assert.deepStrictEqual(content.readThumbnails(out), { type: "thumbnails", items: {} }, "none drawn yet");
  write(out, {
    "@thumbnails/index.json": JSON.stringify({
      version: 1,
      items: { "a.png": { key: "k", file: "f.png", kind: "picture" }, "bad": { file: 3 } },
    }),
    "@thumbnails/f.png": "small",
  });
  assert.deepStrictEqual(content.readThumbnails(out).items, { "a.png": { file: "f.png", kind: "picture" } });
  assert.deepStrictEqual([content.thumbnailDrawnFrom(out, "k"), content.thumbnailDrawnFrom(out, "@textures/1"), content.thumbnailDrawnFrom(root, "k")], ["f.png", null, null]);
  assert.strictEqual(Buffer.from(content.readAsset(root, out, "@thumbnails/f.png").data, "base64").toString(), "small");
  assert.strictEqual(Buffer.from(content.readAsset(root, out, "a.png").data, "base64").toString(), "source");
});

test("a scene the project's app drew has its thumbnail from the game's index", () => {
  const root = scratch();
  const out = scratch();
  write(out, {
    "@thumbnails/index.json": JSON.stringify({
      version: 5,
      items: {
        "a.png": { key: "k", file: "f.png", kind: "picture" },
        "scenes/level.scene.toml": { key: "okami", file: "o.png", kind: "scene" },
        "prefabs/door.prefab.toml": { key: "okami", file: "d.png", kind: "scene" },
      },
    }),
    "@thumbnails/game/index.json": JSON.stringify({
      version: 5,
      items: { "scenes/level.scene.toml": { key: "game", file: "g.png", kind: "scene" } },
    }),
    "@thumbnails/game/g.png": "with brushes",
  });
  assert.deepStrictEqual(content.readThumbnails(out).items, {
    "a.png": { file: "f.png", kind: "picture" },
    "scenes/level.scene.toml": { file: "game/g.png", kind: "scene" },
    "prefabs/door.prefab.toml": { file: "d.png", kind: "scene" },
  });
  assert.strictEqual(Buffer.from(content.readAsset(root, out, "@thumbnails/game/g.png").data, "base64").toString(), "with brushes");
  // Stale apart: the game's index is older than the build.
  write(out, { [content.MANIFEST]: "" });
  const old = new Date(Date.now() - 60_000);
  fs.utimesSync(path.join(out, "@thumbnails", "game", "index.json"), old, old);
  assert.strictEqual(content.gameThumbnailsStale(out), true);
});

test("thumbnails are drawn when the content is built and they're missing or older than the build", () => {
  const out = scratch();
  assert.strictEqual(content.thumbnailsStale(out), false, "not built: nothing to draw");
  write(out, { [content.MANIFEST]: "" });
  assert.strictEqual(content.thumbnailsStale(out), true, "built, none drawn");
  write(out, { "@thumbnails/index.json": "{}" });
  const old = new Date(Date.now() - 60_000);
  fs.utimesSync(path.join(out, "@thumbnails", "index.json"), old, old);
  assert.strictEqual(content.thumbnailsStale(out), true, "built again since");
  fs.utimesSync(path.join(out, content.MANIFEST), old, old);
  const now = new Date();
  fs.utimesSync(path.join(out, "@thumbnails", "index.json"), now, now);
  assert.strictEqual(content.thumbnailsStale(out), false, "drawn since the build");
  assert.deepStrictEqual(content.thumbnailsArgs("content").slice(-7), ["-p", "okami-preview", "--bin", "okami-thumbnails", "--", "content", "target/content"]);
  assert.deepStrictEqual(content.thumbnailsArgs("crates/app/content").slice(-2), ["crates/app/content", "target/crates/app/content"]);
});

test("describe runs the builder through the project's .okami link", () => {
  const args = content.describeArgs();
  assert.deepStrictEqual(args.slice(-2), ["--", "--describe"]);
  assert.ok(args.includes(".okami/Cargo.toml"));
});

test("a material is inspected by its path in the content folder", () => {
  const args = content.inspectArgs("scenes/main.gen.toml#lit.material", "/p/content", "/p/target/content");
  assert.deepStrictEqual(args.slice(-5), ["--", "--inspect", "scenes/main.gen.toml#lit.material", "/p/content", "/p/target/content"]);
  assert.ok(args.includes(".okami/Cargo.toml"));
});

test("the builder's last line is its answer", async () => {
  // A stand-in for cargo: prints a line of noise, then the JSON.
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "okami-builder-"));
  const fake = path.join(dir, "cargo");
  fs.writeFileSync(fake, '#!/bin/sh\necho "   Compiling something"\necho \'{"path":"m.gen.toml","errors":[]}\'\n', { mode: 0o755 });
  const inspection = await content.inspectMaterial(dir, "m.gen.toml", dir, dir, fake);
  assert.strictEqual(inspection.path, "m.gen.toml");
  const failing = path.join(dir, "failing");
  fs.writeFileSync(failing, "#!/bin/sh\necho 'error: no such package' >&2\nexit 101\n", { mode: 0o755 });
  await assert.rejects(content.inspectMaterial(dir, "m.gen.toml", dir, dir, failing), /no such package/);
});

test("unique names put the number before the extension", () => {
  const taken = new Set(["logo.png", "logo (2).png", "icons"]);
  const isTaken = (n) => taken.has(n);
  assert.strictEqual(content.uniqueName("logo.png", isTaken), "logo (3).png");
  assert.strictEqual(content.uniqueName("icons", isTaken), "icons (2)");
  assert.strictEqual(content.uniqueName("new.png", isTaken), "new.png");
  assert.strictEqual(content.uniqueName(".hidden", isTaken), ".hidden");
});

test("stash names are plain words", () => {
  assert.ok(content.validStash("s12"));
  for (const bad of ["", "../x", "a/b", 3, null, "x".repeat(65)]) assert.ok(!content.validStash(bad), String(bad));
});

/** A content folder, a stash folder, and a fake trash that records and removes. */
function opsFixture() {
  const root = scratch();
  const stash = scratch();
  /** @type {string[]} */
  const trashed = [];
  const ops = content.fileOps(root, stash, async (p) => {
    trashed.push(path.relative(root, p));
    await fs.promises.rm(p, { recursive: true });
  });
  return { root, ops, trashed };
}

test("delete goes to the trash, and undo brings it back from the stash", async () => {
  const { root, ops, trashed } = opsFixture();
  write(root, { "ui/a.png": "png", "ui/a.png.toml": "mips = false\n" });
  await ops.trash(["ui/a.png", "ui/a.png.toml"], "s1");
  assert.deepStrictEqual(trashed, [path.join("ui", "a.png"), path.join("ui", "a.png.toml")]);
  assert.ok(!fs.existsSync(path.join(root, "ui", "a.png")));
  await ops.restore(["ui/a.png", "ui/a.png.toml"], "s1");
  assert.strictEqual(fs.readFileSync(path.join(root, "ui", "a.png.toml"), "utf8"), "mips = false\n");
  // Redo, undo again: the stash still has it.
  await ops.trash(["ui/a.png"], "s1");
  await ops.restore(["ui/a.png"], "s1");
  assert.ok(fs.existsSync(path.join(root, "ui", "a.png")));
  // Restoring over something new refuses.
  await assert.rejects(ops.restore(["ui/a.png"], "s1"), /something else is there/);
  await assert.rejects(ops.trash(["../x"], "s1"), /not a path/);
  await assert.rejects(ops.trash(["ui"], "../evil"), /bad stash/);
});

test("undoing a new folder moves it into the stash, not the trash", async () => {
  const { root, ops, trashed } = opsFixture();
  write(root, { "new/inside.png": "png" });
  await ops.stash(["new"], "s2");
  assert.ok(!fs.existsSync(path.join(root, "new")));
  assert.deepStrictEqual(trashed, []);
  await ops.restore(["new"], "s2");
  assert.ok(fs.existsSync(path.join(root, "new", "inside.png")));
});

test("renames in order, refuses to overwrite, allows a change of case", async () => {
  const { root, ops } = opsFixture();
  write(root, { "a.png": "1", "a.png.toml": "x = 1\n", "b.png": "2" });
  await ops.rename([["a.png", "c.png"], ["a.png.toml", "c.png.toml"]]);
  assert.ok(fs.existsSync(path.join(root, "c.png.toml")));
  await assert.rejects(ops.rename([["c.png", "b.png"]]), /exists/);
  await ops.rename([["c.png", "C.png"]]);
  assert.ok(fs.readdirSync(root).includes("C.png"));
  await assert.rejects(ops.rename([["C.png", "../C.png"]]), /not a path/);
});

test("moving: settings files along, nothing overwritten, no folder into itself", async () => {
  const { root } = opsFixture();
  write(root, { "a.png": "a", "a.png.toml": "mips = false\n", "ui.toml": "x = 1\n", "ui/b.png": "b", "ui/icons/c.png": "c", "old/a.png": "old" });
  const file = (/** @type {string} */ rel) => ({ rel, file: true });
  const folder = (/** @type {string} */ rel) => ({ rel, file: false });
  assert.deepStrictEqual(content.movePairs(root, [file("a.png"), file("ui/b.png")], "ui"), [["a.png", "ui/a.png"], ["a.png.toml", "ui/a.png.toml"]], "b is there already");
  assert.deepStrictEqual(content.movePairs(root, [file("ui/b.png")], ""), [["ui/b.png", "b.png"]], "to the top");
  // What's in a folder goes with it; `ui.toml` isn't the folder's.
  assert.deepStrictEqual(content.movePairs(root, [file("ui/icons/c.png"), folder("ui"), file("ui/b.png")], "old"), [["ui", "old/ui"]]);
  assert.throws(() => content.movePairs(root, [file("a.png")], "old"), /old already has a\.png/);
  assert.throws(() => content.movePairs(root, [file("a.png"), file("old/a.png")], "ui"), /already has a\.png/, "two of a name");
  assert.throws(() => content.movePairs(root, [folder("ui")], "ui/icons"), /into itself/);
  assert.throws(() => content.movePairs(root, [folder("ui")], "ui"), /into itself/);
});

test("drops are copied in, with free names", async () => {
  const { root, ops } = opsFixture();
  write(root, { "ui/logo.png": "old" });
  const outside = scratch();
  write(outside, { "logo.png": "new", "pack/a.png": "a", "pack/sub/b.png": "b" });
  const created = await ops.importPaths("ui", [path.join(outside, "logo.png"), path.join(outside, "pack")]);
  assert.deepStrictEqual(created, ["ui/logo (2).png", "ui/pack"]);
  assert.strictEqual(fs.readFileSync(path.join(root, "ui", "logo (2).png"), "utf8"), "new");
  assert.ok(fs.existsSync(path.join(root, "ui", "pack", "sub", "b.png")));
  await assert.rejects(ops.importPaths("ui/pack", [path.join(root, "ui")]), /into itself/);

  // From the OS: the page reads the files and sends them.
  const data = Buffer.from("png").toString("base64");
  const files = [
    { path: "pack", dir: true },
    { path: "pack/c.png", data },
    { path: "pack/.DS_Store", data },
    { path: "pack/empty", dir: true },
    { path: "d.png", data },
  ];
  assert.deepStrictEqual(await ops.importFiles("ui", files), ["ui/pack (2)", "ui/d.png"]);
  assert.ok(fs.existsSync(path.join(root, "ui", "pack (2)", "c.png")));
  assert.ok(fs.existsSync(path.join(root, "ui", "pack (2)", "empty")));
  assert.ok(!fs.existsSync(path.join(root, "ui", "pack (2)", ".DS_Store")));
  assert.deepStrictEqual(await ops.importFiles("", [{ path: "top.png", data }]), ["top.png"]);
  await assert.rejects(ops.importFiles("../x", files), /not a path/);
});

test("folder names follow the browser's rules", () => {
  const dir = scratch();
  write(dir, { "icons/a.png": "x" });
  assert.strictEqual(content.nameProblem(dir, " sprites "), null);
  for (const bad of ["", " ", ".git", "a/b", "a\\b", "what?", "con:", "trailing.", "ICONS"]) {
    assert.ok(content.nameProblem(dir, bad), JSON.stringify(bad));
  }
  assert.strictEqual(content.nameProblem(dir, "Icons", "icons"), null, "a change of case");
});

test("subfolders: sorted, hidden left out", () => {
  const dir = scratch();
  for (const d of ["b", "a", ".git"]) fs.mkdirSync(path.join(dir, d));
  write(dir, { "file.png": "x" });
  assert.deepStrictEqual(content.subfolders(dir), ["a", "b"]);
  assert.deepStrictEqual(content.subfolders(path.join(dir, "nope")), []);
});

test("content files: sorted, settings, notes and hidden files left out", () => {
  const dir = scratch();
  write(dir, { "b.png": "x", "a.ttf": "x", "b.png.toml": "x", "textures.toml": "x", "README.md": "x", ".DS_Store": "x" });
  fs.mkdirSync(path.join(dir, "sub"));
  assert.deepStrictEqual(content.contentFiles(dir), ["a.ttf", "b.png"]);
});

test("content files written in TOML are content, not settings", () => {
  const dir = scratch();
  write(dir, {
    "main.gen.toml": "x",
    "lambert.function.toml": "x",
    "main.gen.toml.toml": "x", // the file's own settings
    "materials.toml": "x",
  });
  assert.deepStrictEqual(content.contentFiles(dir), ["lambert.function.toml", "main.gen.toml"]);
});

test("content views show names without extensions, and okami files their icons", () => {
  assert.strictEqual(content.displayName("maze.scene.toml"), "maze");
  assert.strictEqual(content.displayName("wall.png"), "wall");
  assert.strictEqual(content.displayName("README"), "README");
  assert.strictEqual(content.displayName(".hidden"), ".hidden");
  assert.strictEqual(content.displayName("player.mesh.toml"), "player");
  assert.strictEqual(content.fileIcon("platformer.gen.toml"), "generator");
  assert.strictEqual(content.fileIcon("stripes.rs"), "function");
  assert.strictEqual(content.fileIcon("player.material.toml"), "material-ball");
  assert.strictEqual(content.fileIcon("embers.particles.toml"), "particles");
  for (const kind of ["mesh", "texture", "brushes"]) {
    assert.strictEqual(content.fileIcon(`player.${kind}.toml`), kind);
  }
  assert.strictEqual(content.fileIcon("mesh.toml"), undefined, "a folder's settings, if anything");
  // Every icon there is, and VS Code's own file lists show the same ones.
  const { languages } = require("../package.json").contributes;
  for (const [pattern, icon] of languages.map((l) => [l.filenamePatterns[0], l.icon.light])) {
    assert.strictEqual(icon, `./media/icons/${content.fileIcon(pattern.replace("*", "a"))}.svg`);
    assert.ok(fs.existsSync(path.join(__dirname, "..", icon)), icon);
  }
  assert.strictEqual(content.fileIcon("coin.prefab.toml"), "prefab");
  assert.strictEqual(content.fileIcon("a.SCENE.toml"), "scene");
  assert.strictEqual(content.fileIcon("lambert.function.toml"), "function");
  assert.strictEqual(content.fileIcon("wall.png"), undefined);
});
