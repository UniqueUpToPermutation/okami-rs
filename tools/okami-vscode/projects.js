// @ts-check
// okami projects on disk: finding them, describing them, creating them.
// No `vscode` import, so it's testable with plain Node (`npm test`).
//
// A project is a folder with an `okami.toml` (layout: crates/okami-engine/
// src/project.rs) and okami as the git submodule `.okami` (docs/design/
// projects.md). Creating one runs okami's own tool (`okami-project new`, in
// crates/okami-engine) so the template lives in one place, in Rust.
"use strict";

const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawn } = require("child_process");

const MANIFEST = "okami.toml";
const ENGINE_CONFIG = path.join("config", "engine.toml");

/**
 * The files of a project's settings (relative to it, with `/`), each a page
 * in Properties and an item in the Projects view. With a `kind`, the
 * settings are a module's: a project without a module of that kind hasn't
 * them (the engine's SETTINGS_FILES).
 * @typedef {{ file: string, kind: string | null, title: string, icon: string, about: string }} SettingsPage
 * @type {SettingsPage[]}
 */
const SETTINGS_PAGES = [
  { file: "config/engine.toml", kind: null, title: "Project Settings", icon: "settings-gear", about: "The default scene, multiplayer and collision layers" },
  { file: "config/render.toml", kind: "render", title: "Renderer Settings", icon: "device-camera", about: "Shadows and render layers" },
  { file: "config/audio.toml", kind: "audio", title: "Audio Settings", icon: "unmute", about: "The output device, and buses with their filters" },
];

/** The settings pages a project with modules of these `kinds` has. @param {string[]} kinds */
const settingsPages = (kinds) => SETTINGS_PAGES.filter((page) => page.kind === null || kinds.includes(page.kind));

/**
 * The kinds of the modules `config/engine.toml`'s `text` lists: a module's
 * name, unless its table says `kind = "..."`. Read loosely, as `describe`.
 * @param {string} text
 */
function moduleKinds(text) {
  return moduleNames(text).map((name) => {
    const at = text.split(/^[ \t]*(?=\[)/m).find((table) => table.startsWith(`[modules.${name}]`));
    const kind = at && /^\s*kind\s*=\s*"([^"]*)"/m.exec(at);
    return kind ? kind[1] : name;
  });
}

/** The modules `config/engine.toml`'s `text` lists. @param {string} text */
function moduleNames(text) {
  const list = /^\s*modules\s*=\s*\[([^\]]*)\]/m.exec(text);
  return list ? [...list[1].replace(/#.*$/gm, "").matchAll(/"([^"]*)"/g)].map((m) => m[1]) : [];
}

/**
 * The default place for projects: ~/source/repos/okami-projects when
 * ~/source/repos exists (Visual Studio's repos folder), else ~/okami-projects.
 */
function defaultProjectsFolder(home = os.homedir()) {
  const repos = path.join(home, "source", "repos");
  try {
    if (fs.statSync(repos).isDirectory()) return path.join(repos, "okami-projects");
  } catch {}
  return path.join(home, "okami-projects");
}

/** `~/x` → home + x; empty → the default folder. */
function resolveFolder(folder) {
  if (!folder || !folder.trim()) return defaultProjectsFolder();
  const f = folder.trim();
  return f === "~" || f.startsWith("~/") || f.startsWith("~\\") ? path.join(os.homedir(), f.slice(1)) : f;
}

/**
 * A key for comparing folders: resolved, and on Windows case-folded, since
 * its paths are case-insensitive and VS Code hands out `c:\…` where Node
 * (os.homedir, dialogs) gives `C:\…`.
 * @param {string} dir
 */
function pathKey(dir, platform = process.platform) {
  const resolved = (platform === "win32" ? path.win32 : path).resolve(dir);
  return platform === "win32" ? resolved.toLowerCase() : resolved;
}

function isProject(dir) {
  try {
    return fs.statSync(path.join(dir, MANIFEST)).isFile();
  } catch {
    return false;
  }
}

/**
 * What the page shows about a project. Display only: the files are read
 * loosely (a TOML parser isn't worth a dependency here); the engine is
 * what checks them properly.
 * @param {string} dir
 */
function describe(dir) {
  const read = (file) => {
    try {
      return fs.readFileSync(path.join(dir, file), "utf8");
    } catch {
      return null;
    }
  };
  const manifest = read(MANIFEST);
  const engine = read(ENGINE_CONFIG) || "";
  const name = manifest && /^\s*name\s*=\s*"([^"]*)"/m.exec(manifest);
  let modified = 0;
  try {
    modified = fs.statSync(path.join(dir, MANIFEST)).mtimeMs;
  } catch {}
  return {
    path: dir,
    name: name ? name[1] : isOkamiSource(dir) ? "okami" : path.basename(dir),
    modules: moduleNames(engine),
    kinds: moduleKinds(engine),
    exists: manifest !== null,
    /** Its okami (`okamiState`): "ready", "notCheckedOut" or "missing". */
    okami: manifest === null ? "missing" : okamiState(dir),
    modified,
  };
}

/**
 * Projects directly inside `folder`, plus `recents` (paths) elsewhere.
 * Missing recents are listed with `exists: false` so they can be removed.
 * @param {string} folder @param {string[]} recents
 */
function listProjects(folder, recents = []) {
  const found = new Map();
  let entries = [];
  try {
    entries = fs.readdirSync(folder, { withFileTypes: true });
  } catch {}
  for (const entry of entries) {
    const dir = path.join(folder, entry.name);
    if (entry.isDirectory() && isProject(dir)) found.set(pathKey(dir), describe(dir));
  }
  for (const recent of recents) {
    const key = pathKey(recent);
    if (!found.has(key)) found.set(key, describe(recent));
  }
  return [...found.values()].sort((a, b) => a.name.localeCompare(b.name));
}

/** A folder name from a project name: "My Show!" → "my-show". */
function slug(name) {
  return (
    name
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "") || "okami-project"
  );
}

/** Whether `dir` is the okami source folder (it has the engine crate). */
function isOkamiSource(dir) {
  try {
    return fs.statSync(path.join(dir, "crates", "okami-engine", "Cargo.toml")).isFile();
  } catch {
    return false;
  }
}

/**
 * Create a project by running `okami-project new` from an okami source
 * folder (any checkout: the tool clones okami's repository into the new
 * project). Resolves when done; rejects with the tool's error output.
 * `onOutput` gets cargo's and git's progress (first use compiles the tool).
 * @param {{source: string, dir: string, name: string, cargo?: string, onOutput?: (text: string) => void}} o
 */
function createProject({ source, dir, name, cargo = "cargo", onOutput = () => {} }) {
  return new Promise((resolve, reject) => {
    if (!isOkamiSource(source)) {
      reject(new Error(`${source} isn't the okami source folder (no crates/okami-engine)`));
      return;
    }
    const args = ["run", "-q", "-p", "okami-engine", "--bin", "okami-project", "--", "new", dir, "--name", name];
    const child = spawn(cargo, args, { cwd: source, shell: false });
    let errors = "";
    child.stdout.on("data", (d) => onOutput(String(d)));
    child.stderr.on("data", (d) => {
      errors += d;
      onOutput(String(d));
    });
    child.on("error", (err) => reject(new Error(`couldn't run cargo: ${err.message}`)));
    child.on("close", (code) => {
      if (code === 0 && isProject(dir)) resolve(dir);
      else {
        const line = errors.split("\n").reverse().find((l) => l.startsWith("error"));
        reject(new Error(line ? line.replace(/^error:\s*/, "") : `okami-project exited with ${code}`));
      }
    });
  });
}

/** The folder inside a project holding okami: a git submodule. */
const OKAMI_FOLDER = ".okami";

/** okami's repository: where a new project's submodule comes from (as `okami-project`'s `OKAMI_REPOSITORY`). */
const OKAMI_REPOSITORY = "https://github.com/UniqueUpToPermutation/okami-rs.git";

/**
 * The okami source folder a project builds against: its `.okami`
 * submodule, checked out (null if it isn't). The okami source folder itself
 * is its own, and a project inside it (the example projects) uses it.
 * @param {string} dir
 */
function okamiSourceOf(dir) {
  if (isOkamiSource(dir)) return dir;
  const own = path.join(dir, OKAMI_FOLDER);
  if (!isLink(own) && isOkamiSource(own)) return own;
  return enclosingOkami(dir);
}

/** Whether `p` is a symlink or a junction: a project's old `.okami` link. @param {string} p */
function isLink(p) {
  try {
    return fs.lstatSync(p).isSymbolicLink();
  } catch {
    return false;
  }
}

/**
 * How a project's okami stands: "ready" (checked out, or the okami source
 * folder or a project inside it); "notCheckedOut" (the submodule is
 * recorded, `.gitmodules`, but not fetched: a clone without
 * `--recurse-submodules`); "missing" (no submodule: an old project with a
 * `.okami` link, or none).
 * @param {string} dir
 * @returns {"ready" | "notCheckedOut" | "missing"}
 */
function okamiState(dir) {
  if (okamiSourceOf(dir)) return "ready";
  let modules = "";
  try {
    modules = fs.readFileSync(path.join(dir, ".gitmodules"), "utf8");
  } catch {}
  const recorded = /^\s*path\s*=\s*\.okami\s*$/m.test(modules);
  return recorded && !isLink(path.join(dir, OKAMI_FOLDER)) ? "notCheckedOut" : "missing";
}

/**
 * What makes a project's okami ready, run in the project's folder: fetch
 * the recorded submodule, or add one (an old `.okami` link is removed
 * first, by the caller: `isLink`).
 * @param {"notCheckedOut" | "missing"} state
 */
function fetchOkamiCommand(state) {
  return state === "notCheckedOut"
    ? "git submodule update --init"
    : `git submodule add ${OKAMI_REPOSITORY} ${OKAMI_FOLDER}`;
}

/**
 * The okami source folder `dir` is inside, if any.
 * @param {string} dir
 */
function enclosingOkami(dir) {
  for (let up = path.dirname(path.resolve(dir)); up !== path.dirname(up); up = path.dirname(up)) {
    if (isOkamiSource(up)) return up;
  }
  return null;
}

/**
 * Where a file of some content folder belongs: the project around it (the
 * nearest folder up that is a project, or the okami source folder), the
 * content folder holding it (`rel`, as `contentFolders` lists it: the
 * innermost) and its path in there (`file`, `/` separated). Null if it
 * isn't in a content folder. For a file opened from VS Code's Explorer.
 * @param {string} full an absolute path
 * @returns {{ dir: string, rel: string, file: string } | null}
 */
function locateContent(full) {
  const target = path.resolve(full);
  for (let dir = path.dirname(target); dir !== path.dirname(dir); dir = path.dirname(dir)) {
    if (!isProject(dir) && !isOkamiSource(dir)) continue;
    const inside = contentFolders(dir)
      .filter((rel) => target.startsWith(path.join(dir, ...rel.split("/")) + path.sep))
      .sort((a, b) => b.length - a.length);
    if (!inside.length) return null;
    const rel = inside[0];
    const file = path.relative(path.join(dir, ...rel.split("/")), target).split(path.sep).join("/");
    return { dir, rel, file };
  }
  return null;
}

/**
 * The command that compiles one of a project's content folders (`rel`,
 * relative to the project, `/` separated) into `target/<rel>`
 * (okami-content-builder), run in the project folder: `content` →
 * `target/content` (the builder's default, so no folders are passed),
 * `crates/foo/content` → `target/crates/foo/content`. Through `.okami`
 * (the submodule): inside a project, okami-content is a dependency, not a workspace
 * member, so `cargo run -p` can't reach it; okami's own manifest can, and
 * the builder finds the project from the current folder.
 * @param {string} [rel]
 */
function buildContentCommand(rel = CONTENT_DIR, dir = "") {
  const base = `cargo run --manifest-path ${cargoManifest(dir)} -p okami-content --bin okami-content-builder`;
  // Double quotes work in every shell VS Code opens (bash, zsh, PowerShell, cmd).
  return rel === CONTENT_DIR ? base : `${base} -- "${rel}" "${outputRel(dir, rel)}"`;
}

/**
 * The Cargo.toml (relative to `dir`) that builds the okami `dir` uses: its
 * `.okami` submodule's, or, in the okami source folder itself, its own (from
 * a project inside it: `../../…/Cargo.toml`).
 * @param {string} [dir]
 */
function cargoManifest(dir) {
  if (!dir) return `${OKAMI_FOLDER}/Cargo.toml`;
  if (isOkamiSource(dir)) return "Cargo.toml";
  if (fs.existsSync(path.join(dir, OKAMI_FOLDER))) return `${OKAMI_FOLDER}/Cargo.toml`;
  // A project inside the okami source folder: its Cargo.toml, relative.
  const around = enclosingOkami(dir);
  return around ? path.relative(dir, path.join(around, "Cargo.toml")).split(path.sep).join("/") : `${OKAMI_FOLDER}/Cargo.toml`;
}

/**
 * Where content folder `rel` of project `dir` is built to, relative to
 * `dir` and `/` separated: `target/content` for the project's own; for
 * one directly in a project of its own inside this one (`okami.toml` beside
 * it, as okami's example projects are inside the okami source folder) that
 * project's `target/content`, where its app, its scene editor and its
 * tests build it too; `target/<rel>` for others.
 * @param {string} dir @param {string} rel
 */
function outputRel(dir, rel) {
  if (rel === CONTENT_DIR) return `target/${CONTENT_DIR}`;
  const parts = rel.split("/");
  const owner = parts.slice(0, -1).join("/");
  if (parts[parts.length - 1] === CONTENT_DIR && owner && isProject(path.join(dir, ...owner.split("/")))) {
    return `${owner}/target/${CONTENT_DIR}`;
  }
  return `target/${rel}`;
}

/**
 * Where content folder `rel` of project `dir` is built to (`outputRel`),
 * as `buildContentCommand` builds it.
 * @param {string} dir @param {string} rel
 */
function outputFolder(dir, rel) {
  return path.join(dir, ...outputRel(dir, rel).split("/"));
}

/** The name of content folders: the project's own, and any inside a crate. */
const CONTENT_DIR = "content";
/** Folders never searched for content (build output, dependencies). */
const SKIP_DIRS = new Set(["target", "node_modules"]);

/**
 * A project's content folders, relative and `/` separated: its own
 * `content/` first, then every folder named `content` inside a crate (a
 * folder under `crates/` with a Cargo.toml), sorted. Hidden folders,
 * `target` and `node_modules` aren't searched, nor are content folders
 * themselves.
 * @param {string} dir the project
 * @returns {string[]}
 */
function contentFolders(dir) {
  const isDir = (p) => {
    try {
      return fs.statSync(p).isDirectory();
    } catch {
      return false;
    }
  };
  const list = (p) => {
    try {
      return fs
        .readdirSync(p, { withFileTypes: true })
        .filter((e) => e.isDirectory() && !e.name.startsWith(".") && !SKIP_DIRS.has(e.name))
        .map((e) => e.name)
        .sort();
    } catch {
      return [];
    }
  };
  /** @type {string[]} */
  const found = [];
  if (isDir(path.join(dir, CONTENT_DIR))) found.push(CONTENT_DIR);
  /** @type {string[]} */
  const inCrates = [];
  /** Inside a crate: every `content` folder, at any depth (not inside one). */
  const search = (rel, depth) => {
    for (const name of list(path.join(dir, ...rel.split("/")))) {
      const child = `${rel}/${name}`;
      if (name === CONTENT_DIR) inCrates.push(child);
      else if (depth < 6) search(child, depth + 1);
    }
  };
  /** Crates can sit in subfolders of crates/ (crates/plugins/foo). */
  const crates = (rel, depth) => {
    for (const name of list(path.join(dir, ...rel.split("/")))) {
      const child = `${rel}/${name}`;
      if (fs.existsSync(path.join(dir, ...child.split("/"), "Cargo.toml"))) search(child, 0);
      else if (depth < 2) crates(child, depth + 1);
    }
  };
  crates("crates", 0);
  return found.concat(inCrates.sort());
}

module.exports = {
  settingsPages,
  moduleKinds,
  buildContentCommand,
  cargoManifest,
  outputFolder,
  outputRel,
  contentFolders,
  CONTENT_DIR,
  OKAMI_FOLDER,
  OKAMI_REPOSITORY,
  okamiSourceOf,
  okamiState,
  fetchOkamiCommand,
  isLink,
  enclosingOkami,
  locateContent,
  MANIFEST,
  defaultProjectsFolder,
  resolveFolder,
  pathKey,
  isProject,
  describe,
  listProjects,
  slug,
  isOkamiSource,
  createProject,
};
