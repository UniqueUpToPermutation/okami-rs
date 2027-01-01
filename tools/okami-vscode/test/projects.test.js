// @ts-check
// `npm test`. The create test runs cargo (compiling okami's project tool
// on first use) and clones okami from GitHub, so it only runs with
// OKAMI_TEST_CREATE=1.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const projects = require("../projects");
const content = require("../content");

function scratch() {
  return fs.mkdtempSync(path.join(os.tmpdir(), "okami-projects-test-"));
}

function fakeProject(dir, name, modules) {
  fs.mkdirSync(path.join(dir, "config"), { recursive: true });
  fs.writeFileSync(path.join(dir, "okami.toml"), `# a comment\n[project]\nname = "${name}"\n`);
  fs.writeFileSync(
    path.join(dir, "config", "engine.toml"),
    `[engine]\nmodules = [${modules.map((m) => `"${m}"`).join(", ")}]\n`,
  );
}

test("lists projects in the folder and recents elsewhere", () => {
  const root = scratch();
  const folder = path.join(root, "projects");
  fakeProject(path.join(folder, "b"), "Beta", ["audio"]);
  fakeProject(path.join(folder, "a"), "Alpha", ["audio", "pulse"]);
  fs.mkdirSync(path.join(folder, "not-a-project"));
  fakeProject(path.join(root, "elsewhere"), "Elsewhere", []);
  const gone = path.join(root, "deleted");

  const list = projects.listProjects(folder, [path.join(root, "elsewhere"), gone, path.join(folder, "a")]);
  assert.deepStrictEqual(
    list.map((p) => [p.name, p.exists, p.modules]),
    [
      ["Alpha", true, ["audio", "pulse"]],
      ["Beta", true, ["audio"]],
      ["deleted", false, []],
      ["Elsewhere", true, []],
    ],
  );
  // A missing projects folder is just empty.
  assert.deepStrictEqual(projects.listProjects(path.join(root, "nope"), []), []);
  fs.rmSync(root, { recursive: true });
});

test("the default projects folder is under source/repos when that exists", () => {
  const home = scratch();
  assert.strictEqual(projects.defaultProjectsFolder(home), path.join(home, "okami-projects"));
  fs.mkdirSync(path.join(home, "source", "repos"), { recursive: true });
  assert.strictEqual(projects.defaultProjectsFolder(home), path.join(home, "source", "repos", "okami-projects"));
  fs.rmSync(home, { recursive: true });
});

test("folders differing only in case are one on Windows", () => {
  assert.strictEqual(projects.pathKey("c:\\Users\\me\\p", "win32"), projects.pathKey("C:\\Users\\me\\p\\", "win32"));
  assert.notStrictEqual(projects.pathKey("/home/me/P", "linux"), projects.pathKey("/home/me/p", "linux"));
});

test("a recent that differs from the folder's listing only in drive case is listed once", { skip: process.platform !== "win32" }, () => {
  const root = scratch();
  const folder = path.join(root, "projects");
  const dir = path.join(folder, "a");
  fakeProject(dir, "Alpha", []);
  // VS Code's workspace folders look like this: a lowercase drive letter.
  const fromVsCode = dir[0].toLowerCase() + dir.slice(1);
  const upper = dir[0].toUpperCase() + dir.slice(1);
  assert.deepStrictEqual(
    projects.listProjects(upper.slice(0, -2), [fromVsCode]).map((p) => p.name),
    ["Alpha"],
  );
  fs.rmSync(root, { recursive: true });
});

test("content is built through the .okami link, by a relative path", () => {
  const command = projects.buildContentCommand();
  assert.match(command, /--manifest-path \.okami\/Cargo\.toml/);
  assert.match(command, /-p okami-content --bin okami-content-builder$/);
  // A crate's content builds into the same place under target/.
  assert.match(
    projects.buildContentCommand("crates/app/content"),
    /okami-content-builder -- "crates\/app\/content" "target\/crates\/app\/content"$/,
  );
});

test("the okami source folder is its own okami: its content builds with its own Cargo.toml", () => {
  const okami = scratch();
  fs.mkdirSync(path.join(okami, "crates", "okami-engine"), { recursive: true });
  fs.writeFileSync(path.join(okami, "crates", "okami-engine", "Cargo.toml"), "");
  fs.mkdirSync(path.join(okami, "crates", "okami-asset", "content", "functions"), { recursive: true });
  fs.writeFileSync(path.join(okami, "crates", "okami-asset", "Cargo.toml"), "");
  assert.strictEqual(projects.okamiSourceOf(okami), okami);
  assert.strictEqual(projects.describe(okami).name, "okami");
  assert.strictEqual(projects.cargoManifest(okami), "Cargo.toml");
  assert.strictEqual(projects.cargoManifest(scratch()), ".okami/Cargo.toml");
  assert.deepStrictEqual(projects.contentFolders(okami), ["crates/okami-asset/content"]);
  assert.match(
    projects.buildContentCommand("crates/okami-asset/content", okami),
    /--manifest-path Cargo\.toml .* -- "crates\/okami-asset\/content" "target\/crates\/okami-asset\/content"$/,
  );
  assert.strictEqual(
    projects.outputFolder(okami, "crates/okami-asset/content"),
    path.join(okami, "target", "crates", "okami-asset", "content"),
  );
  assert.strictEqual(projects.outputFolder(okami, "content"), path.join(okami, "target", "content"));
  // A project of its own inside it (an example): built where its app builds it.
  const example = path.join(okami, "crates", "okami-examples", "projects", "lights");
  fs.mkdirSync(path.join(example, "content"), { recursive: true });
  fakeProject(example, "lights", []);
  const rel = "crates/okami-examples/projects/lights/content";
  assert.strictEqual(projects.outputRel(okami, rel), "crates/okami-examples/projects/lights/target/content");
  assert.strictEqual(projects.outputFolder(okami, rel), path.join(example, "target", "content"));
  assert.match(projects.buildContentCommand(rel, okami), /-- "crates\/okami-examples\/projects\/lights\/content" "crates\/okami-examples\/projects\/lights\/target\/content"$/);
  assert.deepStrictEqual(content.thumbnailsArgs(rel, okami).slice(-2), [rel, "crates/okami-examples/projects/lights/target/content"]);
});

test("a file is located in its project's innermost content folder", () => {
  const okami = scratch();
  fs.mkdirSync(path.join(okami, "crates", "okami-engine"), { recursive: true });
  fs.writeFileSync(path.join(okami, "crates", "okami-engine", "Cargo.toml"), "");
  const asset = path.join(okami, "crates", "okami-asset");
  fs.mkdirSync(path.join(asset, "content", "functions"), { recursive: true });
  fs.writeFileSync(path.join(asset, "Cargo.toml"), "");
  const example = path.join(okami, "crates", "okami-examples", "projects", "lights");
  fs.mkdirSync(path.join(example, "content", "materials"), { recursive: true });
  fs.writeFileSync(path.join(okami, "crates", "okami-examples", "Cargo.toml"), "");
  fakeProject(example, "lights", []);

  assert.deepStrictEqual(projects.locateContent(path.join(asset, "content", "functions", "rim.function.toml")), {
    dir: okami,
    rel: "crates/okami-asset/content",
    file: "functions/rim.function.toml",
  });
  // The example project is the nearer project, with its own content/.
  assert.deepStrictEqual(projects.locateContent(path.join(example, "content", "scenes", "main.gen.toml")), {
    dir: example,
    rel: "content",
    file: "scenes/main.gen.toml",
  });
  assert.strictEqual(projects.locateContent(path.join(asset, "src", "lib.rs")), null);
  // It uses the okami around it, without a link.
  assert.strictEqual(projects.okamiSourceOf(example), okami);
  assert.strictEqual(projects.cargoManifest(example), "../../../../Cargo.toml");
});

test("finds the project's content folder and those inside crates", () => {
  const dir = scratch();
  for (const d of [
    "content/ui",
    "crates/app/content/sub/content", // inside a content folder: not separate
    "crates/app/assets/content",
    "crates/app/target/content", // build output: skipped
    "crates/app/.hidden/content",
    "crates/plugins/fx/content", // a crate in a subfolder of crates/
    "crates/notacrate/content", // no Cargo.toml
    "src/content", // not in a crate
  ]) {
    fs.mkdirSync(path.join(dir, ...d.split("/")), { recursive: true });
  }
  fs.writeFileSync(path.join(dir, "crates", "app", "Cargo.toml"), "");
  fs.writeFileSync(path.join(dir, "crates", "plugins", "fx", "Cargo.toml"), "");
  assert.deepStrictEqual(projects.contentFolders(dir), [
    "content",
    "crates/app/assets/content",
    "crates/app/content",
    "crates/plugins/fx/content",
  ]);
  assert.deepStrictEqual(projects.contentFolders(path.join(dir, "nope")), []);
});

test("names and folders", () => {
  assert.strictEqual(projects.slug("My Show!"), "my-show");
  assert.strictEqual(projects.slug("  "), "okami-project");
  assert.strictEqual(projects.resolveFolder(""), projects.defaultProjectsFolder());
  assert.strictEqual(projects.resolveFolder("~/x"), path.join(os.homedir(), "x"));
  assert.strictEqual(projects.resolveFolder("/abs"), "/abs");
});

const source = path.resolve(__dirname, "..", "..", "..");

test("a project's okami: its submodule, checked out or not, or missing", () => {
  const root = scratch();
  const dir = path.join(root, "show");
  fakeProject(dir, "Show", []);
  // No submodule: missing (fixed by adding one).
  assert.strictEqual(projects.okamiState(dir), "missing");
  assert.strictEqual(projects.okamiSourceOf(dir), null);
  assert.strictEqual(projects.fetchOkamiCommand("missing"), `git submodule add ${projects.OKAMI_REPOSITORY} .okami`);
  // Recorded but not fetched (a clone without --recurse-submodules): an
  // empty .okami, as git leaves it.
  fs.writeFileSync(path.join(dir, ".gitmodules"), '[submodule ".okami"]\n\tpath = .okami\n\turl = x\n');
  fs.mkdirSync(path.join(dir, ".okami"));
  assert.strictEqual(projects.okamiState(dir), "notCheckedOut");
  assert.strictEqual(projects.fetchOkamiCommand("notCheckedOut"), "git submodule update --init");
  // Checked out: okami's source is there.
  fs.mkdirSync(path.join(dir, ".okami", "crates", "okami-engine"), { recursive: true });
  fs.writeFileSync(path.join(dir, ".okami", "crates", "okami-engine", "Cargo.toml"), "");
  assert.strictEqual(projects.okamiState(dir), "ready");
  assert.strictEqual(projects.okamiSourceOf(dir), path.join(dir, ".okami"));
  assert.strictEqual(projects.describe(dir).okami, "ready");
  assert.strictEqual(projects.cargoManifest(dir), ".okami/Cargo.toml");
  // An old project's .okami link to a checkout isn't a submodule: missing.
  fs.rmSync(path.join(dir, ".okami"), { recursive: true });
  fs.symlinkSync(source, path.join(dir, ".okami"), "junction");
  assert.ok(projects.isLink(path.join(dir, ".okami")));
  assert.strictEqual(projects.okamiState(dir), "missing");
  // Removing the project removes the link, not okami.
  fs.rmSync(root, { recursive: true });
  assert.ok(projects.isOkamiSource(source));
});

test("creates a project with okami's tool", { skip: process.env.OKAMI_TEST_CREATE !== "1" }, async () => {
  assert.ok(projects.isOkamiSource(source), `${source} should be the okami repository`);
  const root = scratch();
  const dir = path.join(root, "new-show");
  await projects.createProject({ source, dir, name: "New Show" });
  assert.ok(projects.isProject(dir));
  const described = projects.describe(dir);
  assert.strictEqual(described.name, "New Show");
  assert.deepStrictEqual(described.modules, ["winit", "content", "render", "audio", "sim"]);
  // okami is its submodule (cloned from GitHub); no file in it names this
  // machine's folders.
  assert.strictEqual(described.okami, "ready");
  assert.strictEqual(projects.okamiSourceOf(dir), path.join(dir, projects.OKAMI_FOLDER));
  const walk = (d) =>
    fs.readdirSync(d, { withFileTypes: true }).flatMap((e) =>
      e.name === projects.OKAMI_FOLDER || e.name === ".git" ? [] : e.isDirectory() ? walk(path.join(d, e.name)) : [path.join(d, e.name)],
    );
  for (const file of walk(dir)) {
    const text = fs.readFileSync(file, "utf8");
    assert.ok(!text.includes(fs.realpathSync(source)), `${file} names the okami folder`);
    assert.ok(!text.includes(os.homedir()), `${file} names the home folder`);
  }
  // Not over an existing one: the tool's error comes through.
  await assert.rejects(projects.createProject({ source, dir, name: "Again" }), /isn't empty/);
  fs.rmSync(root, { recursive: true });
});

test("refuses a folder that isn't okami", async () => {
  await assert.rejects(projects.createProject({ source: os.tmpdir(), dir: "x", name: "x" }), /isn't the okami source/);
});

test("any module that described its settings, or has a file of them, has a page", () => {
  const said = [
    { kind: "pulse", file: "config/pulse.toml", title: "Heartbeat", icon: "pulse", about: "How fast" },
    { kind: "gone", file: "config/gone.toml", title: "Gone", icon: "x", about: "" },
  ];
  const pages = projects.settingsPages(["render", "pulse", "clock", "sim"], said, (kind) => kind === "clock");
  assert.deepStrictEqual(pages.map((page) => [page.file, page.title, page.icon]), [
    ["config/engine.toml", "Project Settings", "settings-gear"],
    ["config/render.toml", "Renderer Settings", "device-camera"],
    ["config/pulse.toml", "Heartbeat", "pulse"],
    ["config/clock.toml", "Clock Settings", "settings"],
  ]);
});

test("a module's profiles are the files in its folder of them", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "okami-profiles-"));
  try {
    assert.deepStrictEqual(projects.profilesOf(dir, "render"), []);
    const folder = path.join(dir, ...projects.profilesFolder("render").split("/"));
    fs.mkdirSync(path.join(folder, "folder.toml"), { recursive: true });
    for (const name of ["outdoors.toml", "low.toml", "notes.txt"]) fs.writeFileSync(path.join(folder, name), "");
    assert.deepStrictEqual(projects.profilesOf(dir, "render"), ["low", "outdoors"]);
    assert.ok(projects.hasConfig(dir, "render") && !projects.hasConfig(dir, "audio"));
    assert.deepStrictEqual(projects.configAt(path.join(folder, "low.toml")), { dir, file: "config/profiles/render/low.toml", kind: "render", profile: "low" });
    assert.deepStrictEqual(projects.configAt(path.join(dir, "config", "audio.toml")), { dir, file: "config/audio.toml", kind: "audio", profile: null });
    assert.strictEqual(projects.configAt(path.join(dir, "content", "a.toml")), null);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
  assert.strictEqual(projects.profileNameProblem(" cave-2 ", ["low"]), null);
  for (const name of ["", "a b", "../x", "a.b", "LOW"]) assert.ok(projects.profileNameProblem(name, ["low"]), name);
});

test("the profile a project starts with is in its engine.toml", () => {
  const text = `[engine]\nmodules = ["render"]\n\n[profiles] # at start\n# audio = "x"\nrender = "low" # slow machines\n\n[modules.sim]\naudio = "no"\n`;
  assert.strictEqual(projects.startProfile(text, "render"), "low");
  assert.strictEqual(projects.startProfile(text, "audio"), null);
  assert.strictEqual(projects.startProfile("", "render"), null);
});

test("a project has the settings of the modules it has", () => {
  const pages = (text) => projects.settingsPages(projects.moduleKinds(text)).map((page) => page.title);
  assert.deepStrictEqual(pages(`[engine]\nmodules = ["winit", "content", "render", "audio", "sim"]\n`), ["Project Settings", "Renderer Settings", "Audio Settings"]);
  assert.deepStrictEqual(pages(`[engine]\nmodules = ["content", "sim"]\n`), ["Project Settings"]);
  // By its kind, whatever it's called; one commented out isn't there.
  const named = `[engine]\nmodules = [\n  "view",\n  # "audio",\n  "sim",\n]\n\n[modules.sim]\nkind = "sim"\n\n[modules.view]\n# drawn\nkind = "render"\n`;
  assert.deepStrictEqual(projects.moduleKinds(named), ["render", "sim"]);
  assert.deepStrictEqual(pages(named), ["Project Settings", "Renderer Settings"]);
  assert.deepStrictEqual(pages(""), ["Project Settings"]);
});
