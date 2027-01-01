// @ts-check
// The inspector's live preview (one output of a generator file, drawn by
// the real renderer on a stand-in scene) and the process it comes from: the
// project's helper, shared with its scene tabs (sharedHelper.js), which
// `startPreview` runs. JSON lines both ways: commands on its stdin, events on
// its stdout (`loaded`, `frame`, `error`; crates/okami-protocol/src/preview.rs).
// No `vscode` import, so it's testable with plain Node (`npm test`); the
// panel side is materialPanel.js.
"use strict";

const { spawn } = require("child_process");
const path = require("path");
const { isScene } = require("./sceneFiles");
const inspection = require("./inspection");

/** What it says for VS Code's Workstreams view (the inspection protocol), not for its panel. */
const INSPECTION = new Set(["hello", "snapshot"]);

/** How many of the last stderr lines to show when the preview stops (cargo's error). */
const STDERR_LINES = 12;

/** What a file of generators and nothing else ends in (okami-asset's `GeneratorFile::LIBRARIES`). */
const LIBRARIES = ["gen", "material", "mesh", "texture", "brushes", "particles"].map((kind) => `.${kind}.toml`);

/**
 * Whether `file` holds generators: a library (`LIBRARIES`) or a scene
 * (`.scene.toml` or `.prefab.toml`, beside its entities).
 * @param {string} file
 */
function holdsGenerators(file) {
  const name = file.toLowerCase().split("#")[0];
  return LIBRARIES.some((ending) => name.endsWith(ending)) || isScene(name);
}

/**
 * Whether the inspector of `file` has a live preview: generators' (their
 * outputs); a function has none.
 * @param {string} file
 */
function hasPreview(file) {
  return holdsGenerators(file);
}

/**
 * The files previews may read that have changes not saved yet, by their path
 * in the content folder `root`: generators and functions (`.function.toml`,
 * `.wgsl`, `.rs`). Previews show them as they are here (`unsaved { files }`).
 * @param {string} root
 * @param {{ fsPath: string, text: () => string }[]} dirty the documents with unsaved changes
 * @returns {Record<string, string>}
 */
function unsavedFiles(root, dirty) {
  /** @type {Record<string, string>} */
  const files = {};
  for (const { fsPath, text } of dirty) {
    const name = fsPath.toLowerCase();
    if (!name.endsWith(".wgsl") && !name.endsWith(".rs") && !name.endsWith(".function.toml") && !holdsGenerators(name)) continue;
    const rel = path.relative(root, fsPath);
    if (rel.startsWith("..") || path.isAbsolute(rel)) continue;
    files[rel.split(path.sep).join("/")] = text();
  }
  return files;
}

/**
 * Splits a stream into lines: `push` a chunk, get the whole lines it
 * completed (a line may come in pieces).
 */
class Lines {
  constructor() {
    this.rest = "";
  }
  /** @param {string} chunk @returns {string[]} */
  push(chunk) {
    const parts = (this.rest + chunk).split("\n");
    this.rest = parts.pop() || "";
    return parts.map((line) => line.replace(/\r$/, "")).filter((line) => line.trim() !== "");
  }
}

/**
 * Start a preview process: `command` with `args` in `cwd`. Each event it
 * prints goes to `onEvent`; when it ends, `onEvent({ type: "stopped",
 * message })` (`message`: the last of stderr, if it failed). Returns how to
 * send it a command and how to stop it.
 * `env`: more environment variables for it; `label`: what it's called in
 * the log (the scene editor's helper runs through here too).
 * Its engine shows under Workstreams through the same pipes: a session of
 * `pipe`'s (this window's server's, by default) gets its `hello` and
 * `snapshot` lines, and writes `request_snapshot` to it.
 * @param {{ command: string, args: string[], cwd: string, env?: Record<string, string>, onEvent: (event: any) => void, log?: (line: string) => void, label?: string,
 *   pipe?: (write: (line: string) => void, remote?: string) => { line: (line: string) => void, end: () => void } | null }} options
 * @returns {{ send: (command: any) => void, stop: () => void }}
 */
function startPreview({ command, args, cwd, env = {}, onEvent, log = () => {}, label = "material preview", pipe = inspection.pipe }) {
  // Not OKAMI_VSCODE: it talks to VS Code on its pipes only (one the
  // extension host has would make the project's runtime connect too).
  const environment = { ...process.env, ...env };
  delete environment.OKAMI_VSCODE;
  const child = spawn(command, args, { cwd, env: environment, stdio: ["pipe", "pipe", "pipe"] });
  let stopped = false;
  let ended = false;
  /** @type {string[]} */
  const stderr = [];
  const out = new Lines();
  const err = new Lines();
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  child.stdout.on("data", (/** @type {string} */ chunk) => {
    for (const line of out.push(chunk)) {
      let event;
      try {
        event = JSON.parse(line);
      } catch {
        log(`${label}: ${line}`);
        continue;
      }
      if (event && INSPECTION.has(event.type)) {
        if (piped) piped.line(line);
      } else if (!ended) onEvent(event);
    }
  });
  child.stderr.on("data", (/** @type {string} */ chunk) => {
    for (const line of err.push(chunk)) {
      log(`${label}: ${line}`);
      stderr.push(line);
      if (stderr.length > STDERR_LINES) stderr.shift();
    }
  });
  // Writing to a process that's gone: its exit says why.
  child.stdin.on("error", () => {});
  const piped = pipe((line) => {
    if (!ended && child.stdin.writable) child.stdin.write(line);
  }, label);
  const end = (/** @type {string | undefined} */ message) => {
    if (ended) return;
    ended = true;
    if (piped) piped.end();
    onEvent(message ? { type: "stopped", message } : { type: "stopped" });
  };
  child.on("error", (e) => end(`couldn't run ${command}: ${e.message}`));
  // "close", not "exit": after its last output.
  child.on("close", (code, signal) => {
    if (stopped || code === 0) end(undefined);
    else end(stderr.join("\n") || `the ${label} stopped (${signal || `exit code ${code}`})`);
  });
  return {
    send(message) {
      if (!ended && child.stdin.writable) child.stdin.write(JSON.stringify(message) + "\n");
    },
    stop() {
      if (stopped) return;
      stopped = true;
      // Closing stdin ends it; the kill is for one stuck building or drawing.
      child.stdin.end();
      setTimeout(() => {
        if (child.exitCode === null && child.signalCode === null) child.kill();
      }, 2000).unref();
    },
  };
}

/**
 * A preview whose tab is hidden is paused, not stopped (stopping it ended
 * its session under Workstreams, so opening its graph, which hides the
 * tab, lost the graph): its frames are held, not shown and not
 * acknowledged, so it stops drawing after the two in flight. Shown again,
 * the newest held frame is shown and the others acknowledged, and it
 * draws on.
 */
class HeldFrames {
  constructor() {
    this.hidden = false;
    /** @type {any[]} */
    this.held = [];
  }

  /** An event from the preview: whether to show it now (a frame while hidden is held). */
  pass(/** @type {any} */ event) {
    if (this.hidden && event && event.type === "frame") {
      this.held.push(event);
      return false;
    }
    return true;
  }

  hide() {
    this.hidden = true;
  }

  /**
   * Shown again: the newest held frame to show (null: none), and how
   * many others to acknowledge to the preview.
   * @returns {{ newest: any, acknowledge: number }}
   */
  show() {
    const held = this.held;
    this.held = [];
    this.hidden = false;
    return { newest: held.pop() || null, acknowledge: held.length };
  }
}

module.exports = { hasPreview, unsavedFiles, holdsGenerators, Lines, startPreview, HeldFrames };
