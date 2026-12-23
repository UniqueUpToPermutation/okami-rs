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

/**
 * The brush types a scene editor may paint now: those of the painted
 * grid's sets (`paintSets`, from the helper's `paint_sets`), or null when
 * it names none (every type).
 * @param {{ voxelSets?: { name: string, kinds: string[] }[], paintSets?: string[] }} editor
 * @returns {string[] | null}
 */
function allowedKinds(editor) {
  const named = editor.paintSets || [];
  if (named.length === 0) return null;
  const sets = editor.voxelSets || [];
  return [...new Set(named.flatMap((name) => (sets.find((s) => s.name === name) || { kinds: [] }).kinds))];
}

/**
 * The palette in groups: one per brush set, under its name, each its
 * types (`paletteItems`'). The painted grid naming sets: only theirs, in
 * its order; else every set, then the types in none (name null). A type
 * in several sets is in each.
 * @param {Parameters<typeof paletteItems>[0] & { voxelSets?: { name: string, kinds: string[] }[], paintSets?: string[] }} editor
 * @param {Record<string, string>} keys @param {(file: string) => string} toSrc
 * @returns {{ set: string | null, items: ReturnType<typeof paletteItems> }[]}
 */
function paletteGroups(editor, keys, toSrc) {
  const items = paletteItems(editor, keys, toSrc);
  const sets = editor.voxelSets || [];
  const named = editor.paintSets || [];
  const of = (/** @type {string[]} */ kinds) => items.filter((item) => kinds.includes(item.kind));
  if (named.length > 0) {
    return named.map((name) => ({ set: name, items: of((sets.find((s) => s.name === name) || { kinds: [] }).kinds) }));
  }
  const groups = sets.map((s) => ({ set: /** @type {string | null} */ (s.name), items: of(s.kinds) }));
  const loose = items.filter((item) => !sets.some((s) => s.kinds.includes(item.kind)));
  if (loose.length > 0) groups.push({ set: null, items: loose });
  return groups.filter((g) => g.items.length > 0);
}

/**
 * The editor's kinds, sets and icons with content brush sets (`brush_sets`)
 * added: each set replaces one of its name, its brushes join the kinds
 * (once), their icons replace those of the same kind. Anything malformed
 * is left out.
 * @param {{ voxelKinds?: string[], voxelSets?: { name: string, kinds: string[] }[], voxelIcons: { kind: string, image: string, part?: number[] }[] }} editor
 * @param {unknown} sets @param {unknown} icons
 */
function withBrushSets(editor, sets, icons) {
  const voxelKinds = [...(editor.voxelKinds || [])];
  let voxelSets = [...(editor.voxelSets || [])];
  let voxelIcons = [...editor.voxelIcons];
  const goodSets = (Array.isArray(sets) ? sets : [])
    .filter((s) => s && typeof s.name === "string" && Array.isArray(s.kinds))
    .map((s) => ({ name: s.name, kinds: s.kinds.filter((/** @type {unknown} */ k) => typeof k === "string") }));
  for (const set of goodSets) {
    voxelSets = voxelSets.filter((s) => s.name !== set.name).concat([set]);
    for (const kind of set.kinds) if (!voxelKinds.includes(kind)) voxelKinds.push(kind);
  }
  const goodIcons = (Array.isArray(icons) ? icons : []).filter((i) => i && typeof i.kind === "string" && typeof i.image === "string");
  for (const icon of goodIcons) voxelIcons = voxelIcons.filter((i) => i.kind !== icon.kind).concat([icon]);
  return { voxelKinds, voxelSets, voxelIcons };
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

module.exports = { DIGITS, paletteItems, paletteGroups, allowedKinds, assignKey, partStyle, validPart, withBrushSets };
