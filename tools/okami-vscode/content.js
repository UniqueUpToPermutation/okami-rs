// @ts-check
// A project's content/ folder for the content browser: listing it, reading
// previews, and checking the paths the browser asks to write. No `vscode`
// import, so it's testable with plain Node (`npm test`). The panel itself
// is contentPanel.js; the browser is crates/okami-webview/src/content.rs.
"use strict";

const fs = require("fs");
const path = require("path");
const { execFile, spawn } = require("child_process");
const { cargoManifest, outputRel } = require("./projects");

const CONTENT = "content";
/** Notes about the content (README.md), not content: the browser doesn't list them. */
const IGNORED_EXTENSIONS = [".md", ".markdown"];
/** Previews of bigger files aren't sent (they'd be slow to decode anyway). */
const MAX_PREVIEW_BYTES = 32 * 1024 * 1024;

/** @param {string} project */
function contentDir(project) {
  return path.join(project, CONTENT);
}

/**
 * Everything under `root`, as the build sees it: relative `/` paths,
 * sorted, hidden files and folders (`.git`, `.DS_Store`) skipped, and
 * Markdown files (notes, not content) left out. TOML files come with their text (the browser shows and edits their settings).
 * @param {string} root
 * @returns {{ dirs: string[], files: { path: string, size: number, mtime: number, text?: string }[] }}
 */
function scanContent(root) {
  /** @type {string[]} */
  const dirs = [];
  /** @type {{ path: string, size: number, mtime: number, text?: string }[]} */
  const files = [];
  /** @param {string} dir @param {string} rel */
  const walk = (dir, rel) => {
    let entries;
    try {
      entries = fs.readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const entry of entries) {
      if (entry.name.startsWith(".")) continue;
      const full = path.join(dir, entry.name);
      const relPath = rel ? `${rel}/${entry.name}` : entry.name;
      if (entry.isDirectory()) {
        dirs.push(relPath);
        walk(full, relPath);
      } else if (entry.isFile()) {
        if (IGNORED_EXTENSIONS.some((ext) => entry.name.toLowerCase().endsWith(ext))) continue;
        let stat;
        try {
          stat = fs.statSync(full);
        } catch {
          continue;
        }
        /** @type {{ path: string, size: number, mtime: number, text?: string }} */
        const file = { path: relPath, size: stat.size, mtime: stat.mtimeMs };
        if (entry.name.toLowerCase().endsWith(".toml")) {
          try {
            file.text = fs.readFileSync(full, "utf8");
          } catch {}
        }
        files.push(file);
      }
    }
  };
  walk(root, "");
  return { dirs, files };
}

/**
 * The absolute path of `rel` inside `root`, or null if it isn't a plain
 * relative path that stays inside (no `..`, not absolute, no backslashes,
 * no hidden parts). With `toml`, it must also be a `.toml` file: the
 * browser only ever writes settings.
 * @param {string} root @param {unknown} rel @param {{ toml?: boolean }} [options]
 */
function resolveInside(root, rel, options = {}) {
  if (typeof rel !== "string" || rel === "" || rel.includes("\\") || rel.includes("\0")) return null;
  if (path.posix.isAbsolute(rel) || path.win32.isAbsolute(rel)) return null;
  const parts = rel.split("/");
  if (parts.some((p) => p === "" || p === "." || p === ".." || p.startsWith("."))) return null;
  if (options.toml && !rel.toLowerCase().endsWith(".toml")) return null;
  const full = path.resolve(root, ...parts);
  const base = path.resolve(root);
  return full.startsWith(base + path.sep) ? full : null;
}

/**
 * A file's bytes for its preview, as the `bytes` message.
 * @param {string} root @param {string} rel
 */
function readPreview(root, rel) {
  const full = resolveInside(root, rel);
  if (!full) return { type: "bytes", path: rel, mtime: 0, error: "not a file in content/" };
  try {
    const stat = fs.statSync(full);
    if (stat.size > MAX_PREVIEW_BYTES) {
      return { type: "bytes", path: rel, mtime: stat.mtimeMs, error: `too big to preview (${Math.round(stat.size / 1e6)} MB)` };
    }
    return { type: "bytes", path: rel, mtime: stat.mtimeMs, data: fs.readFileSync(full).toString("base64") };
  } catch (err) {
    return { type: "bytes", path: rel, mtime: 0, error: String(/** @type {Error} */ (err).message || err) };
  }
}

/** The thumbnails' folder in a built content folder (okami-preview's `okami-thumbnails`). */
const THUMBNAILS = "@thumbnails";
/**
 * The scenes' thumbnails the project's app draws (with the game's code:
 * its brushes; okami-editor's `OKAMI_THUMBNAILS` mode), in the thumbnails'
 * folder, with an index of their own; a scene's there wins.
 */
const GAME_THUMBNAILS = "game";

/**
 * A file for the browser to show: `@thumbnails/<file>` from the built
 * content folder `out`, anything else from the content folder `root`
 * (as `readPreview`). No content path starts with `@` (the build refuses
 * them).
 * @param {string} root @param {string} out @param {string} rel
 */
function readAsset(root, out, rel) {
  return rel.startsWith(`${THUMBNAILS}/`) ? readPreview(out, rel) : readPreview(root, rel);
}

/**
 * The thumbnails' index of the built content folder `out`, as the browser
 * takes it: `{ type: "thumbnails", items: { <path>: { file, kind } } }`
 * (none if it isn't drawn yet, or unreadable); a scene the project's app
 * drew (`GAME_THUMBNAILS`) has its picture from there.
 * @param {string} out
 */
function readThumbnails(out) {
  /** @type {Record<string, { file: string, kind: string }>} */
  const items = {};
  for (const sub of ["", GAME_THUMBNAILS]) {
    try {
      const index = JSON.parse(fs.readFileSync(path.join(out, THUMBNAILS, sub, "index.json"), "utf8"));
      for (const [asset, item] of Object.entries((index && index.items) || {})) {
        if (item && typeof item.file === "string" && typeof item.kind === "string") {
          items[asset] = { file: sub ? `${sub}/${item.file}` : item.file, kind: item.kind };
        }
      }
    } catch {
      // not drawn yet
    }
  }
  return { type: "thumbnails", items };
}

/**
 * The thumbnail drawn from the built file `image` (`@textures/<key>`: a generator's output
 * as what uses it names it), in the built folder's thumbnails, or null.
 * @param {string} out @param {string} image @returns {string | null}
 */
function thumbnailDrawnFrom(out, image) {
  try {
    const index = JSON.parse(fs.readFileSync(path.join(out, THUMBNAILS, "index.json"), "utf8"));
    const item = Object.values(index.items).find((i) => typeof i.key === "string" && i.key.includes(image));
    return typeof item?.file === "string" ? item.file : null;
  } catch {
    return null; // not drawn yet
  }
}

/** The build's manifest in a built content folder (okami-content's `MANIFEST`). */
const MANIFEST = "content-manifest.toml";

/**
 * Whether the built content folder `out` needs its thumbnails drawn: it
 * is built (has a manifest) and its thumbnails' index is missing or older
 * than the build (`okami-thumbnails` always rewrites the index).
 * @param {string} out
 */
function thumbnailsStale(out, sub = "") {
  let built;
  try {
    built = fs.statSync(path.join(out, MANIFEST)).mtimeMs;
  } catch {
    return false; // not built: nothing to draw
  }
  try {
    return fs.statSync(path.join(out, THUMBNAILS, sub, "index.json")).mtimeMs < built;
  } catch {
    return true;
  }
}

/**
 * Whether the scenes' thumbnails the project's app draws (`GAME_THUMBNAILS`)
 * are older than the build of `out` (as `thumbnailsStale`).
 * @param {string} out
 */
function gameThumbnailsStale(out) {
  return thumbnailsStale(out, GAME_THUMBNAILS);
}

/**
 * Draw the scenes' thumbnails with the project's app (`run`:
 * helperRun), `OKAMI_THUMBNAILS` set: every scene as the game
 * draws it, brushes and all. `OKAMI_EDITOR` too, and no stdin: an app from
 * before the mode starts as the scene editor's helper and quits at once,
 * never as the game.
 * @param {{ command: string, args: string[], cwd: string }} run
 * @param {number} [timeoutMs]
 * @returns {Promise<string>} its summary line
 */
function drawGameThumbnails(run, timeoutMs = 10 * 60 * 1000) {
  return new Promise((resolve, reject) => {
    const env = { ...process.env, OKAMI_THUMBNAILS: "1", OKAMI_EDITOR: "(scene thumbnails)" };
    delete env.OKAMI_VSCODE;
    const child = spawn(run.command, run.args, { cwd: run.cwd, env, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8").on("data", (/** @type {string} */ chunk) => (stdout += chunk));
    child.stderr.setEncoding("utf8").on("data", (/** @type {string} */ chunk) => (stderr = (stderr + chunk).slice(-16384)));
    const timer = setTimeout(() => child.kill(), timeoutMs);
    timer.unref();
    child.on("error", (err) => {
      clearTimeout(timer);
      reject(err);
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      const said = stderr.trim();
      const summary = stdout.trim().split("\n").filter((line) => /drawn, .* failed$/.test(line)).pop();
      if (code !== 0 || !summary) {
        reject(new Error((said || `exited with ${code}`).split("\n").slice(-12).join("\n")));
        return;
      }
      resolve(said ? `${summary}\n${said}` : summary);
    });
  });
}

/**
 * The arguments of `cargo` that draw the thumbnails of content folder
 * `rel` of `project` (okami-preview's `okami-thumbnails`, into
 * `<its output folder>/@thumbnails/`, `projects.outputRel`; only what changed is drawn again), run in
 * the project.
 * @param {string} rel @param {string} [project]
 */
function thumbnailsArgs(rel, project) {
  return ["run", "--quiet", "--manifest-path", cargoManifest(project), "-p", "okami-preview", "--bin", "okami-thumbnails", "--", rel, outputRel(project || "", rel)];
}

/**
 * Draw the thumbnails of content folder `rel` of `project`. The first run
 * compiles okami-thumbnails, which can take a minute.
 * @param {string} project @param {string} rel @param {string} [cargo]
 * @returns {Promise<string>} its summary line
 */
function drawThumbnails(project, rel, cargo = "cargo") {
  return new Promise((resolve, reject) => {
    execFile(cargo, thumbnailsArgs(rel, project), { cwd: project, maxBuffer: 16 * 1024 * 1024 }, (err, stdout, stderr) => {
      const said = String(stderr || "").trim();
      if (err) {
        reject(new Error((said || err.message).split("\n").slice(-12).join("\n")));
        return;
      }
      const summary = String(stdout).trim().split("\n").pop() || "";
      resolve(said ? `${summary}\n${said}` : summary);
    });
  });
}

/**
 * The arguments of `cargo` that run the okami-content-builder of `project`
 * (through its `.okami` link; the okami source folder's own) with `args`,
 * run in the project.
 * @param {string[]} args @param {string} [project]
 */
function builderArgs(args, project) {
  return ["run", "--quiet", "--manifest-path", cargoManifest(project), "-p", "okami-content", "--bin", "okami-content-builder", "--", ...args];
}

/**
 * The arguments of `cargo` that print the importers' schema, run in the project.
 * @param {string} [project]
 */
function describeArgs(project) {
  return builderArgs(["--describe"], project);
}

/**
 * The arguments of `cargo` that describe `material` (a generator file's
 * path in the content folder `contentRoot`, `#<generator>.<output>` after
 * it for that output, or a function file's) for the inspector; `out` is
 * the build's output folder (which other files share a material's shader,
 * as of the last build).
 * @param {string} material @param {string} contentRoot @param {string} out @param {string} [project]
 */
function inspectArgs(material, contentRoot, out, project) {
  return builderArgs(["--inspect", material, contentRoot, out], project);
}

/**
 * Ask the project's okami for its importers and their settings
 * (`okami-content-builder --describe`). The first run compiles the
 * builder, which can take a minute.
 * @param {string} project @param {string} [cargo]
 * @returns {Promise<any>} the schema
 */
function describe(project, cargo = "cargo") {
  return runBuilder(project, describeArgs(project), cargo);
}

/**
 * Describe a generator file's output or a function for the inspector
 * (`okami-content-builder --inspect`): an
 * `okami_protocol::material::MaterialInspection`.
 * @param {string} project @param {string} material @param {string} contentRoot @param {string} out
 * @param {string} [cargo]
 * @returns {Promise<any>}
 */
function inspectMaterial(project, material, contentRoot, out, cargo = "cargo") {
  return runBuilder(project, inspectArgs(material, contentRoot, out, project), cargo);
}

/**
 * Run `cargo` with `args` in `project`; the last line it prints, as JSON.
 * @param {string} project @param {string[]} args @param {string} cargo
 * @returns {Promise<any>}
 */
function runBuilder(project, args, cargo) {
  return new Promise((resolve, reject) => {
    execFile(cargo, args, { cwd: project, maxBuffer: 16 * 1024 * 1024 }, (err, stdout, stderr) => {
      if (err) {
        const lines = String(stderr || err.message).trim().split("\n");
        reject(new Error(lines.slice(-12).join("\n")));
        return;
      }
      try {
        // The last line: anything before it is cargo's.
        const last = String(stdout).trim().split("\n").pop() || "";
        resolve(JSON.parse(last));
      } catch (parseErr) {
        reject(new Error(`unexpected output from okami-content-builder: ${String(stdout).slice(0, 200)}`));
      }
    });
  });
}

// ---- folders (the Projects view's tree) -----------------------------------------------

/**
 * The folders directly in `dir`, sorted, hidden ones left out.
 * @param {string} dir
 */
function subfolders(dir) {
  try {
    return fs
      .readdirSync(dir, { withFileTypes: true })
      .filter((e) => e.isDirectory() && !e.name.startsWith("."))
      .map((e) => e.name)
      .sort((a, b) => a.localeCompare(b));
  } catch {
    return [];
  }
}

/**
 * Whether `name` (in a folder holding `here`, lowercase) is a settings
 * file: `<one part>.toml` (a folder's: `textures.toml`), or `<file>.toml`
 * beside that file.
 * @param {string} name @param {Set<string>} here
 */
function isSettingsFile(name, here) {
  const lower = name.toLowerCase();
  if (!lower.endsWith(".toml")) return false;
  const stem = lower.slice(0, -".toml".length);
  return !stem.includes(".") || here.has(stem);
}

/**
 * The content files directly in `dir`, sorted: not hidden, not Markdown
 * (notes), not settings (edited in the browser's inspector): a folder's
 * (`textures.toml`) or a file's own (`a.png.toml` beside `a.png`). A
 * source written in TOML (`main.gen.toml`, `lambert.function.toml`)
 * is content.
 * @param {string} dir
 */
function contentFiles(dir) {
  try {
    const names = fs
      .readdirSync(dir, { withFileTypes: true })
      .filter((e) => e.isFile() && !e.name.startsWith("."))
      .map((e) => e.name);
    const here = new Set(names.map((n) => n.toLowerCase()));
    return names
      .filter((n) => !IGNORED_EXTENSIONS.some((ext) => n.toLowerCase().endsWith(ext)))
      .filter((n) => !isSettingsFile(n, here))
      .sort((a, b) => a.localeCompare(b));
  } catch {
    return [];
  }
}

/**
 * Why `name` can't be a folder (or file) name in `dir`, or null if it can.
 * The same rules as the browser's (crates/okami-webview/src/content.rs
 * `new_folder_path`): what Windows forbids, so projects stay portable, no
 * leading dot (hidden: the build skips it), and not taken ignoring case.
 * `self` is the name being renamed (a change of case is fine).
 * @param {string} dir @param {string} name @param {string} [self]
 */
function nameProblem(dir, name, self) {
  const trimmed = name.trim();
  if (!trimmed) return "Type a name.";
  if (trimmed.startsWith(".")) return "Names starting with a dot are hidden: the build skips them.";
  const bad = [...trimmed].find((c) => '/\\<>:"|?*'.includes(c) || c.charCodeAt(0) < 32);
  if (bad !== undefined) return `A name can't contain ${JSON.stringify(bad)}.`;
  if (trimmed.endsWith(".")) return "A name can't end with a dot.";
  const isSelf = self !== undefined && trimmed.toLowerCase() === self.toLowerCase();
  if (!isSelf && takenIn(dir)(trimmed)) return `${trimmed} already exists here.`;
  return null;
}

/**
 * Things in a content folder: `rel` its path there, `file` whether it's a
 * file (else a folder).
 * @typedef {{ rel: string, file: boolean }} Item
 */

/** `items` without those in a folder that's among them (they go with it), each once. @param {Item[]} items */
function topItems(items) {
  const once = items.filter((item, i) => items.findIndex((other) => other.rel === item.rel) === i);
  return once.filter((item) => !once.some((other) => !other.file && item.rel.startsWith(`${other.rel}/`)));
}

/** An item's path, and (a file's) its own settings file's, if it has one. @param {string} root @param {Item} item */
function withSettings(root, item) {
  const own = `${item.rel}.toml`;
  return item.file && fs.existsSync(path.join(root, ...own.split("/"))) ? [item.rel, own] : [item.rel];
}

/**
 * Moving `items` into folder `target` (`""`: the top) as `[from, to]` pairs,
 * settings files along; those there already are left out. Throws, before
 * anything is moved, if a name is taken there or a folder would go into itself.
 * @param {string} root @param {Item[]} items @param {string} target
 * @returns {[string, string][]}
 */
function movePairs(root, items, target) {
  const taken = takenIn(path.join(root, ...target.split("/")));
  const arriving = new Set();
  /** @type {[string, string][]} */
  const pairs = [];
  for (const item of topItems(items)) {
    const slash = item.rel.lastIndexOf("/");
    if (item.rel.slice(0, Math.max(slash, 0)) === target) continue;
    if (!item.file && `${target}/`.startsWith(`${item.rel}/`)) {
      throw new Error(`${item.rel} can't go into itself`);
    }
    for (const from of withSettings(root, item)) {
      const name = from.slice(slash + 1);
      if (taken(name) || arriving.has(name.toLowerCase())) {
        throw new Error(`${target || "the content folder"} already has ${name}`);
      }
      arriving.add(name.toLowerCase());
      pairs.push([from, target ? `${target}/${name}` : name]);
    }
  }
  return pairs;
}

// ---- file operations (undoable from the browser; see crates/okami-webview/src/history.rs) --

/** Stash names come from the view: keep them to plain words. */
function validStash(stash) {
  return typeof stash === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(stash);
}

/**
 * `name`, or `name (2)`, `name (3)`, … (before the extension: `logo (2).png`)
 * if `taken(name)`.
 * @param {string} name @param {(name: string) => boolean} taken
 */
function uniqueName(name, taken) {
  if (!taken(name)) return name;
  const dot = name.lastIndexOf(".");
  const [stem, ext] = dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name, ""];
  for (let n = 2; ; n++) {
    const candidate = `${stem} (${n})${ext}`;
    if (!taken(candidate)) return candidate;
  }
}

/** Whether `name` exists in `dir`, ignoring case (Windows and macOS do). */
function takenIn(dir) {
  let names;
  try {
    names = new Set(fs.readdirSync(dir).map((n) => n.toLowerCase()));
  } catch {
    names = new Set();
  }
  return (/** @type {string} */ name) => names.has(name.toLowerCase());
}

/**
 * The file operations the browser asks for, on the content folder `root`
 * with the stash folder `stashDir` (where deleted and un-created things
 * wait, so undo can bring them back). `trashFn(path)` moves a path to the
 * OS trash (VS Code's, in the extension). Every function checks its paths
 * (`resolveInside`) and throws an Error with a readable message.
 * @param {string} root @param {string} stashDir @param {(path: string) => Promise<void>} trashFn
 */
function fileOps(root, stashDir, trashFn) {
  /** @param {unknown} rel */
  const inside = (rel) => {
    const full = resolveInside(root, rel);
    if (!full) throw new Error(`not a path in the content folder: ${JSON.stringify(rel)}`);
    return full;
  };
  /** @param {unknown} stash @param {string} rel */
  const stashed = (stash, rel) => {
    if (!validStash(stash)) throw new Error(`bad stash name ${JSON.stringify(stash)}`);
    return path.join(stashDir, /** @type {string} */ (stash), ...rel.split("/"));
  };
  /** @param {unknown} paths */
  const list = (paths) => {
    if (!Array.isArray(paths) || paths.some((p) => typeof p !== "string")) throw new Error("expected a list of paths");
    return /** @type {string[]} */ (paths);
  };
  /** Copy `from` over `to` (anything at `to` is replaced). */
  const copyOver = async (from, to) => {
    await fs.promises.rm(to, { recursive: true, force: true });
    await fs.promises.mkdir(path.dirname(to), { recursive: true });
    await fs.promises.cp(from, to, { recursive: true, errorOnExist: true });
  };
  return {
    /** Copy into the stash, then to the OS trash. */
    async trash(paths, stash) {
      for (const rel of list(paths)) {
        const full = inside(rel);
        if (!fs.existsSync(full)) continue;
        await copyOver(full, stashed(stash, rel));
        await trashFn(full);
      }
    },
    /** Move into the stash (undoing a creation: not worth the trash). */
    async stash(paths, stash) {
      for (const rel of list(paths)) {
        const full = inside(rel);
        if (!fs.existsSync(full)) continue;
        await copyOver(full, stashed(stash, rel));
        await fs.promises.rm(full, { recursive: true, force: true });
      }
    },
    /** Copy back from the stash (it stays there, for redo/undo again). */
    async restore(paths, stash) {
      for (const rel of list(paths)) {
        const full = inside(rel);
        const from = stashed(stash, rel);
        if (!fs.existsSync(from)) throw new Error(`${rel} can't be brought back: it isn't in the stash`);
        if (fs.existsSync(full)) throw new Error(`${rel} can't be brought back: something else is there now`);
        await fs.promises.mkdir(path.dirname(full), { recursive: true });
        await fs.promises.cp(from, full, { recursive: true, errorOnExist: true });
      }
    },
    /** Rename each `[from, to]` in order; refuses to overwrite. */
    async rename(pairs) {
      if (!Array.isArray(pairs)) throw new Error("expected [from, to] pairs");
      for (const pair of pairs) {
        const [from, to] = Array.isArray(pair) ? pair : [];
        const source = inside(from);
        const dest = inside(to);
        // A change of case only is fine (the same file on Windows and macOS).
        if (fs.existsSync(dest) && from.toLowerCase() !== to.toLowerCase()) {
          throw new Error(`can't rename ${from} to ${to}: it exists`);
        }
        await fs.promises.rename(source, dest);
      }
    },
    /**
     * Copy dropped things into `target` (a folder in the content folder,
     * `""` for the top). `sources`: absolute paths (from VS Code's
     * Explorer). Top-level names that are taken get ` (2)`. Returns the
     * new top-level paths.
     * @param {unknown} target @param {string[]} sources
     */
    async importPaths(target, sources) {
      const dir = target === "" ? root : inside(target);
      const created = [];
      for (const source of sources) {
        const name = uniqueName(path.basename(source), takenIn(dir));
        const dest = path.join(dir, name);
        const resolved = path.resolve(source);
        if (dest.startsWith(resolved + path.sep) || dest === resolved) {
          throw new Error(`can't copy ${path.basename(source)} into itself`);
        }
        await fs.promises.cp(resolved, dest, { recursive: true, errorOnExist: true });
        created.push(target === "" ? name : `${target}/${name}`);
      }
      return created;
    },
    /**
     * Write dropped files (read by the page: `{ path, data (base64) }` or
     * `{ path, dir: true }`, paths relative with the dropped item's name
     * first) into `target`. Top-level names that are taken get ` (2)`;
     * hidden parts are skipped. Returns the new top-level paths.
     * @param {unknown} target @param {unknown} files
     */
    async importFiles(target, files) {
      if (!Array.isArray(files)) throw new Error("expected a list of files");
      if (target !== "") inside(target);
      const dir = target === "" ? root : /** @type {string} */ (inside(target));
      const taken = takenIn(dir);
      /** @type {Map<string, string>} dropped top-level name → its name here */
      const tops = new Map();
      for (const file of files) {
        if (!file || typeof file.path !== "string") continue;
        const parts = file.path.split("/");
        if (parts.some((p) => p.startsWith("."))) continue;
        if (!tops.has(parts[0])) {
          const name = uniqueName(parts[0], (n) => taken(n) || [...tops.values()].some((t) => t.toLowerCase() === n.toLowerCase()));
          tops.set(parts[0], name);
        }
        const rel = [target, tops.get(parts[0]), ...parts.slice(1)].filter((p) => p !== "").join("/");
        const full = inside(rel);
        if (file.dir) {
          await fs.promises.mkdir(full, { recursive: true });
        } else if (typeof file.data === "string") {
          await fs.promises.mkdir(path.dirname(full), { recursive: true });
          await fs.promises.writeFile(full, Buffer.from(file.data, "base64"), { flag: "wx" });
        }
      }
      return [...tops.values()].map((name) => (target === "" ? name : `${target}/${name}`));
    },
  };
}

/**
 * A file's name as the content views show it: without its extensions
 * (`maze.scene.toml` → `maze`, `wall.png` → `wall`; a name starting with
 * a dot kept whole). The icon and the kind line tell the kinds apart.
 * @param {string} name
 */
function displayName(name) {
  const dot = name.indexOf(".", 1);
  return dot > 0 ? name.slice(0, dot) : name;
}

/**
 * A content file's own icon in `media/icons` (the file icon theme would
 * show TOML's), by its name; undefined: the theme's. A generator's
 * file has its kind's (`player.mesh.toml`), one of several kinds
 * (`rock.gen.toml`) a generator's.
 * @param {string} name
 */
function fileIcon(name) {
  if (/\.(wgsl|rs)$/i.test(name)) return "function";
  const m = /.\.(gen|material|mesh|texture|brushes|particles|function|animation|scene|prefab)\.toml$/i.exec(name);
  if (!m) return undefined;
  const kind = m[1].toLowerCase();
  // Not `material.svg`: that was the generators' graph, and VS Code goes on
  // showing a picture it has cached by its path.
  if (kind === "material") return "material-ball";
  return kind === "gen" ? "generator" : kind;
}

module.exports = {
  CONTENT,
  displayName,
  fileIcon,
  MAX_PREVIEW_BYTES,
  contentDir,
  scanContent,
  resolveInside,
  readPreview,
  readAsset,
  readThumbnails,
  thumbnailDrawnFrom,
  thumbnailsStale,
  gameThumbnailsStale,
  drawGameThumbnails,
  GAME_THUMBNAILS,
  thumbnailsArgs,
  drawThumbnails,
  MANIFEST,
  THUMBNAILS,
  describeArgs,
  describe,
  inspectArgs,
  inspectMaterial,
  validStash,
  uniqueName,
  topItems,
  withSettings,
  movePairs,
  fileOps,
  subfolders,
  contentFiles,
  nameProblem,
};
