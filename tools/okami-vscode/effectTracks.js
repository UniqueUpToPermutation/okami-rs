// @ts-check
// Which particle effect the Timeline shows (docs/design/particles.md,
// *Tracks*): the one open in the inspector last in front, until a scene
// editor comes in front or that inspector closes. The inspector
// (materialPanel.js) offers it and makes the Timeline's changes; the
// Timeline (timelinePanel.js) follows. No `vscode` here: tested by npm test.
"use strict";

/**
 * @typedef {object} Effect An inspector's effect; the inspector keeps it up to date.
 * @property {string} file its file's name
 * @property {string} output `embers.particles`
 * @property {string} text the file's text, as the editor has it
 * @property {any[]} tracks what its functions take (`InspectedTrack`s)
 * @property {(before: string, after: string) => void} edit change the file's text
 * @property {(which: "undo" | "redo") => void} history
 */

/** @type {{ owner: object, effect: Effect } | null} */
let shown = null;
/** @type {Set<() => void>} */
const listeners = new Set();
const changed = () => [...listeners].forEach((listener) => listener());

/** The effect shown, or null (then the scene's animations are). */
const current = () => (shown ? shown.effect : null);

/** Show `effect`, inspector `owner`'s. @param {object} owner @param {Effect} effect */
function show(owner, effect) {
  shown = { owner, effect };
  changed();
}

/** `owner`'s effect changed: shown again, if it's the one shown. @param {object} owner @param {Effect} effect */
function update(owner, effect) {
  if (shown && shown.owner === owner) show(owner, effect);
}

/** Show it no more (`owner`: only if it's that one's). @param {object} [owner] */
function leave(owner) {
  if (!shown || (owner && shown.owner !== owner)) return;
  shown = null;
  changed();
}

/** Run `listener` on every change; returns a remover. @param {() => void} listener */
function onDidChange(listener) {
  listeners.add(listener);
  return { dispose: () => void listeners.delete(listener) };
}

module.exports = { current, show, update, leave, onDidChange };
