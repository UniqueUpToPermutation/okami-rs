// @ts-check
// The palette's logic (paletteView.js shows it): which brush types it
// shows, and the number keys the user gives them. No `vscode` here, so the
// tests can run it.
"use strict";

const { MATERIAL_BRUSHES } = require("./sceneModel");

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
 * it names none (every type; a CSG object's are face brushes, none of these).
 * @param {{ paintBase?: string | null, voxelSets?: { name: string, kinds: string[] }[], paintSets?: string[] }} editor
 * @returns {string[] | null}
 */
function allowedKinds(editor) {
  const named = editor.paintSets || [];
  if (named.length === 0 || editor.paintBase === "csg") return null;
  const sets = editor.voxelSets || [];
  return [...new Set(named.flatMap((name) => (sets.find((s) => s.name === name) || { kinds: [] }).kinds))];
}

/**
 * What the palette shows instead of brushes, if anything: nothing
 * selected that brush mode works on (`paintBase`, from the helper's
 * `paint_sets`), or no brushes for it (`groups` empty).
 * @param {{ paintBase?: string | null, paintSets?: string[], csgMode?: string, elements?: { face?: string }[] }} editor
 * @param {{ items?: unknown[] }[]} groups
 * @returns {string | null}
 */
function paletteEmpty(editor, groups) {
  if (!editor.paintBase) return "Select a grid, a CSG object or a terrain.";
  if (editor.paintBase === "csg") {
    const faces = (editor.elements || []).filter((e) => typeof e.face === "string").length;
    if (!groups.some((g) => (g.items || []).length)) return "No face brushes: drop a material on a face, or add brush sets in Properties (Brush Sets).";
    if (editor.csgMode !== "face") return `${editor.csgMode === "vertex" ? "Vertex" : "Object"} mode. Switch to face mode (Tab) to choose the face a brush finishes. Hover a tile and press 1–9 to give it a number.`;
    return faces
      ? "A face selected: click a brush (or press its number) to finish it with it, Ctrl/Cmd-click to take its brush away."
      : "Click a face, then a brush or its number. Hover a tile and press 1–9 to give it a number.";
  }
  if (editor.paintBase === "terrain") {
    return groups.some((g) => (g.items || []).length)
      ? null
      : "A terrain: brush mode (B) sculpts it, with the tools in the viewport's toolbar. Its material has no layers to paint ([[layers]], in its generator), and nothing grows on it (Ground Cover, in Properties).";
  }
  if (editor.paintBase === "mesh") return "This mesh is in no CSG object: it has no brushes.";
  if (groups.length) return null;
  return (editor.paintSets || []).length ? "No brushes in this grid's sets (Brush Sets, in Properties)." : "The game has no brushes.";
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

/** A face brush tile's kind: a type of the game's, `type:<name>`. @param {string} name */
const typeKind = (name) => `type:${name}`;
/** A face brush tile's kind: a number of the object's palette, `brush:<number>`. @param {number} number */
const brushKind = (number) => `brush:${number}`;
/** Whether a tile's kind is a CSG object's (else a grid's brush type). @param {string} kind */
const isFaceKind = (kind) => /^(brush|type|material):/.test(kind);

/**
 * The palette for a CSG object in brush mode (csg.md §9), in groups. First
 * the set every object has, `material brushes` (`builtIn`: always there,
 * not one to add or take away): the materials of the object's own palette
 * (`brushes`, `sceneModel.csgBrushes`), each with its thumbnail (through
 * `iconFile`); dropping a material on a face adds to it. Then a group per
 * brush set the object names (`sets`; none: every set, then the types in
 * none): the object's brushes of the set's types, then the types
 * themselves, to begin another with their defaults. Last, the object's
 * brushes whose type no set shown has (set null).
 * Each tile's `kind` names its brush (`faceBrushOf`), `label` what's shown.
 * @param {{ faceTypes: { name: string, sets?: string[] }[], sets?: string[],
 *   brushes: { number: number, label: string, type: string, material: string | null }[],
 *   iconFile: (image: string) => string | null }} editor
 * @param {Record<string, string>} keys digit → tile kind (the user's numbers, face mode's keys)
 * @param {(file: string) => string} toSrc
 */
function csgGroups(editor, keys, toSrc) {
  /** @param {string} kind @param {string} label @param {string | null} image */
  const tile = (kind, label, image) => {
    const file = image === null ? null : editor.iconFile(image);
    const key = Object.keys(keys).find((digit) => keys[digit] === kind) ?? null;
    return { kind, label, image, src: file ? toSrc(file) : null, part: null, key, current: false };
  };
  const own = (/** @type {typeof editor.brushes} */ brushes) => brushes.map((b) => tile(brushKind(b.number), `${b.number}: ${b.label}`, b.material));
  const types = editor.faceTypes.filter((t) => t.name !== "material");
  const named = editor.sets || [];
  const sets = named.length ? [...new Set(named)] : [...new Set(types.flatMap((t) => t.sets || []))];
  const shown = new Set(["material"]);
  const groups = sets.map((set) => {
    const inSet = types.filter((t) => (t.sets || []).includes(set)).map((t) => t.name);
    for (const name of inSet) shown.add(name);
    return { set: /** @type {string | null} */ (set), builtIn: false, items: [...own(editor.brushes.filter((b) => inSet.includes(b.type))), ...inSet.map((name) => tile(typeKind(name), name, null))] };
  });
  const loose = named.length ? [] : types.filter((t) => !shown.has(t.name)).map((t) => tile(typeKind(t.name), t.name, null));
  const rest = [...own(editor.brushes.filter((b) => !shown.has(b.type))), ...loose];
  return [
    { set: /** @type {string | null} */ (MATERIAL_BRUSHES), builtIn: true, items: own(editor.brushes.filter((b) => b.type === "material")) },
    ...groups,
    { set: null, builtIn: false, items: rest },
  ].filter((g) => g.builtIn || g.items.length > 0);
}

/**
 * The face brush a CSG palette tile's `kind` gives a face: a number of its
 * object's palette, or a brush (`type` and properties; a material by its path, `#gen.out` if it's the scene's own,
 * `file`), or null if it names none.
 * @param {string} kind @param {string} file
 * @returns {Record<string, any> | number | null}
 */
function faceBrushOf(kind, file) {
  if (/^brush:[1-9]\d*$/.test(kind)) return Number(kind.slice(6));
  if (kind.startsWith("type:") && kind.length > 5) return { type: kind.slice(5) };
  if (kind.startsWith("material:") && kind.length > 9) {
    const path = kind.slice(9);
    return { type: "material", material: path.startsWith(`${file}#`) ? path.slice(file.length) : path };
  }
  return null;
}

/** A terrain's palette's tile for the layer `name`. @param {string} name */
const layerKind = (name) => `layer:${name}`;
/** A terrain's palette's tile for the plant `name`. @param {string} name */
const plantKind = (name) => `plant:${name}`;
/** A terrain's palette's tile for what brush `number` of its `PointBrushes` places. @param {number} number */
const placeKind = (number) => `place:${number}`;
/** The tile that asks for another prefab to place. */
const PLACE_MORE = "place:+";
/** Whether a tile's kind is a terrain's. @param {string} kind */
const isGroundKind = (kind) => /^(layer|plant|place):/.test(kind);
/** The layer a tile's `kind` is, or null. @param {string} kind */
const layerOf = (kind) => (kind.startsWith("layer:") ? kind.slice(6) : null);

/**
 * A terrain's palette: its material's layers (the helper's `paint_sets`' `layers`), in order, then
 * what grows on it (its `plants`), then the prefabs placed on it (its `placed`), and a tile to add one.
 * @param {{ groundLayers?: { name: string, image: string }[], groundPlants?: { name: string, image: string }[], groundPlaced?: { number: number, name: string, image: string }[], groundKind?: string | null, iconFile: (image: string) => string | null }} editor
 * @param {Record<string, string>} keys @param {(file: string) => string} toSrc
 */
function layerGroups(editor, keys, toSrc) {
  const tile = (/** @type {string} */ kind, /** @type {{ name: string, image: string }} */ { name, image }) => {
    const file = editor.iconFile(image);
    const key = Object.keys(keys).find((digit) => keys[digit] === kind) ?? null;
    return { kind, label: name, image, src: file ? toSrc(file) : null, part: null, key, current: editor.groundKind === kind };
  };
  const more = { kind: PLACE_MORE, label: "add prefab…", image: null, src: null, part: null, key: null, current: false, add: true };
  return [
    { set: /** @type {string | null} */ ("layers"), builtIn: false, items: (editor.groundLayers || []).map((l) => tile(layerKind(l.name), l)) },
    { set: /** @type {string | null} */ ("plants"), builtIn: false, items: (editor.groundPlants || []).map((p) => tile(plantKind(p.name), p)) },
    { set: /** @type {string | null} */ ("placed"), builtIn: false, items: [...(editor.groundPlaced || []).map((p) => tile(placeKind(p.number), p)), more] },
  ].filter((g) => g.items.length);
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

/** @param {string} text */
const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/**
 * Where the content brush `kind` is defined in the generator file `text`:
 * its tile's line (0-based) in generator `generator`'s tileset `tiles`
 * table, as `N = { name = "<kind>", ... }`; any line naming it if the
 * tables are written otherwise; the generator's header if it isn't
 * there; -1 if the generator isn't either.
 * @param {string} text @param {string | null} generator @param {string} kind
 */
function brushLine(text, generator, kind) {
  const lines = text.split(/\r?\n/);
  const gen = generator === null ? "[^.\\]]+" : escapeRegExp(generator);
  const named = new RegExp(`\\bname\\s*=\\s*"${escapeRegExp(kind)}"`);
  const tiles = new RegExp(`^\\s*\\[generators\\.${gen}\\.nodes\\.[^\\]]+\\.tiles\\]`);
  const header = new RegExp(`^\\s*\\[generators\\.${gen}[.\\]]`);
  let inTiles = false;
  let anywhere = -1;
  let first = -1;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s*\[/.test(line)) inTiles = tiles.test(line);
    if (first < 0 && header.test(line)) first = i;
    if (named.test(line)) {
      if (inTiles) return i;
      if (anywhere < 0 && first >= 0) anywhere = i;
    }
  }
  return anywhere >= 0 ? anywhere : first;
}

/**
 * A pattern finding where Rust registers the brush type `kind`:
 * `voxel_brush("kind"`, `pixel_brush_fn("kind"`, `brush_of::<..>("kind"`...
 * @param {string} kind
 */
function rustBrushPattern(kind) {
  return new RegExp(`\\b(?:voxel_|pixel_)?brush(?:_fn)?(?:_of)?\\s*(?:::<[^>]*>)?\\(\\s*"${escapeRegExp(kind)}"`);
}

/**
 * A pattern finding where Rust registers the face brush type `name`:
 * `face_brush_type::<Lamp>("name"`, `face_brush_type("name"`, or `face_brush_output`.
 * @param {string} name
 */
function rustFaceTypePattern(name) {
  return new RegExp(`\\bface_brush_(?:type|output)\\s*(?:::<[^>]*>)?\\(\\s*"${escapeRegExp(name)}"`);
}

/**
 * Where to look for the Rust brush type `kind`, best first: registered
 * with its name written out; a match arm on it (`"kind" =>`: what it
 * makes, when a loop registers several); a constant naming it; any other
 * mention outside a comment. Each pattern is multi-line (`m`).
 * @param {string} kind
 */
function rustBrushPatterns(kind) {
  const name = `"${escapeRegExp(kind)}"`;
  return [
    new RegExp(rustBrushPattern(kind).source, "m"),
    new RegExp(`${name}\\s*(?:\\|[^=]*)?=>`, "m"),
    new RegExp(`\\bconst\\s+\\w+\\s*:\\s*&(?:'static\\s+)?str\\s*=\\s*${name}`, "m"),
    new RegExp(`^(?!\\s*//).*?${name}`, "m"),
  ];
}

/**
 * A content brush set's file, and its generator and output if its name
 * says them: `rock.gen.toml#tiles.brushes`, or a file's only one,
 * `platformer/tiles.brushes.toml`. Null for a set registered in Rust
 * (`maze`). @param {string | null} set
 * @returns {{ file: string, generator: string | null, output: string | null } | null}
 */
function contentSet(set) {
  const match = /^([^#]+)#(([^.]+)\..+)$/.exec(set || "");
  if (match) return { file: match[1], generator: match[3], output: match[2] };
  return /.\.brushes\.toml$/i.test(set || "") ? { file: /** @type {string} */ (set), generator: null, output: null } : null;
}

/**
 * The number of the tile named `kind` in generator `generator`'s (null: the
 * file's only one's)
 * `tiles` tables (`3 = { name = "coin", ... }`), or null.
 * @param {string} text @param {string | null} generator @param {string} kind
 */
function brushTile(text, generator, kind) {
  const line = brushLine(text, generator, kind);
  if (line < 0) return null;
  const match = /^\s*"?(\d+)"?\s*=/.exec(text.split(/\r?\n/)[line]);
  return match ? Number(match[1]) : null;
}

module.exports = { PLACE_MORE,
  DIGITS,
  paletteItems,
  paletteGroups,
  allowedKinds,
  paletteEmpty,
  csgGroups,
  layerGroups,
  layerOf,
  isGroundKind,
  faceBrushOf,
  isFaceKind,
  assignKey,
  partStyle,
  validPart,
  withBrushSets,
  brushLine,
  brushTile,
  rustBrushPattern,
  rustBrushPatterns,
  rustFaceTypePattern,
  contentSet,
};
