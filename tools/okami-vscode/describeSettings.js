// @ts-check
// A project described by its app, run with `OKAMI_DESCRIBE=<what>`
// (okami-editor's `describe`), which prints one line and exits:
// - `settings`: what its modules' settings files have, `{ type: "settings",
//   settings, configs }` (sections; the files with a page), without a scene open. Project Settings asks this when no scene editor has
//   described them yet.
// - `brush_types`: its game's content brush types, `{ type: "brush_types",
//   types }`, for the inspector's tile grid (in Properties).
//
// `OKAMI_EDITOR` is set too: an app built before the describe mode
// existed starts as the scene editor's helper instead (never as the
// game), whose first line, `ready`, carries the same list; it's stopped
// once said.
"use strict";

const { spawn } = require("child_process");
const { Lines } = require("./materialPreview");

/** Building the project first can take this long, at worst. */
const TIMEOUT_MS = 10 * 60 * 1000;
/** stderr lines kept, to say why it failed. */
const STDERR_LINES = 20;

/**
 * The settings sections the program `run` describes, and its modules' pages.
 * @param {{ command: string, args: string[], cwd: string }} run how the project's app is run (helperRun)
 * @param {{ log?: (line: string) => void, timeoutMs?: number }} [options]
 * @returns {Promise<{ sections: any[], configs: any[] }>}
 */
function describeSettings(run, options = {}) {
  return describe(run, "settings", (event) => {
    if (event.type === "settings" || event.type === "ready") {
      return { sections: Array.isArray(event.settings) ? event.settings : [], configs: Array.isArray(event.configs) ? event.configs : [] };
    }
    return undefined;
  }, options);
}

/**
 * The game's content brush types the program `run` describes
 * (`OKAMI_DESCRIBE=brush_types`): `types`, `[{ name, grid, properties,
 * layer_fields }]`, each type's properties its defaults, and the project's
 * collision `layers` (`{ names, hits }`, what properties of layers offer). An app too old to say them starts as
 * the helper (its `ready`): it's asked to be built again.
 * @param {{ command: string, args: string[], cwd: string }} run
 * @param {{ log?: (line: string) => void, timeoutMs?: number }} [options]
 * @returns {Promise<{ types: any[], layers: { names: string[], hits: Record<string, string[]> } }>}
 */
function describeBrushTypes(run, options = {}) {
  return describe(run, "brush_types", (event) => {
    if (event.type === "brush_types") {
      const info = event.collision_layers;
      const layers = {
        names: info && Array.isArray(info.names) ? info.names : [],
        hits: info && info.hits && typeof info.hits === "object" ? info.hits : {},
      };
      return {
        types: Array.isArray(event.types) ? event.types : [],
        faceTypes: Array.isArray(event.face_types) ? event.face_types : [],
        layers,
      };
    }
    if (event.type === "ready") return new Error("the project's app is older than its brush types: build it again");
    return undefined;
  }, options);
}

/**
 * Run `run` with `OKAMI_DESCRIBE=what`: the first line `accept` takes
 * (not `undefined`; an `Error` rejects).
 * @param {{ command: string, args: string[], cwd: string }} run
 * @param {string} what
 * @param {(event: any) => any} accept
 * @param {{ log?: (line: string) => void, timeoutMs?: number }} [options]
 * @returns {Promise<any>}
 */
function describe(run, what, accept, { log = () => {}, timeoutMs = TIMEOUT_MS } = {}) {
  return new Promise((resolve, reject) => {
    const env = { ...process.env, OKAMI_DESCRIBE: what, OKAMI_EDITOR: `(describing ${what})` };
    // It talks to VS Code on its pipes only, as the helper does.
    delete env.OKAMI_VSCODE;
    const child = spawn(run.command, run.args, { cwd: run.cwd, env, stdio: ["pipe", "pipe", "pipe"] });
    let done = false;
    /** @type {string[]} */
    const stderr = [];
    const out = new Lines();
    const err = new Lines();
    const stop = () => {
      child.stdin.end();
      if (child.exitCode === null && child.signalCode === null) child.kill();
    };
    const timer = setTimeout(() => {
      finish(new Error(`no answer in ${Math.round(timeoutMs / 1000)} s`));
      stop();
    }, timeoutMs);
    timer.unref();
    /** @param {Error | null} error @param {any} [value] */
    const finish = (error, value) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      if (error) reject(error);
      else resolve(value);
    };
    child.stdin.on("error", () => {});
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (/** @type {string} */ chunk) => {
      for (const line of out.push(chunk)) {
        let event;
        try {
          event = JSON.parse(line);
        } catch {
          log(line);
          continue;
        }
        const taken = event && typeof event === "object" ? accept(event) : undefined;
        if (taken !== undefined) {
          if (taken instanceof Error) finish(taken);
          else finish(null, taken);
          // A helper (an older app) would run on: it's done its part.
          if (event.type === "ready") stop();
        }
      }
    });
    child.stderr.on("data", (/** @type {string} */ chunk) => {
      for (const line of err.push(chunk)) {
        log(line);
        stderr.push(line);
        if (stderr.length > STDERR_LINES) stderr.shift();
      }
    });
    child.on("error", (e) => finish(new Error(`couldn't run ${run.command}: ${e.message}`)));
    child.on("close", (code, signal) => {
      const errors = stderr.filter((line) => /^error/.test(line.trim()));
      const why = (errors.length ? errors : stderr.slice(-3)).join("\n") || `it stopped (${signal || `exit code ${code}`}) without describing them`;
      finish(new Error(why));
    });
  });
}

module.exports = { describeSettings, describeBrushTypes };
