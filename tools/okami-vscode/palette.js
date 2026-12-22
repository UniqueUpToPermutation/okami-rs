// @ts-check
// The palette's logic (paletteView.js shows it): which brush types it
// shows, and the number keys the user gives them. No `vscode` here, so the
// tests can run it.
"use strict";

/** The digits a brush can be given. */
const DIGITS = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];

/**
 * The palette for a scene editor: every brush type of the game, in its
 * order, each its picture (`src`, through `toSrc`, from the file `iconFile`
 * finds; null: it has no icon, or its picture isn't built yet, and the
 * palette draws a plain brush), the part of it shown, its key, and whether
 * it's the one being painted. Types with an icon but missing from `voxelKinds`
 * (an older helper) are shown too.
 * @param {{ voxelKinds?: string[], voxelIcons: { kind: string, image: string, part?: number[] }[], paintKind: string | null, iconFile: (image: string) => string | null }} editor
 * @param {Record<string, string>} keys digit → kind
 * @param {(file: string) => string} toSrc
 */
function paletteItems(editor, keys, toSrc) {
  const kinds = [...(editor.voxelKinds || [])];
  for (const { kind } of editor.voxelIcons) if (!kinds.includes(kind)) kinds.push(kind);
  return kinds.map((kind) => {
    const icon = editor.voxelIcons.find((i) => i.kind === kind) ?? null;
    const file = icon ? editor.iconFile(icon.image) : null;
    const key = Object.keys(keys).find((digit) => keys[digit] === kind) ?? null;
    return {
      kind,
      image: icon ? icon.image : null,
      src: file ? toSrc(file) : null,
      part: file && icon ? validPart(icon.part) : null,
      key,
      current: editor.paintKind === kind,
    };
  });
}

/** A part as four fractions (left, top, width, height), or null. @param {unknown} part */
function validPart(part) {
  if (!Array.isArray(part) || part.length !== 4 || !part.every((n) => typeof n === "number" && Number.isFinite(n))) return null;
  const [x, y, w, h] = part;
  return w > 0 && h > 0 ? [x, y, w, h] : null;
}

/**
 * `keys` with `digit` given to `kind`: taken from whatever had it, and
 * `kind`'s old digit freed. The digit `kind` has already, or `null`:
 * `kind` has none.
 * @param {Record<string, string>} keys @param {string} kind @param {string | null} digit
 * @returns {Record<string, string>}
 */
function assignKey(keys, kind, digit) {
  const had = Object.keys(keys).find((d) => keys[d] === kind) ?? null;
  /** @type {Record<string, string>} */
  const next = {};
  for (const [d, k] of Object.entries(keys)) if (k !== kind && d !== digit && DIGITS.includes(d)) next[d] = k;
  if (digit !== null && digit !== had && DIGITS.includes(digit)) next[digit] = kind;
  return next;
}

/**
 * CSS for showing `part` of a picture as a whole tile (background-size and
 * -position, in percent); all of it for null.
 * @param {number[] | null} part
 */
function partStyle(part) {
  if (!part) return { size: "contain", position: "center" };
  const [x, y, w, h] = part;
  const at = (offset, span) => (span >= 1 ? 0 : (offset / (1 - span)) * 100);
  return { size: `${100 / w}% ${100 / h}%`, position: `${at(x, w)}% ${at(y, h)}%` };
}

module.exports = { DIGITS, paletteItems, assignKey, partStyle, validPart };
