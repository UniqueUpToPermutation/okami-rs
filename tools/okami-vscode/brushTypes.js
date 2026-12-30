// @ts-check
// The game's content brush types, per project: what the inspector's tile
// grid (in Properties) offers a tile; and its CSG face brush types
// (`faceTypes`: what a selected face's brush may be, in Properties). Asked of the project's app once
// (`OKAMI_DESCRIBE=brush_types`, describeSettings.js) and kept until the
// project's Rust changes (`forget`); after a failure, asked again only
// when a tileset is shown at least RETRY_MS later.
"use strict";

const { describeBrushTypes } = require("./describeSettings");

/** @typedef {{ name: string, grid: string, properties: Record<string, any>, layer_fields?: string[], sets?: string[] }} BrushType `sets`: a face brush type's brush sets */
/** @typedef {{ names: string[], hits: Record<string, string[]> }} Layers the project's collision layers */
/** @typedef {{ types: BrushType[], faceTypes: BrushType[], note: string | null, layers: Layers }} Known */

/** @type {Layers} */
const NO_LAYERS = { names: [], hits: {} };

/** After a failure, not asked again sooner. */
const RETRY_MS = 30 * 1000;

/**
 * @typedef {{ types: BrushType[] | null, faceTypes: BrushType[], layers: Layers, error: string | null, failedAt: number,
 *   asking: Promise<void> | null, waiting: Set<() => void> }} Entry
 */
/** @type {Map<string, Entry>} by project folder */
const byProject = new Map();

/**
 * What's known of project `dir`'s brush types: the types (none yet: a
 * `note` saying why). Asks the app if nothing is known (or it failed):
 * `changed` is called once it answers.
 * @param {string} dir
 * @param {{ command: string, args: string[], cwd: string }} run how its app is run (helperRun)
 * @param {() => void} changed
 * @param {{ log?: (line: string) => void, describe?: typeof describeBrushTypes }} [options]
 * @returns {Known}
 */
function brushTypes(dir, run, changed, { log = () => {}, describe = describeBrushTypes } = {}) {
  let entry = byProject.get(dir);
  if (!entry) {
    entry = { types: null, faceTypes: [], layers: NO_LAYERS, error: null, failedAt: 0, asking: null, waiting: new Set() };
    byProject.set(dir, entry);
  }
  if (entry.types) return { types: entry.types, faceTypes: entry.faceTypes, note: null, layers: entry.layers };
  if (entry.error && !entry.asking && Date.now() - entry.failedAt < RETRY_MS) {
    return { types: [], faceTypes: [], note: noteFor(entry.error), layers: NO_LAYERS };
  }
  entry.waiting.add(changed);
  if (!entry.asking) {
    const asked = /** @type {Entry} */ (entry);
    asked.error = null;
    asked.asking = describe(run, { log })
      .then(({ types, faceTypes, layers }) => {
        asked.types = types;
        asked.faceTypes = faceTypes || [];
        asked.layers = layers || NO_LAYERS;
      })
      .catch((/** @type {Error} */ err) => {
        asked.error = String(err && err.message ? err.message : err);
        asked.failedAt = Date.now();
        log(`brush types: ${asked.error}`);
      })
      .finally(() => {
        asked.asking = null;
        const waiting = [...asked.waiting];
        asked.waiting.clear();
        for (const f of waiting) f();
      });
  }
  return { types: [], faceTypes: [], note: "Reading the game's brush types (building the project's app if need be)…", layers: NO_LAYERS };
}

/** @param {string} error */
function noteFor(error) {
  return `The game's brush types couldn't be read: ${error}`;
}

/** Forget what's known (the app was built again: its types may have changed). @param {string} [dir] */
function forget(dir) {
  if (dir === undefined) byProject.clear();
  else byProject.delete(dir);
}

module.exports = { brushTypes, forget, RETRY_MS };
