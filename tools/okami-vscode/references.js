// @ts-check
// Content files name one another by path, from the content folder: a scene's
// `mesh = "blocks.gen.toml#block.mesh"`, a graph's
// `op = "functions/ridged"` (a function: without its `.function.toml`, `.wgsl` or `.rs`), the
// project's `config/engine.toml`'s `scene`. Moving or renaming a file changes
// those that name it (`plan`), whole strings only: prose, comments and
// entities' names that happen to mention a path are left. Rust code isn't
// changed, but found (`inCode`), to say so. No `vscode` import: tested with
// plain Node.
"use strict";

const fs = require("fs");
const path = require("path");

/** What a function's file ends in: a graph, WGSL or Rust. */
const FUNCTIONS = [".function.toml", ".wgsl", ".rs"];
/** Keys whose strings are words, not paths. */
const WORDS = new Set(["name", "text", "comment", "doc"]);

/** @typedef {[string, string][]} Pairs each [from, to], paths in the content folder */

/**
 * Where `rel` goes when `pairs` are moved (a file, or a folder with what's in
 * it); null if it stays.
 * @param {Pairs} pairs @param {string} rel
 */
function movedTo(pairs, rel) {
  for (const [from, to] of pairs) {
    if (rel === from) return to;
    if (rel.startsWith(`${from}/`)) return to + rel.slice(from.length);
  }
  return null;
}

/**
 * `text` (TOML) with each string value through `change(value, key)` (null:
 * as it is). Keys, comments and multi-line strings aren't touched, and
 * everything else stays byte for byte.
 * @param {string} text @param {(value: string, key: string) => string | null} change
 */
function mapStrings(text, change) {
  let out = "";
  let kept = 0;
  let i = 0;
  while (i < text.length) {
    const c = text[i];
    if (c === "#") {
      const end = text.indexOf("\n", i);
      i = end < 0 ? text.length : end;
    } else if (c === '"' || c === "'") {
      const triple = c.repeat(3);
      if (text.startsWith(triple, i)) {
        let end = text.indexOf(triple, i + 3);
        while (c === '"' && end > 0 && text[end - 1] === "\\") end = text.indexOf(triple, end + 1);
        i = end < 0 ? text.length : end + 3;
        continue;
      }
      let end = i + 1;
      while (end < text.length && text[end] !== c && text[end] !== "\n") end += c === '"' && text[end] === "\\" ? 2 : 1;
      const start = i;
      i = end + 1;
      if (text[end] !== c || /^[ \t]*[=.\]]/.test(text.slice(i, i + 40)) && isKey(text, start, i)) continue;
      const raw = text.slice(start + 1, end);
      let value = raw;
      if (c === '"' && raw.includes("\\")) {
        try {
          value = JSON.parse(`"${raw}"`);
        } catch {
          continue; // an escape JSON hasn't: no path
        }
      }
      const key = /([A-Za-z0-9_-]+)[ \t]*=[ \t]*$/.exec(text.slice(Math.max(0, start - 80), start));
      const next = change(value, key ? key[1] : "");
      if (next === null || next === value) continue;
      out += text.slice(kept, start) + (c === "'" && !next.includes("'") ? `'${next}'` : JSON.stringify(next));
      kept = i;
    } else {
      i++;
    }
  }
  return out + text.slice(kept);
}

/** Whether the string at `start..end` is (part of) a key, not an array's last value (`["a"]`). @param {string} text @param {number} start @param {number} end */
function isKey(text, start, end) {
  if (/^[ \t]*=/.test(text.slice(end, end + 40))) return true;
  // `[a."b"]`, `"a"."b" = `: after a table header's bracket or a dot, from the line's start.
  const line = text.slice(text.lastIndexOf("\n", start - 1) + 1, start);
  return /^[ \t]*(\[\[?)?[ \t]*([A-Za-z0-9_-]+|"[^"]*"|'[^']*')?([ \t]*\.[ \t]*([A-Za-z0-9_-]+|"[^"]*"|'[^']*'))*[ \t]*\.?[ \t]*$/.test(line) && !/=/.test(line);
}

/** Every `.toml` in the content folder (not in hidden folders). @param {string} dir @param {string} [rel] @returns {string[]} */
function tomlFiles(dir, rel = "") {
  /** @type {string[]} */
  const found = [];
  for (const entry of fs.readdirSync(path.join(dir, ...rel.split("/")), { withFileTypes: true })) {
    if (entry.name.startsWith(".")) continue;
    const at = rel ? `${rel}/${entry.name}` : entry.name;
    if (entry.isDirectory()) found.push(...tomlFiles(dir, at));
    else if (entry.name.toLowerCase().endsWith(".toml")) found.push(at);
  }
  return found;
}

/** The project whose own content folder `root` is (`<project>/content`), or null. @param {string} root */
function projectOf(root) {
  const project = path.dirname(root);
  return path.basename(root) === "content" && fs.existsSync(path.join(project, "okami.toml")) ? project : null;
}

/**
 * What else changes when `pairs` are moved in content folder `root`: each
 * file naming something moved, where it'll be then, its text now and after.
 * Call it before moving. Throws if something would be left naming nothing.
 * @param {string} root @param {Pairs} pairs
 * @returns {{ from: string, to: string, before: string, after: string }[]} absolute paths
 */
function plan(root, pairs) {
  const full = (/** @type {string} */ rel) => path.join(root, ...rel.split("/"));
  const isFile = (/** @type {string} */ rel) => fs.statSync(full(rel), { throwIfNoEntry: false })?.isFile() ?? false;
  const change = (/** @type {string} */ value, /** @type {string} */ key) => {
    if (WORDS.has(key) || !value || value.startsWith("#") || value.includes(":")) return null;
    if (key === "op") {
      const ending = value.includes("/") ? FUNCTIONS.find((end) => isFile(value + end)) : undefined;
      const to = ending ? movedTo(pairs, value + ending) : null;
      if (!ending || to === null) return null;
      if (!to.endsWith(ending)) throw new Error(`${value}${ending} is used as a function: its name has to end in ${ending}`);
      if (!to.includes("/")) throw new Error(`${value}${ending} is used, and a function at the top of the content folder can't be: it needs a folder`);
      return to.slice(0, -ending.length);
    }
    const hash = value.indexOf("#");
    const [file, part] = hash < 0 ? [value, ""] : [value.slice(0, hash), value.slice(hash)];
    const to = movedTo(pairs, file);
    return to !== null && isFile(file) ? to + part : null;
  };
  const project = projectOf(root);
  const config = project && path.join(project, "config", "engine.toml");
  const files = tomlFiles(root).map((rel) => ({ from: full(rel), to: full(movedTo(pairs, rel) ?? rel) }));
  if (config && fs.existsSync(config)) files.push({ from: config, to: config });
  return files.flatMap(({ from, to }) => {
    const before = fs.readFileSync(from, "utf8");
    const after = mapStrings(before, change);
    return after === before ? [] : [{ from, to, before, after }];
  });
}

/**
 * Where the project's Rust code (`crates/`) names something in `pairs`, as a
 * string: `"blocks.gen.toml#tile.mesh"`, or a path to it
 * (`include_str!("../../../content/scenes/player.scene.toml")`).
 * @param {string} root the content folder @param {Pairs} pairs
 * @returns {{ file: string, line: number, name: string }[]} (`line` from 0)
 */
function inCode(root, pairs) {
  const project = projectOf(root);
  /** @type {{ file: string, line: number, name: string }[]} */
  const found = [];
  const look = (/** @type {string} */ dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const at = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        if (!entry.name.startsWith(".") && entry.name !== "target") look(at);
      } else if (entry.name.endsWith(".rs")) {
        fs.readFileSync(at, "utf8").split("\n").forEach((line, n) => {
          for (const [, text] of line.matchAll(/"([^"\\]+)"/g)) {
            const name = text.split("#")[0].replace(/^.*\/content\//, "");
            // (A folder's own name is too short to tell; what's in it isn't.)
            if (name.includes(".") && movedTo(pairs, name) !== null) found.push({ file: at, line: n, name });
          }
        });
      }
    }
  };
  if (project && fs.existsSync(path.join(project, "crates"))) look(path.join(project, "crates"));
  return found;
}

/** Whether `root` is the engine's own content (`engine:` paths): built into okami by lists in its code. @param {string} root */
function isEngineContent(root) {
  return /[\\/]crates[\\/]okami-asset[\\/]content$/.test(root);
}

module.exports = { movedTo, mapStrings, plan, inCode, isEngineContent };
