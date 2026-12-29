// @ts-check
// The scene editor's file side (docs/design/scene-editor.md), with no
// `vscode` import so `npm test` covers it: how to run a project's helper
// (its own program in editor mode, crates/okami-editor), and edits to a
// scene file's text (`.scene.toml`: `[[entity]]` tables, components as
// `[entity.Name]` subtables; animation `[[track]]`s, docs/design/timeline.md).
// Every edit of the scene's text is made here, the tracks' too (the
// Timeline view asks for them by kind): keying from Properties and the gizmo
// works whether or not the Timeline is open.
"use strict";

const path = require("path");
const pose = require("./pose");
const projects = require("./projects");

/**
 * How to run the scene editor's helper for project `dir`: its app (`cargo
 * run -p app`), or for an example project inside the okami source
 * (`crates/okami-examples/projects/<name>`) that example. Run in `dir`, with
 * `OKAMI_EDITOR` set (sceneEditor.js).
 * @param {string} dir
 * @returns {{ command: string, args: string[], cwd: string }}
 */
function helperRun(dir) {
  const okami = projects.enclosingOkami(dir);
  if (okami) {
    const rel = path.relative(okami, path.resolve(dir)).split(path.sep);
    if (rel.length === 4 && rel[0] === "crates" && rel[1] === "okami-examples" && rel[2] === "projects") {
      const manifest = path.relative(dir, path.join(okami, "Cargo.toml")).split(path.sep).join("/");
      return {
        command: "cargo",
        args: ["run", "--quiet", "--manifest-path", manifest, "-p", "okami-examples", "--", rel[3]],
        cwd: dir,
      };
    }
  }
  return { command: "cargo", args: ["run", "--quiet", "-p", "app"], cwd: dir };
}

/** `[[entity]]`, with spaces or a comment after. */
const ENTITY = /^\s*\[\[\s*entity\s*\]\]\s*(#.*)?$/;
/** Any table header: `[...]` or `[[...]]`. */
const HEADER = /^\s*\[/;

/** A table header naming a key (not an array's line, `[1.0, 0.0],`). */
const TABLE = /^\s*\[\[?\s*[A-Za-z_"'][^\]]*\]\]?\s*(#.*)?$/;
/** A component's table header: `[entity.Name]` (or deeper). */
const COMPONENT = /^\s*\[\s*entity\s*\./;

/**
 * The lines of each `[[entity]]` of `lines`: `[start, end)`, start at its
 * header, up to the next header that isn't one of its components (another
 * entity, or a generator's table: a scene file holds its generators too).
 * @param {string[]} lines @returns {[number, number][]}
 */
function entityRanges(lines) {
  const starts = lines.map((line, i) => (ENTITY.test(line) ? i : -1)).filter((i) => i >= 0);
  return starts.map((start) => {
    let end = start + 1;
    while (end < lines.length && !(TABLE.test(lines[end]) && !COMPONENT.test(lines[end]))) end++;
    // Comments just above a generator's table are its own.
    if (end < lines.length && !ENTITY.test(lines[end])) {
      while (end > start + 1 && /^\s*(#.*)?$/.test(lines[end - 1])) end--;
    }
    return [start, end];
  });
}

/**
 * A number as a scene file writes it: up to 4 decimals, no trailing zeros.
 * @param {number} x
 */
function number(x) {
  const s = String(Number(x.toFixed(4)));
  return s === "-0" ? "0" : s;
}

/**
 * The text with entity `index`'s `[entity.Transform]` changed as a gizmo
 * drag said (`moved`): its `translation`, `rotation_degrees` or `scale`,
 * whichever is given; the table made if it has none. A rotation is written
 * in degrees (`rotation_degrees`, Euler X then Y then Z) and replaces a
 * quaternion `rotation`; an even scale is written as one number. Null if
 * there is no such entity.
 * @param {string} text @param {number} index
 * @param {{ translation?: number[], rotation_degrees?: number[], scale?: number[] }} change
 * @returns {string | null}
 */
function setTransform(text, index, change) {
  /** @type {[string, string, string[]][]} key, value, keys it replaces */
  const writes = [];
  const vector = (/** @type {number[]} */ v) => `[${v.map(number).join(", ")}]`;
  if (change.translation) writes.push(["translation", vector(change.translation), []]);
  if (change.rotation_degrees) writes.push(["rotation_degrees", vector(change.rotation_degrees), ["rotation"]]);
  if (change.scale) {
    const s = change.scale.map(number);
    writes.push(["scale", s.every((v) => v === s[0]) ? s[0] : `[${s.join(", ")}]`, []]);
  }
  let lines = text.split("\n");
  for (const [key, value, replaces] of writes) {
    const next = setKey(lines, index, "Transform", key, value, replaces);
    if (!next) return null;
    lines = next;
  }
  return lines.join("\n");
}

/**
 * `text` with CSG primitive `index` resized (geometry edit's `resized`):
 * its `CsgShape`'s `shape` a `kind` (`box` or `wedge`) of `size`, its
 * `Transform`'s `translation` (its faces and the rest kept). Null if
 * there's no such entity or the kind isn't one.
 * @param {string} text @param {number} index @param {string} kind @param {number[]} size @param {number[]} translation
 * @returns {string | null}
 */
function setCsgSize(text, index, kind, size, translation) {
  if (kind !== "box" && kind !== "wedge") return null;
  const shaped = setComponentKey(text, index, "CsgShape", "shape", `{ ${kind} = { size = [${size.map(number).join(", ")}] } }`);
  return shaped === null ? null : setTransform(shaped, index, { translation });
}

/**
 * `text` with CSG primitive `index` a mesh (geometry edit reshaped it,
 * csg.md §9: the helper's `reshaped`): its `shape` set to
 * `{ mesh = { vertices, faces, names } }` on one line, and for each
 * `[new, from]` of `made` (faces a bent face split into) a
 * `faces.<new>` line with `faces.<from>`'s brush, if it has one. Null if
 * the mesh doesn't look like one or there's no such entity.
 * @param {string} text @param {number} index @param {number[][]} vertices @param {number[][]} faces
 * @param {string[]} names @param {string[][]} [made] @returns {string | null}
 */
function setCsgMesh(text, index, vertices, faces, names, made = []) {
  const point = (/** @type {any} */ v) => Array.isArray(v) && v.length === 3 && v.every(Number.isFinite);
  const loop = (/** @type {any} */ f) =>
    Array.isArray(f) && f.length >= 3 && f.every((/** @type {any} */ i) => Number.isInteger(i) && i >= 0 && i < vertices.length);
  if (!Array.isArray(vertices) || !vertices.every(point)) return null;
  if (!Array.isArray(faces) || faces.length < 4 || !faces.every(loop)) return null;
  if (!Array.isArray(names) || names.length !== faces.length || !names.every((n) => typeof n === "string" && /^[A-Za-z0-9_-]+$/.test(n))) {
    return null;
  }
  const list = (/** @type {string[]} */ xs) => `[${xs.join(", ")}]`;
  const mesh =
    `{ mesh = { vertices = ${list(vertices.map((v) => list(v.map(number))))}, ` +
    `faces = ${list(faces.map((f) => list(f.map(String))))}, names = ${list(names.map((n) => JSON.stringify(n)))} } }`;
  let out = setComponentKey(text, index, "CsgShape", "shape", mesh);
  if (out === null) return null;
  for (const pair of Array.isArray(made) ? made : []) {
    const [fresh, from] = Array.isArray(pair) ? pair : [];
    if (typeof fresh !== "string" || !/^[A-Za-z0-9_-]+$/.test(fresh) || typeof from !== "string") continue;
    const brush = faceBrush(out, index, from);
    if (brush === null || faceBrush(out, index, fresh) !== null) continue;
    out = setComponentKey(out, index, "CsgShape", `faces.${fresh}`, brush) ?? out;
  }
  return out;
}

/**
 * The brush (its TOML text, comment left off) entity `index`'s
 * `[entity.CsgShape]` gives face `name` (`faces.<name> = ...`), else null.
 * @param {string} text @param {number} index @param {string} name @returns {string | null}
 */
function faceBrush(text, index, name) {
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  const found = range && tableRange(lines, range, "CsgShape");
  if (!found) return null;
  for (let i = found[0] + 1; i < found[1]; i++) {
    const line = lines[i].match(/^\s*faces\s*\.\s*(?:"([^"]*)"|([A-Za-z0-9_-]+))\s*=/);
    if (!line || (line[1] ?? line[2]) !== name) continue;
    const written = lines.slice(i, i + valueLines(lines.slice(i, found[1]))).join("\n");
    return stripComment(written.slice(written.indexOf("=") + 1)).trim();
  }
  return null;
}

/** {@link setTransform} for a translation alone. */
function setTranslation(/** @type {string} */ text, /** @type {number} */ index, /** @type {number[]} */ xyz) {
  return setTransform(text, index, { translation: xyz });
}

/**
 * `key = value` in entity `index`'s `[entity.<table>]` (replacing the
 * line, an array running over several lines too, keeping its comment;
 * else first in the table; else the table added at the entity's end), any
 * `replaces` keys removed.
 * @param {string[]} lines @param {number} index @param {string} table @param {string} key
 * @param {string} value @param {string[]} replaces @returns {string[] | null}
 */
function setKey(lines, index, table, key, value, replaces) {
  lines = lines.slice();
  const range = entityRanges(lines)[index];
  if (!range) return null;
  const [start, end] = range;
  const line = `${key} = ${value}`;
  const found = tableRange(lines, range, table);
  if (!found) {
    // At the end of the entity, before the blank lines that part it from the next.
    let at = end;
    while (at > start + 1 && lines[at - 1].trim() === "") at--;
    lines.splice(at, 0, `[entity.${table}]`, line);
    return lines;
  }
  const tableStart = found[0] + 1;
  let tableEnd = found[1];
  /** The line holding `name =` in the table, and the last line of its value. */
  const find = (/** @type {string} */ name) => {
    for (let i = tableStart; i < tableEnd; i++) {
      if (keyOf(lines[i]) !== name) continue;
      return [i, i + valueLines(lines.slice(i, tableEnd)) - 1];
    }
    return null;
  };
  for (const old of replaces) {
    const found = find(old);
    if (found) {
      lines.splice(found[0], found[1] - found[0] + 1);
      tableEnd -= found[1] - found[0] + 1;
    }
  }
  const at = find(key);
  if (at) {
    const [i, last] = at;
    // The comment after the value (not a `#` in a string), kept.
    const written = lines.slice(i, last + 1).join("\n");
    const source = written.slice(written.indexOf("=") + 1);
    const comment = source.slice(stripComment(source).length).match(/\s*#.*$/);
    lines.splice(i, last - i + 1, line + (comment ? comment[0] : ""));
  } else {
    lines.splice(tableStart, 0, line);
  }
  return lines;
}

// ---- components ----------------------------------------------------------------------

/**
 * Entity `range`'s `[entity.<table>]`: `[header, end)`, the header's line
 * to the next table's (or the entity's end). Null if it has none.
 * @param {string[]} lines @param {[number, number]} range @param {string} table
 * @returns {[number, number] | null}
 */
function tableRange(lines, [start, end], table) {
  for (let i = start + 1; i < end; i++) {
    if (tableName(lines[i]) !== table) continue;
    let last = i + 1;
    while (last < end && !HEADER.test(lines[last])) last++;
    return [i, last];
  }
  return null;
}

/** `Transform` for a line `[entity.Transform]`, else null. @param {string} line */
function tableName(line) {
  const table = line.match(/^\s*\[\s*entity\s*\.\s*([A-Za-z_][A-Za-z0-9_]*)\s*\]\s*(#.*)?$/);
  return table ? table[1] : null;
}

/** The key of a line `key = ...` (bare or quoted), else null. @param {string} line */
function keyOf(line) {
  const bare = line.match(/^\s*([A-Za-z0-9_-]+)\s*=/);
  if (bare) return bare[1];
  const quoted = line.match(/^\s*"((?:[^"\\]|\\.)*)"\s*=/);
  return quoted ? quoted[1] : null;
}

/**
 * How many of `lines` the value starting on the first takes (an array or
 * inline table may run over several): to where its brackets close, outside
 * strings and comments. At least 1.
 * @param {string[]} lines
 */
function valueLines(lines) {
  let depth = 0;
  for (let n = 0; n < lines.length; n++) {
    const line = lines[n];
    let quote = "";
    for (let i = n === 0 ? line.indexOf("=") + 1 : 0; i < line.length; i++) {
      const c = line[i];
      if (quote) {
        if (c === "\\" && quote === '"') i++;
        else if (c === quote) quote = "";
      } else if (c === '"' || c === "'") quote = c;
      else if (c === "#") break;
      else if (c === "[" || c === "{") depth++;
      else if (c === "]" || c === "}") depth--;
    }
    if (depth <= 0) return n + 1;
  }
  return lines.length || 1;
}

/**
 * A TOML value from `source` (what follows `=`, comments allowed):
 * strings, numbers, booleans and arrays of them, as JSON values; with
 * `tables`, inline tables too (as objects: a track's keys); `undefined`
 * for anything else (an inline table without `tables`, a date, a
 * multi-line string: shown, not edited).
 * @param {string} source @param {boolean} [tables] @returns {any}
 */
function parseValue(source, tables = false) {
  let i = 0;
  const space = () => {
    for (;;) {
      while (i < source.length && /\s/.test(source[i])) i++;
      if (source[i] !== "#") return;
      while (i < source.length && source[i] !== "\n") i++;
    }
  };
  /** @returns {any} */
  const value = () => {
    space();
    const rest = source.slice(i);
    if (rest.startsWith('"'.repeat(3)) || rest.startsWith("'".repeat(3))) return undefined;
    if (source[i] === '"') {
      const m = rest.match(/^"((?:[^"\\\n]|\\.)*)"/);
      if (!m) return undefined;
      i += m[0].length;
      try {
        return JSON.parse(`"${m[1]}"`);
      } catch {
        return undefined;
      }
    }
    if (source[i] === "'") {
      const m = rest.match(/^'([^'\n]*)'/);
      if (!m) return undefined;
      i += m[0].length;
      return m[1];
    }
    if (source[i] === "[") {
      i++;
      const items = [];
      for (;;) {
        space();
        if (source[i] === "]") {
          i++;
          return items;
        }
        const item = value();
        if (item === undefined) return undefined;
        items.push(item);
        space();
        if (source[i] === ",") i++;
        else if (source[i] !== "]") return undefined;
      }
    }
    if (tables && source[i] === "{") {
      i++;
      /** @type {Record<string, any>} */
      const table = {};
      for (;;) {
        space();
        if (source[i] === "}") {
          i++;
          return table;
        }
        const key = source.slice(i).match(/^([A-Za-z0-9_-]+|"(?:[^"\\\n]|\\.)*")\s*=/);
        if (!key) return undefined;
        i += key[0].length;
        const item = value();
        if (item === undefined) return undefined;
        table[key[1].startsWith('"') ? JSON.parse(key[1]) : key[1]] = item;
        space();
        if (source[i] === ",") i++;
        else if (source[i] !== "}") return undefined;
      }
    }
    const word = rest.match(/^[^\s,\]}#]+/);
    if (!word) return undefined;
    i += word[0].length;
    if (word[0] === "true") return true;
    if (word[0] === "false") return false;
    const digits = word[0].replace(/_/g, "");
    return /^[+-]?\d+(\.\d+)?([eE][+-]?\d+)?$/.test(digits) ? Number(digits) : undefined;
  };
  const result = value();
  space();
  return i >= source.length ? result : undefined;
}

/** A value's text without the comment after it (outside strings). @param {string} source */
function stripComment(source) {
  let quote = "";
  for (let i = 0; i < source.length; i++) {
    const c = source[i];
    if (quote) {
      if (c === "\\" && quote === '"') i++;
      else if (c === quote) quote = "";
    } else if (c === '"' || c === "'") quote = c;
    else if (c === "#") return source.slice(0, i).replace(/\s+$/, "");
  }
  return source;
}

/**
 * One of an entity's values, as the Properties view gets it: `value` a
 * JSON value (undefined: only the text editor edits it), `text` as written,
 * `animated` when a track animates it (`Component.key`), `default` when
 * the file doesn't write it (`text` the component's default then).
 * @typedef {{ key: string, value?: any, text: string, animated?: boolean, default?: boolean }} Field
 */

/**
 * A component field's default, from the helper's `ready` (TOML text).
 * @typedef {{ field: string, value: string }} FieldDefault
 */

/**
 * Entity `index` as the Properties view shows it: its name, parent and
 * components, each with its values as the file has them. Null if there is
 * no such entity. A field `animated` has a track in `animation` (any:
 * `undefined`). With `defaults` (by component), the fields the file leaves
 * out are there too, `default`, in the component's order after the
 * written fields it has no default for (a mesh's paths); a `Transform`
 * that writes `rotation` (a quaternion) gets no `rotation_degrees`.
 * @param {string} text @param {number} index @param {string} [animation]
 * @param {Record<string, FieldDefault[]>} [defaults]
 * @returns {{ entity: number, name: string | null, parent: string | null,
 *   components: { name: string, fields: Field[] }[] } | null}
 */
function entityModel(text, index, animation, defaults = {}) {
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  const entity = entities(text)[index];
  if (!range || !entity) return null;
  const animated = trackFields(text, entity.name, animation);
  const components = entity.components.map((name) => {
    const found = tableRange(lines, range, name);
    /** @type {Field[]} */
    const fields = [];
    if (found) {
      for (let i = found[0] + 1; i < found[1]; ) {
        const key = keyOf(lines[i]);
        const count = key === null ? 1 : valueLines(lines.slice(i, found[1]));
        if (key !== null) {
          const written = lines.slice(i, i + count).join("\n");
          const source = written.slice(written.indexOf("=") + 1);
          // As written, without comments (an array's lines each keep their own place).
          const shown = source.split("\n").map(stripComment).join("\n").trim();
          /** @type {Field} */
          const field = { key, value: parseValue(source), text: shown };
          if (animated.has(`${name}.${key}`)) field.animated = true;
          fields.push(field);
        }
        i += count;
      }
    }
    const given = Array.isArray(defaults[name]) ? defaults[name] : [];
    if (given.length === 0) return { name, fields };
    const written = new Map(fields.map((f) => [f.key, f]));
    const has = new Set(given.map((d) => d.field));
    /** @type {Field[]} */
    const merged = fields.filter((f) => !has.has(f.key));
    for (const d of given) {
      const field = written.get(d.field);
      if (field) merged.push(field);
      else if (!(name === TRANSFORM && d.field === "rotation_degrees" && written.has("rotation"))) {
        /** @type {Field} */
        const shown = { key: d.field, value: parseValue(d.value), text: d.value, default: true };
        if (animated.has(`${name}.${d.field}`)) shown.animated = true;
        merged.push(shown);
      }
    }
    return { name, fields: merged };
  });
  return {
    entity: index,
    name: entity.name,
    parent: entity.parent,
    components,
    behaviours: behaviourInfo(text),
    runs: behaviourRuns(text, index),
  };
}

/**
 * The scene's behaviours (`[behaviours.<name>]`), in file order, each with
 * its variables (`[behaviours.<name>.variables]`: key, value as JSON, text)
 * in file order: what an entity may run, and start with its own values of.
 * @param {string} text @returns {{ name: string, variables: { key: string, value: any, text: string }[] }[]}
 */
function behaviourInfo(text) {
  /** @type {{ name: string, variables: { key: string, value: any, text: string }[] }[]} */
  const list = behaviourNames(text).map((name) => ({ name, variables: [] }));
  const lines = text.split("\n");
  /** @type {{ name: string, variables: { key: string, value: any, text: string }[] } | null} */
  let into = null;
  for (let i = 0; i < lines.length; i++) {
    const header = /^\s*\[\s*behaviours\s*\.\s*("([^"]*)"|'([^']*)'|[A-Za-z0-9_-]+)\s*\.\s*variables\s*\]/.exec(lines[i]);
    if (header) {
      const name = header[2] ?? header[3] ?? header[1];
      into = list.find((b) => b.name === name) ?? null;
      continue;
    }
    if (HEADER.test(lines[i])) {
      into = null;
      continue;
    }
    const key = into && keyOf(lines[i]);
    if (!into || key === null) continue;
    const count = valueLines(lines.slice(i));
    const source = lines.slice(i, i + count).join("\n");
    const written = stripComment(source.slice(source.indexOf("=") + 1)).trim();
    into.variables.push({ key, value: parseValue(written), text: written });
    i += count - 1;
  }
  return list;
}

/**
 * The behaviours entity `index` runs, from its `[entity.Behaviour]`:
 * `run = [{ graph = "<name>", <variable> = <value> }, …]`, or one written
 * as the table itself (`graph = "<name>"`, values beside it). Each as
 * `{ graph, values }`. Null when it has no such table, or it isn't
 * readable here (then only its text is shown).
 * @param {string} text @param {number} index @returns {{ graph: string, values: Record<string, any> }[] | null}
 */
function behaviourRuns(text, index) {
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  const found = range && tableRange(lines, range, "Behaviour");
  if (!found) return null;
  /** @type {Record<string, any>} */
  const table = {};
  for (let i = found[0] + 1; i < found[1]; ) {
    const key = keyOf(lines[i]);
    const count = key === null ? 1 : valueLines(lines.slice(i, found[1]));
    if (key !== null) {
      const source = lines.slice(i, i + count).join("\n");
      const value = parseValue(source.slice(source.indexOf("=") + 1), true);
      if (value === undefined) return null;
      table[key] = value;
    }
    i += count;
  }
  /** @param {any} item */
  const run = (item) => {
    if (!item || typeof item !== "object" || Array.isArray(item) || typeof item.graph !== "string") return null;
    const { graph, ...values } = item;
    return { graph, values };
  };
  if ("run" in table) {
    if (!Array.isArray(table.run) || Object.keys(table).length !== 1) return null;
    const runs = table.run.map(run);
    return runs.includes(null) ? null : /** @type {{ graph: string, values: Record<string, any> }[]} */ (runs);
  }
  if (Object.keys(table).length === 0) return [];
  const one = run(table);
  return one ? [one] : null;
}

/**
 * `text` with entity `index` running `runs` (each `{ graph, values }`):
 * its `[entity.Behaviour]` (added if it has none) becomes `run = [ … ]`,
 * one behaviour a line. Null if no such entity, or a value can't be
 * written.
 * @param {string} text @param {number} index @param {{ graph: string, values?: Record<string, any> }[]} runs
 * @returns {string | null}
 */
function setBehaviours(text, index, runs) {
  if (!Array.isArray(runs)) return null;
  const key = (/** @type {string} */ k) => (/^[A-Za-z0-9_-]+$/.test(k) ? k : JSON.stringify(k));
  const info = behaviourInfo(text);
  /** @type {string[]} */
  const items = [];
  for (const r of runs) {
    if (!r || typeof r.graph !== "string") return null;
    const parts = [`graph = ${JSON.stringify(r.graph)}`];
    const variables = info.find((b) => b.name === r.graph)?.variables ?? [];
    for (const [k, v] of Object.entries(r.values || {})) {
      // Written like the graph's starting value (2.0 if it's 1.0).
      const value = formatValue(v, variables.find((x) => x.key === k)?.text ?? "");
      if (value === null) return null;
      parts.push(`${key(k)} = ${value}`);
    }
    items.push(`  { ${parts.join(", ")} },`);
  }
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  if (!range) return null;
  // Whatever the table held besides `run` (a single behaviour's form) goes.
  const found = tableRange(lines, range, "Behaviour");
  /** @type {string[]} */
  const others = [];
  if (found) {
    for (let i = found[0] + 1; i < found[1]; i++) {
      const k = keyOf(lines[i]);
      if (k !== null && k !== "run") others.push(k);
    }
  }
  const value = items.length ? `[\n${items.join("\n")}\n]` : "[]";
  const after = setKey(lines, index, "Behaviour", "run", value, others);
  return after ? after.join("\n") : null;
}

/**
 * The scene's behaviours' names (`[behaviours.<name>]` and its subtables'
 * headers), in file order, once each: what an entity's `Behaviour.graph`
 * may name.
 * @param {string} text @returns {string[]}
 */
function behaviourNames(text) {
  /** @type {string[]} */
  const names = [];
  for (const line of text.split("\n")) {
    const found = /^\s*\[\s*behaviours\s*\.\s*("([^"]*)"|'([^']*)'|[A-Za-z0-9_-]+)/.exec(line);
    if (!found) continue;
    const name = found[2] ?? found[3] ?? found[1];
    if (!names.includes(name)) names.push(name);
  }
  return names;
}

/**
 * A JSON value as TOML text, written the way `like` (the text it replaces)
 * was: numbers written with a decimal point stay floats (`1.0`), whole
 * numbers stay whole. Null for what TOML can't hold here.
 * @param {any} value @param {string} [like] @returns {string | null}
 */
function formatValue(value, like = "") {
  const floats = /[.eE]/.test(like.replace(/"[^"]*"|'[^']*'/g, ""));
  /** @returns {string | null} */
  const format = (/** @type {any} */ v) => {
    if (typeof v === "boolean") return String(v);
    if (typeof v === "string") return JSON.stringify(v);
    if (typeof v === "number") {
      if (!Number.isFinite(v)) return null;
      const n = number(v);
      return floats && !/[.e]/.test(n) ? `${n}.0` : n;
    }
    if (Array.isArray(v)) {
      const items = v.map(format);
      return items.includes(null) ? null : `[${items.join(", ")}]`;
    }
    return null;
  };
  return format(value);
}

/**
 * `text` with `key = value` (TOML text) in entity `index`'s component
 * `component` (the table added if it has none). Null if no such entity.
 * @param {string} text @param {number} index @param {string} component @param {string} key
 * @param {string} value @returns {string | null}
 */
function setComponentKey(text, index, component, key, value) {
  const lines = setKey(text.split("\n"), index, component, key, value, []);
  return lines ? lines.join("\n") : null;
}

/**
 * `text` with entity `index`'s grid as the painting tool left it (the
 * helper's `voxels_painted`): its `palette` (an inline table's text) and
 * `cells` (base64), the rest of its `[entity.<component>]` (`VoxelGrid` or
 * `PixelGrid`) kept. Null if either doesn't look like what the helper
 * writes, the component is neither, or there's no entity.
 * @param {string} text @param {number} index @param {string} palette @param {string} cells @param {string} [component]
 * @returns {string | null}
 */
function setVoxels(text, index, palette, cells, component = "VoxelGrid") {
  if (component !== "VoxelGrid" && component !== "PixelGrid") return null;
  if (typeof palette !== "string" || !/^\{[^\n]*\}$/.test(palette.trim())) return null;
  if (typeof cells !== "string" || !/^[A-Za-z0-9+/=]*$/.test(cells)) return null;
  const withPalette = setComponentKey(text, index, component, "palette", palette.trim());
  return withPalette === null ? null : setComponentKey(withPalette, index, component, "cells", JSON.stringify(cells));
}

/**
 * `text` without `key` in entity `index`'s component `component` (its
 * default then, or what the project says: a mask's row of the collision
 * matrix). The text as it is if the key isn't there; null if no such entity.
 * @param {string} text @param {number} index @param {string} component @param {string} key
 * @returns {string | null}
 */
function removeComponentKey(text, index, component, key) {
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  if (!range) return null;
  const found = tableRange(lines, range, component);
  if (!found) return text;
  for (let i = found[0] + 1; i < found[1]; i++) {
    if (keyOf(lines[i]) !== key) continue;
    lines.splice(i, valueLines(lines.slice(i, found[1])));
    return lines.join("\n");
  }
  return text;
}

/**
 * `text` with `[entity.<component>]` added to entity `index`, at its end:
 * empty, or with `body`'s `key = value` lines (a copy of a component as a
 * brush made it). Null if no such entity, or it has one.
 * @param {string} text @param {number} index @param {string} component @param {string} [body] @returns {string | null}
 */
function addComponent(text, index, component, body = "") {
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(component)) return null;
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  if (!range || tableRange(lines, range, component)) return null;
  let at = range[1];
  while (at > range[0] + 1 && lines[at - 1].trim() === "") at--;
  lines.splice(at, 0, `[entity.${component}]`, ...body.split("\n").filter((l) => l.trim() !== ""));
  return lines.join("\n");
}

/**
 * `text` without entity `index`'s component `component` (its table: the
 * header to the next one). Null if it has none.
 * @param {string} text @param {number} index @param {string} component @returns {string | null}
 */
function removeComponent(text, index, component) {
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  const found = range && tableRange(lines, range, component);
  if (!found) return null;
  let [from, to] = found;
  // Its blank lines at the end stay (they part this entity from the next).
  while (to > from + 1 && lines[to - 1].trim() === "") to--;
  lines.splice(from, to - from);
  // Its tracks go with it.
  const name = entities(text)[index].name;
  return (name === null ? lines : dropTracksOf(lines, name, component)).join("\n");
}

/**
 * The helper's collision layers (`{ names, hits }`), checked.
 * @param {any} info @returns {{ names: string[], hits: Record<string, string[]> }}
 */
function layersInfo(info) {
  const names = info && Array.isArray(info.names) ? info.names.filter((/** @type {any} */ n) => typeof n === "string") : [];
  const hits = info && info.hits && typeof info.hits === "object" ? info.hits : {};
  return { names, hits };
}

/**
 * `model` with each field of collision layers (`layerFields`, by
 * component) carrying the project's layers as `layers`, for checkboxes;
 * one the file leaves out (a `mask`: the matrix's) added, as a default.
 * @template {{ components: { name: string, fields: any[] }[] }} M
 * @param {M} model @param {Record<string, string[]>} layerFields
 * @param {{ names: string[], hits: Record<string, string[]> }} layers @returns {M}
 */
function withLayers(model, layerFields, layers) {
  const components = model.components.map((component) => {
    const keys = layerFields[component.name];
    if (!Array.isArray(keys) || keys.length === 0) return component;
    const fields = component.fields.map((field) => (keys.includes(field.key) ? { ...field, layers } : field));
    for (const key of keys) {
      if (!fields.some((f) => f.key === key)) fields.push({ key, value: null, text: "", default: true, layers });
    }
    return { ...component, fields };
  });
  return { ...model, components };
}

// ---- entities -------------------------------------------------------------------------

/**
 * A string value on a line `key = "..."` (or `'...'`), else undefined.
 * @param {string} line @param {string} key @returns {string | undefined}
 */
function stringValue(line, key) {
  const basic = line.match(new RegExp(`^\\s*${key}\\s*=\\s*"((?:[^"\\\\]|\\\\.)*)"`));
  if (basic) {
    try {
      return JSON.parse(`"${basic[1]}"`);
    } catch {
      return basic[1];
    }
  }
  const literal = line.match(new RegExp(`^\\s*${key}\\s*=\\s*'([^']*)'`));
  return literal ? literal[1] : undefined;
}

/**
 * The lines of entity `range` before its first component table: where
 * `name` and `parent` are. `[start + 1, end)`.
 * @param {string[]} lines @param {[number, number]} range @returns {[number, number]}
 */
function headOf(lines, [start, end]) {
  let at = start + 1;
  while (at < end && !HEADER.test(lines[at])) at++;
  return [start + 1, at];
}

/**
 * @typedef {{ index: number, name: string | null, parent: string | null, components: string[] }} SceneEntity
 */

/**
 * The entities of a scene file, in file order: name, parent (by name),
 * component names (its `[entity.X]` tables).
 * @param {string} text @returns {SceneEntity[]}
 */
function entities(text) {
  const lines = text.split("\n");
  return entityRanges(lines).map((range, index) => {
    const [from, to] = headOf(lines, range);
    /** @type {string | null} */
    let name = null;
    /** @type {string | null} */
    let parent = null;
    for (let i = from; i < to; i++) {
      name = stringValue(lines[i], "name") ?? name;
      parent = stringValue(lines[i], "parent") ?? parent;
    }
    /** @type {string[]} */
    const components = [];
    for (let i = to; i < range[1]; i++) {
      const table = lines[i].match(/^\s*\[\s*entity\s*\.\s*([A-Za-z_][A-Za-z0-9_]*)\s*\]/);
      if (table && !components.includes(table[1])) components.push(table[1]);
    }
    return { index, name, parent, components };
  });
}

/**
 * Each entity's children (indices), and the roots: an entity whose parent
 * names no entity is a root (the file is wrong; the tree still shows it).
 * @param {SceneEntity[]} list @returns {{ roots: number[], children: Map<number, number[]> }}
 */
function hierarchy(list) {
  /** @type {Map<number, number[]>} */
  const children = new Map();
  /** @type {number[]} */
  const roots = [];
  for (const entity of list) {
    const parent = entity.parent === null ? undefined : list.find((e) => e.name === entity.parent);
    if (!parent || parent.index === entity.index) {
      roots.push(entity.index);
      continue;
    }
    const siblings = children.get(parent.index) || [];
    siblings.push(entity.index);
    children.set(parent.index, siblings);
  }
  return { roots, children };
}

/**
 * Entity `index` and every entity under it.
 * @param {SceneEntity[]} list @param {number} index @returns {Set<number>}
 */
function subtree(list, index) {
  const { children } = hierarchy(list);
  const found = new Set([index]);
  const stack = [index];
  while (stack.length) {
    for (const child of children.get(/** @type {number} */ (stack.pop())) || []) {
      if (!found.has(child)) {
        found.add(child);
        stack.push(child);
      }
    }
  }
  return found;
}

/**
 * A name no entity has: `base`, else `base 2`, `base 3`, ….
 * @param {SceneEntity[]} list @param {string} base
 */
function uniqueName(list, base) {
  const taken = new Set(list.map((e) => e.name));
  if (!taken.has(base)) return base;
  for (let n = 2; ; n++) if (!taken.has(`${base} ${n}`)) return `${base} ${n}`;
}

/** @param {string} key @param {string} value: a `key = "value"` line. */
const line = (key, value) => `${key} = ${JSON.stringify(value)}`;

/**
 * Set (or with `null` remove) the `key` line of entity `index`'s head.
 * @param {string[]} lines @param {number} index @param {"name" | "parent"} key @param {string | null} value
 */
function setHeadKey(lines, index, key, value) {
  const range = entityRanges(lines)[index];
  const [from, to] = headOf(lines, range);
  const at = lines.slice(from, to).findIndex((l) => new RegExp(`^\\s*${key}\\s*=`).test(l));
  if (at >= 0) {
    if (value === null) lines.splice(from + at, 1);
    else lines[from + at] = line(key, value);
  } else if (value !== null) {
    // `name` first under the header, `parent` after the name.
    const name = lines.slice(from, to).findIndex((l) => /^\s*name\s*=/.test(l));
    lines.splice(key === "parent" && name >= 0 ? from + name + 1 : from, 0, line(key, value));
  }
}

/**
 * `text` with a new entity at its end (a child of entity `parent`, or a
 * root): the text and the new entity's index. A parent without a name is
 * given one (parents are named).
 * @param {string} text @param {number | null} parent @param {string} [base]
 * @returns {{ text: string, index: number }}
 */
function addEntity(text, parent, base = "entity") {
  let list = entities(text);
  let lines = text.split("\n");
  /** @type {string | null} */
  let parentName = null;
  if (parent !== null && list[parent]) {
    parentName = list[parent].name;
    if (parentName === null) {
      parentName = uniqueName(list, "entity");
      setHeadKey(lines, parent, "name", parentName);
      list = entities(lines.join("\n"));
    }
  }
  while (lines.length && lines[lines.length - 1].trim() === "") lines.pop();
  const added = ["[[entity]]", line("name", uniqueName(list, base))];
  if (parentName !== null) added.push(line("parent", parentName));
  lines = [...lines, ...(lines.length ? [""] : []), ...added, ""];
  return { text: lines.join("\n"), index: list.length };
}

/**
 * `text` without entity `index` (or each of several) and everything under
 * it, and their tracks.
 * @param {string} text @param {number | number[]} index
 */
function deleteEntity(text, index) {
  const list = entities(text);
  const indices = (Array.isArray(index) ? index : [index]).filter((i) => list[i]);
  if (!indices.length) return text;
  /** @type {Set<number>} */
  const gone = new Set();
  for (const i of indices) for (const n of subtree(list, i)) gone.add(n);
  const lines = text.split("\n");
  const ranges = entityRanges(lines);
  let keep = lines.filter((_, i) => !ranges.some(([start, end], n) => gone.has(n) && i >= start && i < end));
  for (const n of gone) {
    const name = list[n].name;
    if (name !== null) keep = dropTracksOf(keep, name);
  }
  return keep.join("\n");
}

/**
 * `text` with entity `index` named `name`, and the entities under it and
 * its tracks pointing at the new name. `null` if the name is empty or
 * another's.
 * @param {string} text @param {number} index @param {string} name
 * @returns {string | null}
 */
function renameEntity(text, index, name) {
  const list = entities(text);
  const entity = list[index];
  name = name.trim();
  if (!entity || !name || list.some((e) => e.index !== index && e.name === name)) return null;
  const lines = text.split("\n");
  setHeadKey(lines, index, "name", name);
  if (entity.name !== null) {
    for (const child of list.filter((e) => e.parent === entity.name)) setHeadKey(lines, child.index, "parent", name);
    for (const track of trackList(lines)) {
      if (track.entity === entity.name) setTableLine(lines, track.range, "entity", JSON.stringify(name));
    }
  }
  return lines.join("\n");
}

/**
 * `text` with entity `index` moved under entity `parent` (`null`: to the
 * top). `null` if that would put it under itself. A parent without a name
 * is given one.
 * @param {string} text @param {number} index @param {number | null} parent
 * @returns {string | null}
 */
function reparentEntity(text, index, parent) {
  let list = entities(text);
  if (!list[index] || (parent !== null && (!list[parent] || subtree(list, index).has(parent)))) return null;
  const lines = text.split("\n");
  /** @type {string | null} */
  let parentName = null;
  if (parent !== null) {
    parentName = list[parent].name;
    if (parentName === null) {
      parentName = uniqueName(list, "entity");
      setHeadKey(lines, parent, "name", parentName);
      list = entities(lines.join("\n"));
    }
  }
  setHeadKey(lines, index, "parent", parentName);
  return lines.join("\n");
}

// ---- copy and paste -----------------------------------------------------------------------
//
// What's copied is the entities' own text (`[[entity]]` tables and their
// components), so it pastes into another scene, or a text editor, as it is.
// Tracks and state machines naming them stay behind.

/**
 * The text of entity `index` (or of each of several) and everything under
 * it, in file order (a copied entity keeps its `parent`: where a paste with
 * nothing selected puts it). `null` if there's no such entity.
 * @param {string} text @param {number | number[]} index @returns {string | null}
 */
function copyEntities(text, index) {
  const list = entities(text);
  const indices = (Array.isArray(index) ? index : [index]).filter((i) => list[i]);
  if (!indices.length) return null;
  /** @type {Set<number>} */
  const taken = new Set();
  for (const i of indices) for (const n of subtree(list, i)) taken.add(n);
  const lines = text.split("\n");
  /** @type {string[]} */
  const blocks = [];
  entityRanges(lines).forEach(([start, end], n) => {
    if (!taken.has(n)) return;
    const block = lines.slice(start, end);
    while (block.length && block[block.length - 1].trim() === "") block.pop();
    blocks.push(block.join("\n"));
  });
  return `${blocks.join("\n\n")}\n`;
}

/**
 * `text` with the entities of `clip` (copied by `copyEntities`, or any
 * `[[entity]]` tables) added at its end: each renamed if its name is taken
 * (`cube` → `cube 2`, `cube 2` → `cube 3`), their parents following. The
 * top ones go under entity `parent` (`null`: the top); `undefined` keeps
 * the parent they name if this scene has it, else the top. The text, the
 * first top one's index and every top one's, or an error.
 * @param {string} text @param {string} clip @param {number | null | undefined} parent
 * @returns {{ text: string, index: number, tops: number[] } | { error: string }}
 */
function pasteEntities(text, clip, parent) {
  const pasted = clip.replace(/\r\n?/g, "\n").split("\n");
  const ranges = entityRanges(pasted);
  const inside = (/** @type {number} */ i) => ranges.some(([start, end]) => i >= start && i < end);
  if (!ranges.length || pasted.some((l, i) => !inside(i) && !/^\s*(#.*)?$/.test(l))) {
    return { error: "The clipboard doesn't hold entities: copy one in a scene editor or the Scene panel first." };
  }
  let list = entities(text);
  let lines = text.split("\n");
  /** @type {string | null | undefined} the name the top ones go under */
  let under;
  if (parent !== undefined && parent !== null) {
    if (!list[parent]) return { error: "The entity to paste under is gone." };
    under = list[parent].name;
    if (under === null) {
      under = uniqueName(list, "entity");
      setHeadKey(lines, parent, "name", under);
      list = entities(lines.join("\n"));
    }
  } else if (parent === null) {
    under = null;
  }
  const copied = entities(pasted.join("\n"));
  const names = new Set(copied.map((e) => e.name).filter((n) => n !== null));
  /** @type {SceneEntity[]} names taken so far: the scene's and those given */
  const taken = [...list];
  /** @type {Map<string, string>} */
  const renamed = new Map();
  for (const entity of copied) {
    if (entity.name === null) continue;
    const name = uniqueName(taken, entity.name.replace(/ \d+$/, "") || entity.name);
    renamed.set(entity.name, name);
    taken.push({ index: -1, name, parent: null, components: [] });
  }
  const has = (/** @type {string} */ name) => list.some((e) => e.name === name);
  for (const entity of copied) {
    const top = entity.parent === null || !names.has(entity.parent);
    const to =
      !top ? renamed.get(/** @type {string} */ (entity.parent)) ?? null
      : under !== undefined ? under
      : entity.parent !== null && has(entity.parent) ? entity.parent
      : null;
    if (entity.name !== null) setHeadKey(pasted, entity.index, "name", /** @type {string} */ (renamed.get(entity.name)));
    setHeadKey(pasted, entity.index, "parent", to);
  }
  const tops = copied.filter((e) => e.parent === null || !names.has(e.parent));
  const first = tops[0] || copied[0];
  // The entities alone (the renames moved lines: their ranges again).
  const blocks = entityRanges(pasted).map(([start, end]) => {
    const block = pasted.slice(start, end);
    while (block.length && block[block.length - 1].trim() === "") block.pop();
    return block.join("\n");
  });
  while (lines.length && lines[lines.length - 1].trim() === "") lines.pop();
  lines = [...lines, ...(lines.length ? [""] : []), blocks.join("\n\n"), ""];
  return { text: lines.join("\n"), index: list.length + first.index, tops: tops.map((e) => list.length + e.index) };
}

// ---- animations ---------------------------------------------------------------------------
//
// A scene's `[[animation]]`s (a name, a length, looping, autoplay), its
// `[[track]]`s (each in an animation: `animation`, default "main") and its
// `[timeline]` (`fps`, what the Timeline snaps to): docs/design/timeline.md.

/** `[[track]]`, with spaces or a comment after. */
const TRACK = /^\s*\[\[\s*track\s*\]\]\s*(#.*)?$/;
/** `[[animation]]`, likewise. */
const ANIMATION = /^\s*\[\[\s*animation\s*\]\]\s*(#.*)?$/;
/** `[timeline]`, likewise. */
const TIMELINE = /^\s*\[\s*timeline\s*\]\s*(#.*)?$/;
/** The animation a track without `animation` is in. */
const MAIN = "main";
/** A `[[machine]]`, `[[state]]` or `[[transition]]` table's header (docs/design/state-machines.md). */
const MACHINE = /^\s*\[\[\s*machine\s*\]\]\s*(#.*)?$/;
const STATE = /^\s*\[\[\s*state\s*\]\]\s*(#.*)?$/;
const TRANSITION = /^\s*\[\[\s*transition\s*\]\]\s*(#.*)?$/;
/** A transition's `from` for any state. */
const ANY = "*";
/** The frame rate when the file says none. */
const DEFAULT_FPS = 24;
/** Two keys this close (seconds) are at one time. */
const SAME_TIME = 1e-4;

/**
 * The lines of each table `header` matches: `[start, end)`, its header to
 * the next table's, the blank lines and comments before that left out.
 * @param {string[]} lines @param {RegExp} header @returns {[number, number][]}
 */
function tableRanges(lines, header) {
  const starts = lines.map((line, i) => (header.test(line) ? i : -1)).filter((i) => i >= 0);
  return starts.map((start) => {
    let end = start + 1;
    while (end < lines.length && !TABLE.test(lines[end])) end++;
    while (end > start + 1 && /^\s*(#.*)?$/.test(lines[end - 1])) end--;
    return [start, end];
  });
}

/**
 * Each `key = value` of a table's lines `[start, end)` (its header at
 * `start`): the key, its value (inline tables read), its lines.
 * @param {string[]} lines @param {[number, number]} range
 * @returns {{ key: string, value: any, at: [number, number] }[]}
 */
function tableEntries(lines, [start, end]) {
  const out = [];
  for (let i = start + 1; i < end; ) {
    const key = keyOf(lines[i]);
    const count = key === null ? 1 : valueLines(lines.slice(i, end));
    if (key !== null) {
      const written = lines.slice(i, i + count).join("\n");
      out.push({ key, value: parseValue(written.slice(written.indexOf("=") + 1), true), at: /** @type {[number, number]} */ ([i, i + count]) });
    }
    i += count;
  }
  return out;
}

/**
 * A track's key: seconds; a field's `value` (a number or 1–4 numbers), or
 * the `Transform` parts keyed then (a `Transform` track: `translation`,
 * `rotation_degrees`, `scale`); how it goes on to the next (absent:
 * `bezier`).
 * @typedef {{ time: number, value?: number | number[] | boolean, translation?: number[], rotation_degrees?: number[],
 *   scale?: number | number[], interpolation?: string }} TrackKey
 */

/** A `Transform` track's parts, in the order keys write them. */
const POSE_PARTS = ["translation", "rotation_degrees", "scale"];
/** The field of a track animating a whole `Transform`. */
const TRANSFORM = "Transform";

/**
 * One `[[track]]` as written: `keys` null when they aren't readable here
 * (the Timeline shows why), `keysAt` the lines of its `keys = [...]`.
 * @typedef {{ index: number, range: [number, number], animation: string, entity: string | null,
 *   field: string | null, keys: TrackKey[] | null, keysAt: [number, number] | null }} SceneTrack
 */

/** @param {any} v: a number, a list of 1–4 numbers, or true or false. */
const isValue = (v) =>
  typeof v === "boolean" ||
  (typeof v === "number" && Number.isFinite(v)) ||
  (Array.isArray(v) && v.length >= 1 && v.length <= 4 && v.every((x) => typeof x === "number" && Number.isFinite(x)));

/** @param {any} v: 3 numbers. */
const isThree = (v) => isValue(v) && Array.isArray(v) && v.length === 3;

/** @param {string} part @param {any} v: a value part `part` can have. */
const isPart = (part, v) => (part === "scale" ? isValue(v) && [0, 3].includes(shapeOf(v)) : isThree(v));

/** @param {any} key @returns {key is TrackKey} */
const isKey = (key) => {
  if (key === null || typeof key !== "object" || Array.isArray(key)) return false;
  if (typeof key.time !== "number" || !Number.isFinite(key.time)) return false;
  if (key.interpolation !== undefined && typeof key.interpolation !== "string") return false;
  const parts = POSE_PARTS.filter((p) => key[p] !== undefined);
  if (key.value !== undefined) return parts.length === 0 && isValue(key.value);
  return parts.length > 0 && parts.every((p) => isPart(p, key[p]));
};

/**
 * The tracks of `lines`, in file order (the Timeline's indices).
 * @param {string[]} lines @returns {SceneTrack[]}
 */
function trackList(lines) {
  return tableRanges(lines, TRACK).map((range, index) => {
    /** @type {SceneTrack} */
    const track = { index, range, animation: MAIN, entity: null, field: null, keys: null, keysAt: null };
    for (const { key, value, at } of tableEntries(lines, range)) {
      if (key === "animation" && typeof value === "string") track.animation = value;
      if (key === "entity" && typeof value === "string") track.entity = value;
      if (key === "field" && typeof value === "string") track.field = value;
      if (key === "keys") {
        track.keysAt = at;
        track.keys = Array.isArray(value) && value.every(isKey) ? value : null;
      }
    }
    return track;
  });
}

/** The tracks of a scene file's text. @param {string} text */
function tracks(text) {
  return trackList(text.split("\n"));
}

/**
 * An `[[animation]]` as written (`declared` false: only tracks name it).
 * @typedef {{ name: string, length: number | null, loop: boolean, autoplay: boolean,
 *   range: [number, number] | null }} SceneAnimation
 */

/**
 * The animations: those declared, in file order, then those only tracks
 * name (with the defaults).
 * @param {string[]} lines @returns {SceneAnimation[]}
 */
function animationList(lines) {
  /** @type {SceneAnimation[]} */
  const list = tableRanges(lines, ANIMATION).map((range) => {
    /** @type {SceneAnimation} */
    const animation = { name: "", length: null, loop: false, autoplay: true, range };
    for (const { key, value } of tableEntries(lines, range)) {
      if (key === "name" && typeof value === "string") animation.name = value;
      if (key === "length" && typeof value === "number") animation.length = value;
      if (key === "loop" && typeof value === "boolean") animation.loop = value;
      if (key === "autoplay" && typeof value === "boolean") animation.autoplay = value;
    }
    return animation;
  });
  for (const track of trackList(lines)) {
    if (!list.some((a) => a.name === track.animation)) {
      list.push({ name: track.animation, length: null, loop: false, autoplay: true, range: null });
    }
  }
  return list;
}

/** The animations of a scene file's text. @param {string} text */
function animations(text) {
  return animationList(text.split("\n"));
}

/** The `[timeline]`'s frame rate (24 when it has none). @param {string} text */
function fps(text) {
  const lines = text.split("\n");
  const range = tableRanges(lines, TIMELINE)[0];
  const entry = range && tableEntries(lines, range).find((e) => e.key === "fps");
  return entry && typeof entry.value === "number" && entry.value > 0 ? entry.value : DEFAULT_FPS;
}

/**
 * The fields (`Component.field`) entity `name`'s tracks animate in
 * `animation` (every animation: `undefined`).
 * @param {string} text @param {string | null} name @param {string} [animation] @returns {Set<string>}
 */
function trackFields(text, name, animation) {
  const fields = new Set();
  if (name === null) return fields;
  for (const track of tracks(text)) {
    if (track.entity !== name || !track.field || (animation !== undefined && track.animation !== animation)) continue;
    if (track.field !== TRANSFORM) {
      fields.add(track.field);
      continue;
    }
    // A Transform track: each part some key has.
    for (const part of POSE_PARTS) {
      if ((track.keys || []).some((k) => /** @type {any} */ (k)[part] !== undefined)) fields.add(`${TRANSFORM}.${part}`);
    }
  }
  return fields;
}

/**
 * Euler degrees `d` written as near `reference` as they can be: of the two
 * ways to write a rotation (`[x, y, z]` and `[x + 180, 180 - y, z + 180]`),
 * the nearer, each angle whole turns from the reference's. So a key added
 * between rotation keys turns from them the way they do (at most 180° an
 * axis), as okami-animation's `degrees_near`.
 * @param {number[]} d @param {number[]} reference @returns {number[]}
 */
function nearDegrees(d, reference) {
  const fit = (/** @type {number[]} */ e) => e.map((a, i) => a + Math.round((reference[i] - a) / 360) * 360);
  const one = fit(d);
  const other = fit([d[0] + 180, 180 - d[1], d[2] + 180]);
  const off = (/** @type {number[]} */ e) => e.reduce((sum, a, i) => sum + Math.abs(a - reference[i]), 0);
  // Rounded as values are written, so a turn shows as a whole number.
  return (off(other) < off(one) ? other : one).map((a) => Math.round(a * 1e4) / 1e4);
}

/** A list's length, 0 for a number, -1 for true or false. @param {number | number[] | boolean} v */
const shapeOf = (v) => (typeof v === "boolean" ? -1 : Array.isArray(v) ? v.length : 0);

/**
 * `value` in the shape `n` (`shapeOf`'s): a number spread
 * into a list, a list of equal numbers made one. Null if it can't be.
 * @param {number | number[] | boolean} value @param {number} n @returns {number | number[] | boolean | null}
 */
function fitShape(value, n) {
  if (shapeOf(value) === n) return value;
  if (typeof value === "boolean" || n < 0) return null;
  if (!Array.isArray(value)) return n >= 1 ? Array(n).fill(value) : value;
  if (n === 0 && value.every((x) => x === value[0])) return value[0];
  return null;
}

/** A track's `keys = [...]`: one key a line. @param {TrackKey[]} keys @returns {string[]} */
function keysText(keys) {
  const one = (/** @type {TrackKey} */ k) => {
    const interpolation = k.interpolation === undefined ? "" : `, interpolation = ${JSON.stringify(k.interpolation)}`;
    const value =
      k.value !== undefined
        ? `value = ${formatValue(k.value)}`
        : POSE_PARTS.filter((p) => /** @type {any} */ (k)[p] !== undefined)
            .map((p) => `${p} = ${formatValue(/** @type {any} */ (k)[p])}`)
            .join(", ");
    return `  { time = ${number(k.time)}, ${value}${interpolation} },`;
  };
  return ["keys = [", ...keys.map(one), "]"];
}

/**
 * `lines` with `track`'s keys replaced by `keys` (in time order; two at one
 * time: the later in the list wins). No keys left: the track goes.
 * @param {string[]} lines @param {SceneTrack} track @param {TrackKey[]} keys @returns {string[]}
 */
function writeKeys(lines, track, keys) {
  if (keys.length === 0) return removeTables(lines, [track.range]);
  /** @type {TrackKey[]} */
  const sorted = [];
  for (const key of keys) {
    const same = sorted.findIndex((k) => Math.abs(k.time - key.time) < SAME_TIME);
    if (same >= 0) sorted.splice(same, 1);
    sorted.push(key);
  }
  sorted.sort((a, b) => a.time - b.time);
  const at = track.keysAt || [track.range[1], track.range[1]];
  return [...lines.slice(0, at[0]), ...keysText(sorted), ...lines.slice(at[1])];
}

/**
 * `lines` without the tables at `ranges` and the comments just above each,
 * and a blank line left where two met.
 * @param {string[]} lines @param {[number, number][]} ranges @returns {string[]}
 */
function removeTables(lines, ranges) {
  const spans = ranges.map(([start, end]) => {
    while (start > 0 && /^\s*#/.test(lines[start - 1])) start--;
    return [start, end];
  });
  const drop = (/** @type {number} */ i) => spans.some(([start, end]) => i >= start && i < end);
  const kept = lines.filter((_, i) => !drop(i));
  return kept.filter((line, i) => !(line.trim() === "" && i > 0 && kept[i - 1].trim() === ""));
}

/**
 * Set (or with `null` remove) a `key = value` line (TOML text) in the
 * table at `range`: replacing its line, else after `after`'s, else first.
 * @param {string[]} lines @param {[number, number]} range @param {string} key @param {string | null} value
 * @param {string} [after]
 */
function setTableLine(lines, [start], key, value, after) {
  // Its end found again: an earlier call may have moved it.
  let end = start + 1;
  while (end < lines.length && !TABLE.test(lines[end])) end++;
  const at = lines.slice(start + 1, end).findIndex((l) => keyOf(l) === key);
  if (at >= 0) {
    if (value === null) lines.splice(start + 1 + at, 1);
    else lines[start + 1 + at] = `${key} = ${value}`;
  } else if (value !== null) {
    const prior = after === undefined ? -1 : lines.slice(start + 1, end).findIndex((l) => keyOf(l) === after);
    lines.splice(prior >= 0 ? start + 2 + prior : start + 1, 0, `${key} = ${value}`);
  }
}

/**
 * Where a new table of the animations' kind goes: after the last such
 * table (`after`), else before the first track, else at the end.
 * @param {string[]} lines @param {[number, number][]} after @returns {number}
 */
function placeFor(lines, after) {
  if (after.length) return after[after.length - 1][1];
  const first = tableRanges(lines, TRACK)[0];
  if (first) {
    let at = first[0];
    while (at > 0 && /^\s*#/.test(lines[at - 1])) at--;
    return at;
  }
  return lines.length;
}

/**
 * `lines` with `table` (its lines) put at `at`, a blank line around it.
 * @param {string[]} lines @param {number} at @param {string[]} table @returns {string[]}
 */
function insertTable(lines, at, table) {
  const before = lines.slice(0, at);
  const after = lines.slice(at);
  while (before.length && before[before.length - 1].trim() === "") before.pop();
  while (after.length && after[0].trim() === "") after.shift();
  return [...before, ...(before.length ? [""] : []), ...table, "", ...after];
}

/**
 * `text` with `value` keyed at `time` (seconds) on entity `entity`'s
 * `field` (`Component.field`) in animation `animation`: into its first
 * track there (replacing a key at that time, keeping its interpolation),
 * else a new track at the end. A number keyed on a track of lists is
 * spread, and the other way. Null if it can't be (no such name, a value
 * not 1–4 numbers or true or false, keys unreadable here).
 * @param {string} text @param {string} animation @param {string} entity @param {string} field
 * @param {number} time @param {any} value @returns {string | null}
 */
function keyTrack(text, animation, entity, field, time, value) {
  if (!animation || !entity || !/^[A-Za-z_][A-Za-z0-9_]*\.[A-Za-z_][A-Za-z0-9_]*$/.test(field)) return null;
  if (!Number.isFinite(time) || time < 0 || !isValue(value)) return null;
  if (Array.isArray(value) && value.length === 1) value = value[0];
  const [component, part] = field.split(".");
  if (component === TRANSFORM) return POSE_PARTS.includes(part) ? keyPose(text, animation, entity, part, time, value) : null;
  let lines = text.split("\n");
  const track = trackList(lines).find((t) => t.animation === animation && t.entity === entity && t.field === field);
  if (!track) {
    while (lines.length && lines[lines.length - 1].trim() === "") lines.pop();
    const head = ["[[track]]", ...(animation === MAIN ? [] : [line("animation", animation)]), line("entity", entity), line("field", field)];
    lines = [...lines, ...(lines.length ? [""] : []), ...head, ...keysText([{ time, value }]), ""];
    return lines.join("\n");
  }
  if (!track.keys) return null;
  let keys = track.keys.slice();
  const shape = keys.length ? shapeOf(keys[0].value) : shapeOf(value);
  let fitted = fitShape(value, shape);
  if (fitted === null) {
    // The track takes the new value's shape, if its keys can.
    const refit = keys.map((k) => fitShape(k.value, shapeOf(value)));
    if (refit.includes(null)) return null;
    keys = keys.map((k, i) => ({ ...k, value: /** @type {number | number[] | boolean} */ (refit[i]) }));
    fitted = value;
  }
  const same = keys.findIndex((k) => Math.abs(k.time - time) < SAME_TIME);
  /** @type {TrackKey} */
  const key = { time, value: /** @type {number | number[] | boolean} */ (fitted) };
  if (same >= 0) {
    if (keys[same].interpolation !== undefined) key.interpolation = keys[same].interpolation;
    key.time = keys[same].time;
    keys[same] = key;
  } else {
    keys.push(key);
  }
  return writeKeys(lines, track, keys).join("\n");
}

/**
 * Entity `name`'s own Transform's part `part` (as a key writes it), where
 * nothing animates it; what the file leaves out is the identity's.
 * Undefined if the entity isn't in the file (a prefab's, a brush's): its
 * Transform isn't known here.
 * @param {string} text @param {string} name @param {string} part @returns {number | number[] | undefined}
 */
function basePart(text, name, part) {
  const index = entities(text).findIndex((e) => e.name === name);
  if (index < 0) return undefined;
  const lines = text.split("\n");
  const table = tableRange(lines, entityRanges(lines)[index], TRANSFORM);
  const written = new Map(table ? tableEntries(lines, table).map((e) => [e.key, e.value]) : []);
  if (part === "rotation_degrees" && written.has("rotation")) {
    const q = written.get("rotation");
    return Array.isArray(q) && q.length === 4 && isValue(q) ? pose.degrees(q) : undefined;
  }
  if (!written.has(part)) return part === "scale" ? 1 : [0, 0, 0];
  const value = written.get(part);
  return isPart(part, value) ? value : undefined;
}

/**
 * `text` with part `part` of entity `entity`'s Transform keyed at `time` in
 * `animation`: into its Transform track there, else a new track at the end.
 * The key holds the whole Transform: the parts it hasn't yet as they are at
 * that time (as the track plays them, else the entity's own). A rotation is
 * written near the nearest rotation key's degrees (`nearDegrees`); a scale
 * in the shape the track's have.
 * @param {string} text @param {string} animation @param {string} entity @param {string} part
 * @param {number} time @param {number | number[]} value @returns {string | null}
 */
function keyPose(text, animation, entity, part, time, value) {
  if (!isPart(part, value)) return null;
  let lines = text.split("\n");
  const track = trackList(lines).find((t) => t.animation === animation && t.entity === entity && t.field === TRANSFORM);
  if (track && !track.keys) return null;
  /** @type {any[]} */
  const played = track && track.keys ? track.keys : [];
  let keys = played.map((k) => ({ ...k }));
  let key = keys.find((k) => Math.abs(k.time - time) < SAME_TIME);
  if (!key) keys.push((key = { time }));
  const at = keys.indexOf(key);
  const cycle = animationCycle(lines, animation);
  for (const p of POSE_PARTS) {
    let v = p === part ? value : key[p] === undefined ? (pose.samplePart(played, /** @type {any} */ (p), key.time, cycle) ?? basePart(text, entity, p)) : undefined;
    if (v === undefined) continue;
    const having = played.filter((k) => k[p] !== undefined);
    if (p === "rotation_degrees" && having.length) {
      const nearest = having.reduce((a, b) => (Math.abs(b.time - time) < Math.abs(a.time - time) ? b : a));
      v = nearDegrees(/** @type {number[]} */ (v), nearest.rotation_degrees);
    }
    if (p === "scale") {
      if (Array.isArray(v) && v.every((x) => x === /** @type {number[]} */ (v)[0])) v = v[0];
      if (having.length && shapeOf(having[0].scale) !== shapeOf(v)) {
        // The scales take one shape: the new one's, or a list for all.
        const fitted = fitShape(v, shapeOf(having[0].scale));
        if (fitted !== null) v = /** @type {number | number[]} */ (fitted);
        else keys = keys.map((k) => (k.scale === undefined ? k : { ...k, scale: fitShape(k.scale, 3) }));
      }
    }
    keys[at] = { ...keys[at], [p]: v };
  }
  if (track) return writeKeys(lines, track, keys).join("\n");
  while (lines.length && lines[lines.length - 1].trim() === "") lines.pop();
  const head = ["[[track]]", ...(animation === MAIN ? [] : [line("animation", animation)]), line("entity", entity), line("field", TRANSFORM)];
  lines = [...lines, ...(lines.length ? [""] : []), ...head, ...keysText(keys), ""];
  return lines.join("\n");
}

/** How long animation `name`'s loop is, null if it doesn't loop (okami-animation's `Clip::cycle`). @param {string[]} lines @param {string} name */
function animationCycle(lines, name) {
  const found = animationList(lines).find((a) => a.name === name);
  if (!found || !found.loop) return null;
  const ends = trackList(lines).filter((t) => t.animation === name).flatMap((t) => (t.keys || []).map((k) => k.time));
  return (found.length ?? Math.max(0, ...ends)) || null;
}

/**
 * An edit the Timeline asks for, on track `track` (its index), which must
 * still be `entity`'s `field` (else the text changed meanwhile: null):
 * - `set_key { key, time?, value?, part?, interpolation? }`: a key moved
 *   or changed (`interpolation` `bezier`: the default, so not written; a
 *   Transform track's: `value` is part `part`'s);
 * - `delete_key { key }` (its last: the track goes);
 * - `delete_track`.
 * @typedef {{ kind: string, track: number, entity: string, field: string, key?: number, time?: number,
 *   value?: any, part?: string, interpolation?: string }} TrackEdit
 */

const INTERPOLATIONS = ["bezier", "linear", "constant"];

/**
 * `text` with `edit` made. Null if it can't be.
 * @param {string} text @param {TrackEdit} edit @returns {string | null}
 */
function editTrack(text, edit) {
  if (!edit || typeof edit.kind !== "string") return null;
  const lines = text.split("\n");
  const track = trackList(lines)[edit.track];
  if (!track || track.entity !== edit.entity || track.field !== edit.field) return null;
  switch (edit.kind) {
    case "delete_track":
      return removeTables(lines, [track.range]).join("\n");
    case "set_key":
    case "delete_key": {
      const keys = track.keys && track.keys.slice();
      const at = edit.key;
      if (!keys || typeof at !== "number" || !keys[at]) return null;
      if (edit.kind === "delete_key") {
        keys.splice(at, 1);
        return writeKeys(lines, track, keys).join("\n");
      }
      const key = { ...keys[at] };
      if (edit.time !== undefined) {
        if (!Number.isFinite(edit.time) || edit.time < 0) return null;
        key.time = edit.time;
      }
      if (edit.value !== undefined && track.field === TRANSFORM) {
        const part = edit.part;
        if (typeof part !== "string" || !POSE_PARTS.includes(part)) return null;
        if (!isPart(part, edit.value)) return null;
        /** @type {any} */ (key)[part] = edit.value;
      } else if (edit.value !== undefined) {
        const value = isValue(edit.value) && key.value !== undefined ? fitShape(edit.value, shapeOf(key.value)) : null;
        if (value === null) return null;
        key.value = value;
      }
      if (edit.interpolation !== undefined) {
        if (!INTERPOLATIONS.includes(edit.interpolation)) return null;
        if (edit.interpolation === "bezier") delete key.interpolation;
        else key.interpolation = edit.interpolation;
      }
      // Moved onto another key: it takes that one's place.
      keys.splice(at, 1);
      keys.push(key);
      return writeKeys(lines, track, keys).join("\n");
    }
  }
  return null;
}

/**
 * An edit of an animation the Timeline asks for:
 * - `add { name }`: a new `[[animation]]` (a name no animation has);
 * - `set { name, length?, loop?, autoplay? }`: its settings (`length`
 *   null: its last key's time; a table made for one only tracks name);
 * - `rename { name, to }`: its table and its tracks;
 * - `delete { name }`: its table and its tracks.
 * @typedef {{ kind: string, name: string, to?: string, length?: number | null, loop?: boolean,
 *   autoplay?: boolean }} AnimationEdit
 */

/** @param {any} name */
const goodName = (name) => typeof name === "string" && name.trim() !== "" && name.trim() === name;

/**
 * `text` with `edit` made. Null if it can't be.
 * @param {string} text @param {AnimationEdit} edit @returns {string | null}
 */
function editAnimation(text, edit) {
  if (!edit || typeof edit.kind !== "string" || !goodName(edit.name)) return null;
  let lines = text.split("\n");
  const list = animationList(lines);
  const found = list.find((a) => a.name === edit.name);
  const declared = tableRanges(lines, ANIMATION);
  switch (edit.kind) {
    case "add":
      if (found) return null;
      return insertTable(lines, placeFor(lines, declared), ["[[animation]]", line("name", edit.name)]).join("\n");
    case "set": {
      if (!found) return null;
      if (edit.length !== undefined && edit.length !== null && !(Number.isFinite(edit.length) && edit.length > 0)) return null;
      if (!found.range) {
        lines = insertTable(lines, placeFor(lines, declared), ["[[animation]]", line("name", edit.name)]);
        found.range = tableRanges(lines, ANIMATION).find((r) => tableEntries(lines, r).some((e) => e.key === "name" && e.value === edit.name)) || null;
        if (!found.range) return null;
      }
      const range = found.range;
      // Written in this order, each after the one before.
      if (edit.autoplay !== undefined) setTableLine(lines, range, "autoplay", edit.autoplay ? null : "false", "name");
      if (edit.loop !== undefined) setTableLine(lines, range, "loop", edit.loop ? "true" : null, "name");
      if (edit.length !== undefined) setTableLine(lines, range, "length", edit.length === null ? null : number(edit.length), "name");
      return lines.join("\n");
    }
    case "rename": {
      if (!found || !goodName(edit.to) || list.some((a) => a.name === edit.to)) return null;
      const to = /** @type {string} */ (edit.to);
      if (found.range) setTableLine(lines, found.range, "name", JSON.stringify(to));
      // From the end, so each track's lines stay where they were found.
      for (const track of trackList(lines).reverse()) {
        if (track.animation !== edit.name) continue;
        setTableLine(lines, track.range, "animation", to === MAIN ? null : JSON.stringify(to));
      }
      // The states and transitions playing it play it by its new name.
      renameInMachines(lines, edit.name, to);
      return lines.join("\n");
    }
    case "delete": {
      if (!found) return null;
      renameInMachines(lines, edit.name, null);
      // Read again: the machines' lines taken out moved the tables after them.
      const table = animationList(lines).find((a) => a.name === edit.name);
      const gone = trackList(lines).filter((t) => t.animation === edit.name).map((t) => t.range);
      if (table && table.range) gone.push(table.range);
      return removeTables(lines, gone).join("\n");
    }
  }
  return null;
}

// ---- dropping assets into the scene ------------------------------------------------------

/**
 * `text` with an asset from the content browser dropped into the scene
 * editor's viewport: a scene placed (a new entity with a `PrefabInstance`), a mesh
 * placed (a new entity with a `MeshDraw`, no material: the engine's
 * default), a particle effect placed (one with a `ParticleEmitter`), at `point`; a material put on the entity under the pointer
 * (`entity`: its `MeshDraw` or `SkinnedDraw`). `file`: this scene's path
 * in the content folder (its own outputs are written `#gen.out`). The new
 * text and the entity to select, or why it can't be dropped.
 * @param {string} text
 * @param {{ kind: string, path: string, point: number[], entity: number | null, file: string, face?: string | null }} drop
 * @returns {{ text: string, index: number } | { error: string }}
 */
function dropAsset(text, drop) {
  const { kind, path, point, entity, file } = drop;
  const ref = path.startsWith(`${file}#`) ? path.slice(file.length) : path;
  const [source, part] = path.split("#");
  const name = (source.split("/").pop() || "asset").replace(/\.(scene|prefab|gen|mesh|material|particles)\.toml$/, "").replace(/\.[^.]*$/, "");
  /** @param {string} base @param {string} component @param {string} key */
  const place = (base, component, key) => {
    const added = addEntity(text, null, base);
    const at = point.map((x) => Math.round(x * 1000) / 1000);
    let next = setTranslation(added.text, added.index, at);
    next = next && addComponent(next, added.index, component);
    next = next && setComponentKey(next, added.index, component, key, JSON.stringify(ref));
    return next ? { text: next, index: added.index } : { error: `Couldn't add the ${component}.` };
  };
  switch (kind) {
    case "scene":
      if (source === file) return { error: "A scene can't be placed inside itself." };
      return place(name, "PrefabInstance", "prefab");
    case "mesh":
      // An output's generator names it (`#rock.mesh`: rock).
      return place(part ? part.split(".")[0] : name, "MeshDraw", "mesh");
    case "particles":
      return place(part ? part.split(".")[0] : name, EMITTER, "particles");
    case "material": {
      const target = entity === null ? undefined : entities(text)[entity];
      if (!target) return { error: "Drop a material onto an object in the scene." };
      // A CSG object's face (the helper said which): its face brush, the
      // rest of a material brush's (its uv) kept.
      if (drop.face && target.components.includes("CsgShape")) {
        const before = faceBrushes(text, /** @type {number} */ (entity))[drop.face];
        const brush = before && before.type === "material" ? { ...before, material: ref } : { type: "material", material: ref };
        const next = setFaceBrush(text, /** @type {number} */ (entity), drop.face, brush);
        return next ? { text: next, index: /** @type {number} */ (entity) } : { error: `Couldn't set the ${drop.face} face's brush.` };
      }
      const draw = ["MeshDraw", "SkinnedDraw"].find((c) => target.components.includes(c));
      if (!draw) return { error: `${target.name || "That entity"} has no mesh to put a material on.` };
      const next = setComponentKey(text, /** @type {number} */ (entity), draw, "material", JSON.stringify(ref));
      return next ? { text: next, index: /** @type {number} */ (entity) } : { error: "Couldn't set its material." };
    }
    default:
      return { error: `A ${kind || "file like that"} can't be dropped into the scene (scenes, meshes, materials and particle effects can).` };
  }
}

/** What `addAt` makes for each `what`: its name and component (sceneMenu.KINDS). */
const ADDED = {
  // Slanting down, so it lights the ground (it shines along its -Z).
  directional_light: { base: "directional light", component: "Light", body: 'kind = "directional"', rotation: [-50, 30, 0] },
  point_light: { base: "point light", component: "Light", body: 'kind = "point"' },
  camera: { base: "camera", component: "Camera" },
  voxel_grid: { base: "voxel grid", component: "VoxelGrid" },
  pixel_grid: { base: "pixel grid", component: "PixelGrid" },
};

// ---- CSG face brushes (okami's docs/design/csg.md) -----------------------------------

/** A `faces.<name> = ...` line of a `CsgShape` table: its face's name. */
const FACE_LINE = /^\s*faces\s*\.\s*([A-Za-z_][A-Za-z0-9_]*)\s*=/;

/**
 * An object as a TOML inline table (nested ones too). Null if a value
 * can't be written.
 * @param {Record<string, any>} table @returns {string | null}
 */
function inlineTable(table) {
  const parts = [];
  for (const [key, value] of Object.entries(table)) {
    const text = value && typeof value === "object" && !Array.isArray(value) ? inlineTable(value) : formatValue(value, "");
    if (text === null || !/^[A-Za-z0-9_-]+$/.test(key)) return null;
    parts.push(`${key} = ${text}`);
  }
  return parts.length ? `{ ${parts.join(", ")} }` : "{}";
}

/**
 * `text` with each face of `faces` (`{ entity, face }`: the file's entity
 * of a CSG primitive and its face's name; other elements left out)
 * finished by `brush` (null: their brushes taken away, the object's
 * then). A material brush keeps the rest of a face's material brush (its
 * `uv`). Null if there's no face, or one can't be written
 * (`setFaceBrush`).
 * @param {string} text @param {{ entity: number, face?: string }[]} faces @param {Record<string, any> | null} brush
 * @returns {string | null}
 */
function setFaceBrushes(text, faces, brush) {
  const named = faces.filter((f) => Number.isInteger(f.entity) && typeof f.face === "string");
  if (!named.length) return null;
  /** @type {string | null} */
  let next = text;
  for (const { entity, face } of named) {
    if (next === null) return null;
    const before = faceBrushes(next, entity)[/** @type {string} */ (face)];
    const kept = brush && brush.type === "material" && before && before.type === "material" ? { ...before, ...brush } : brush;
    next = setFaceBrush(next, entity, /** @type {string} */ (face), kept);
  }
  return next;
}

/**
 * Entity `index`'s face brushes as written: `faces.<name> = { ... }` lines
 * of its `[entity.CsgShape]`, by face name (each brush an object, `type`
 * and its properties). Faces written otherwise (`faces = { ... }`) aren't
 * read.
 * @param {string} text @param {number} index @returns {Record<string, Record<string, any>>}
 */
function faceBrushes(text, index) {
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  const table = range && tableRange(lines, range, "CsgShape");
  /** @type {Record<string, Record<string, any>>} */
  const out = {};
  if (!table) return out;
  for (let i = table[0] + 1; i < table[1]; ) {
    const face = lines[i].match(FACE_LINE);
    const count = face ? valueLines(lines.slice(i, table[1])) : 1;
    if (face) {
      const source = lines.slice(i, i + count).join("\n");
      const value = parseValue(source.slice(source.indexOf("=") + 1), true);
      if (value && typeof value === "object" && !Array.isArray(value)) out[face[1]] = value;
    }
    i += count;
  }
  return out;
}

/**
 * The materials CSG object `index` (or the object holding primitive
 * `index`) is finished with: its own `brush`'s and its primitives' face
 * brushes', each once, in the order met. A scene's own material
 * (`#stone.material`) as the content path the palette uses,
 * `<file>#stone.material`.
 * @param {string} text @param {number | null} index @param {string} file
 * @returns {string[]}
 */
function csgMaterials(text, index, file) {
  if (index === null) return [];
  const list = entities(text);
  /** @type {SceneEntity | undefined} */
  let object = list[index];
  for (let hops = 0; object && !object.components.includes("Csg") && hops < list.length; hops++) {
    const parent = object.parent;
    object = parent === null ? undefined : list.find((e) => e.name === parent);
  }
  if (!object) return [];
  /** @type {string[]} */
  const found = [];
  /** @param {any} brush */
  const add = (brush) => {
    if (!brush || typeof brush !== "object" || typeof brush.material !== "string") return;
    if (brush.type !== undefined && brush.type !== "material") return;
    const path = brush.material.startsWith("#") ? `${file}${brush.material}` : brush.material;
    if (!found.includes(path)) found.push(path);
  };
  const lines = text.split("\n");
  const range = entityRanges(lines)[object.index];
  const table = range && tableRange(lines, range, "Csg");
  if (table) {
    for (let i = table[0] + 1; i < table[1]; ) {
      const count = Math.max(1, valueLines(lines.slice(i, table[1])));
      if (/^\s*brush\s*=/.test(lines[i])) {
        const source = lines.slice(i, i + count).join("\n");
        add(parseValue(source.slice(source.indexOf("=") + 1), true));
      }
      i += count;
    }
  }
  const name = object.name;
  for (const child of list.filter((e) => e.parent === name && e.components.includes("CsgShape"))) {
    for (const brush of Object.values(faceBrushes(text, child.index))) add(brush);
  }
  return found;
}

/**
 * `text` with entity `index`'s face `face` finished by `brush` (`type` and
 * properties; null: its brush taken away, the object's then), as a
 * `faces.<face> = { ... }` line of its `[entity.CsgShape]`. Null if it has
 * no `CsgShape`, writes its faces otherwise (`faces = { ... }`), or the
 * brush can't be written.
 * @param {string} text @param {number} index @param {string} face @param {Record<string, any> | null} brush
 * @returns {string | null}
 */
function setFaceBrush(text, index, face, brush) {
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(face)) return null;
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  const table = range && tableRange(lines, range, "CsgShape");
  if (!table) return null;
  let found = null;
  for (let i = table[0] + 1; i < table[1]; ) {
    if (keyOf(lines[i]) === "faces") return null; // an inline table of them: not ours to rewrite
    const match = lines[i].match(FACE_LINE);
    const count = match ? valueLines(lines.slice(i, table[1])) : 1;
    if (match && match[1] === face) found = [i, count];
    i += count;
  }
  const value = brush === null ? null : inlineTable(brush);
  if (brush !== null && value === null) return null;
  const line = `faces.${face} = ${value}`;
  if (found) lines.splice(found[0], found[1], ...(value === null ? [] : [line]));
  else if (value !== null) {
    let at = table[1];
    while (at > table[0] + 1 && lines[at - 1].trim() === "") at--;
    lines.splice(at, 0, line);
  } else return text;
  return lines.join("\n");
}

/** The Properties section of a selected face: `Face: <name>`. */
const FACE_SECTION = "Face: ";
/** A face's `type` when it has no brush of its own: the object's. */
const OBJECT_BRUSH = "object";
/** The `material` brush's fields as Properties shows them, and their defaults (okami-sim's `MaterialBrush`). */
const MATERIAL_FIELDS = [
  ["material", ""],
  ["emit", true],
  ["uv.scale", 1],
  ["uv.offset", [0, 0]],
  ["uv.rotation", 0],
];

/** @param {Record<string, any>} table @param {string} key dotted */
function getPath(table, key) {
  return key.split(".").reduce((at, part) => (at && typeof at === "object" ? at[part] : undefined), /** @type {any} */ (table));
}

/** `table` with dotted `key` set to `value` (undefined: taken out, and an emptied table with it). @param {Record<string, any>} table @param {string} key @param {any} value */
function setPath(table, key, value) {
  const [head, ...rest] = key.split(".");
  const out = { ...table };
  if (rest.length === 0) {
    if (value === undefined) delete out[head];
    else out[head] = value;
    return out;
  }
  const inner = out[head] && typeof out[head] === "object" && !Array.isArray(out[head]) ? out[head] : {};
  const changed = setPath(inner, rest.join("."), value);
  if (Object.keys(changed).length) out[head] = changed;
  else delete out[head];
  return out;
}

/**
 * Entity `index`'s face `face` as a section of Properties (`Face: <face>`,
 * shown when geometry edit selects one face of a CSG primitive): its brush's
 * `type` (a drop-down: `object`, its object's brush; `material`; the game's
 * face brush types, `faceTypes`) and its properties (unwritten ones
 * dimmed, at their defaults: the material brush's, else the type's). Null
 * if it has no `CsgShape`.
 * @param {string} text @param {number} index @param {string} face
 * @param {{ name: string, properties: Record<string, any> }[]} faceTypes
 */
function faceModel(text, index, face, faceTypes) {
  const entity = entities(text)[index];
  if (!entity || !entity.components.includes("CsgShape")) return null;
  const brush = faceBrushes(text, index)[face] || null;
  const type = brush && typeof brush.type === "string" ? brush.type : brush ? "material" : OBJECT_BRUSH;
  const choices = [OBJECT_BRUSH, "material", ...faceTypes.map((t) => t.name).filter((n) => n !== "material")];
  if (!choices.includes(type)) choices.push(type);
  /** @param {string} key @param {any} value @param {boolean} unwritten */
  const field = (key, value, unwritten) => {
    const shown = formatValue(value, "") ?? JSON.stringify(value);
    return unwritten ? { key, value, text: shown, default: true } : { key, value, text: shown };
  };
  const fields = [{ ...field("type", type, !brush), choices }];
  if (brush) {
    const known = faceTypes.find((t) => t.name === type);
    const defaults =
      type === "material" ? MATERIAL_FIELDS : Object.entries(known ? known.properties : {}).map(([k, v]) => [k, v]);
    const listed = new Set();
    for (const [key, value] of defaults) {
      const written = getPath(brush, String(key));
      listed.add(String(key).split(".")[0]);
      fields.push(field(String(key), written === undefined ? value : written, written === undefined));
    }
    // Written, but not one the type lists.
    for (const [key, value] of Object.entries(brush)) {
      if (key !== "type" && !listed.has(key)) fields.push(field(key, value, false));
    }
  }
  return { name: FACE_SECTION + face, fields };
}

/**
 * `text` with a field of entity `index`'s face `face` (its Properties
 * section, `faceModel`) set to `value`: `type` gives it a brush of that type
 * (`object`: none, its object's), another its brush's property (dotted:
 * inside a table; null: taken out). A face without a brush gets a
 * `material` one first. Null if it can't be written (`setFaceBrush`).
 * @param {string} text @param {number} index @param {string} face @param {string} key @param {any} value
 * @returns {string | null}
 */
function setFaceField(text, index, face, key, value) {
  if (key === "type") {
    if (value === OBJECT_BRUSH) return setFaceBrush(text, index, face, null);
    if (typeof value !== "string" || !/^[A-Za-z0-9_-]+$/.test(value)) return null;
    const brush = faceBrushes(text, index)[face];
    if (brush && (brush.type || "material") === value) return text;
    return setFaceBrush(text, index, face, { type: value });
  }
  const brush = faceBrushes(text, index)[face] || { type: "material" };
  return setFaceBrush(text, index, face, setPath(brush, key, value === null ? undefined : value));
}

/** CSG primitives `addAt` adds (okami's docs/design/csg.md): name and shape. */
const CSG_SHAPES = {
  csg_box: { base: "box", shape: "box", size: [1, 1, 1] },
  csg_wedge: { base: "wedge", shape: "wedge", size: [1, 1, 2] },
};

/**
 * The CSG object entity `index` is, or is a primitive of (its parent, if
 * that has a `Csg`): its index, else null.
 * @param {string} text @param {number | null} index @returns {number | null}
 */
function csgObjectOf(text, index) {
  if (index === null) return null;
  const list = entities(text);
  const entity = list[index];
  if (!entity) return null;
  if (entity.components.includes("Csg")) return index;
  if (!entity.components.includes("CsgShape") || entity.parent === null) return null;
  const parent = list.find((e) => e.name === entity.parent);
  return parent && parent.components.includes("Csg") ? parent.index : null;
}

/**
 * Entity `index`'s translation as its file writes it (its own, not its
 * parents'; [0, 0, 0] if none).
 * @param {string} text @param {number} index @returns {number[]}
 */
function translationOf(text, index) {
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  const table = range && tableRange(lines, range, "Transform");
  if (!table) return [0, 0, 0];
  const found = tableEntries(lines, table).find((e) => e.key === "translation");
  const value = found ? found.value : null;
  return Array.isArray(value) && value.length === 3 && value.every((v) => typeof v === "number") ? value : [0, 0, 0];
}

/**
 * `text` with a CSG primitive (`what`: "csg_box", "csg_wedge") added at
 * `point` (its bottom there), under the CSG object `entity` is or is a
 * primitive of; with none, a new object (at `point`) holding it.
 * @param {string} text @param {string} what @param {number[]} point @param {number | null} entity
 * @returns {{ text: string, index: number } | { error: string }}
 */
function addCsgShape(text, what, point, entity) {
  const made = CSG_SHAPES[/** @type {keyof typeof CSG_SHAPES} */ (what)];
  const round = (/** @type {number} */ x) => Math.round(x * 1000) / 1000;
  let object = csgObjectOf(text, entity);
  let next = text;
  if (object === null) {
    const added = addEntity(next, null, "csg object");
    const placed = setTransform(added.text, added.index, { translation: point.map(round) });
    next = placed && addComponent(placed, added.index, "Csg");
    if (!next) return { error: "Couldn't add the CSG object." };
    object = added.index;
  }
  // In the object's space: from where it is (not turned or scaled by it).
  const origin = translationOf(next, object);
  const local = point.map((x, i) => round(x - origin[i] + (i === 1 ? made.size[1] / 2 : 0)));
  const added = addEntity(next, object, made.base);
  const placed = setTransform(added.text, added.index, { translation: local });
  const body = `shape = { ${made.shape} = { size = [${made.size.join(", ")}] } }`;
  const done = placed && addComponent(placed, added.index, "CsgShape", body);
  return done ? { text: done, index: added.index } : { error: "Couldn't add the CSG shape." };
}

/**
 * `text` with an entity added from the viewport's menu (sceneMenu.js) at
 * `point` (what's under the click, else the ground): a directional or
 * point light, a camera, a voxel or pixel grid (the component with its
 * defaults), a CSG object (with a box) or a CSG box or wedge (under the
 * CSG object `entity`, the entity clicked, is or is part of: {@link addCsgShape}),
 * or a prefab placed, or an emitter of a particle effect (`what` "prefab",
 * "particles", `path` its path in the content folder; as one dropped). `file`: this scene's path. The new text and
 * the entity to select, or why it can't be added.
 * @param {string} text
 * @param {{ what: string, path?: string, point: number[], file: string, entity?: number | null }} add
 * @returns {{ text: string, index: number } | { error: string }}
 */
function addAt(text, add) {
  const { what, point, file } = add;
  if (Object.prototype.hasOwnProperty.call(CSG_SHAPES, what)) return addCsgShape(text, what, point, add.entity ?? null);
  if (what === "csg_object") {
    const shape = addCsgShape(text, "csg_box", point, null);
    if ("error" in shape) return shape;
    return { text: shape.text, index: /** @type {number} */ (csgObjectOf(shape.text, shape.index)) };
  }
  if (what === "prefab") {
    if (typeof add.path !== "string") return { error: "No prefab named." };
    return dropAsset(text, { kind: "scene", path: add.path, point, entity: null, file });
  }
  if (what === "particles") {
    if (typeof add.path !== "string") return { error: "No effect named." };
    return dropAsset(text, { kind: "particles", path: add.path, point, entity: null, file });
  }
  const made = Object.prototype.hasOwnProperty.call(ADDED, what) ? ADDED[/** @type {keyof typeof ADDED} */ (what)] : null;
  if (!made) return { error: `Nothing called ${what} can be added.` };
  const added = addEntity(text, null, made.base);
  const at = point.map((x) => Math.round(x * 1000) / 1000);
  const rotation = "rotation" in made ? made.rotation : undefined;
  let next = setTransform(added.text, added.index, { translation: at, ...(rotation ? { rotation_degrees: rotation } : {}) });
  next = next && addComponent(next, added.index, made.component, "body" in made ? made.body : "");
  return next ? { text: next, index: added.index } : { error: `Couldn't add the ${made.component}.` };
}

// ---- particle emitters (docs/design/particles.md) ----------------------------------------

/** The component that gives off particles. */
const EMITTER = "ParticleEmitter";

/**
 * An inline table's text (`{ a = 1.0, b = [1, 2] }`) as its keys and their
 * values' text, as written. Null if it isn't one, or has a comment.
 * @param {string} source @returns {{ key: string, text: string }[] | null}
 */
function inlineEntries(source) {
  const text = source.trim();
  if (!text.startsWith("{") || !text.endsWith("}") || parseValue(text, true) === undefined || stripComment(text) !== text) return null;
  /** @type {string[]} */
  const parts = [""];
  let depth = 0;
  let quote = "";
  for (let i = 1; i < text.length - 1; i++) {
    const c = text[i];
    if (quote) {
      if (c === "\\" && quote === '"') parts[parts.length - 1] += text[i++];
      else if (c === quote) quote = "";
    } else if (c === '"' || c === "'") quote = c;
    else if (c === "[" || c === "{") depth++;
    else if (c === "]" || c === "}") depth--;
    else if (c === "," && depth === 0) {
      parts.push("");
      continue;
    }
    parts[parts.length - 1] += text[i];
  }
  const entries = parts.filter((p) => p.trim() !== "").map((p) => ({ key: keyOf(p), text: p.slice(p.indexOf("=") + 1).trim() }));
  return entries.every((e) => e.key !== null) ? /** @type {{ key: string, text: string }[]} */ (entries) : null;
}

/** Whether entity `index`'s emitter has its `values` written as a table of their own, or dotted (`values.color = ...`): not ours to rewrite. @param {string} text @param {number} index */
function valuesElsewhere(text, index) {
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  if (!range) return false;
  const table = tableRange(lines, range, EMITTER);
  return (
    lines.slice(...range).some((l) => /^\s*\[\s*entity\s*\.\s*ParticleEmitter\s*\.\s*values\s*\]/.test(l)) ||
    (table !== null && lines.slice(...table).some((l) => /^\s*values\s*\./.test(l)))
  );
}

/**
 * A particle effect's settings, as the helper says them (`effects`): its
 * rate and what an emitter's `values` can set, as TOML text.
 * @typedef {{ rate: string, values: FieldDefault[] }} EffectInfo
 */

/**
 * Properties' `model` with a `ParticleEmitter`'s fields those of its
 * effect (`effects`, by path): the rate, and each setting a field
 * (`values.<name>`), at the effect's own value, dimmed, where the emitter
 * sets none. A value the effect has no setting for has a warning. As the
 * file has them while the effect isn't known (still loading, or it doesn't
 * build), and when `elsewhere` (`valuesElsewhere`).
 * `file`: the scene's path (what `#gen.out` is an output of).
 * @template {{ components: { name: string, fields: any[] }[] }} M
 * @param {M} model @param {Record<string, EffectInfo>} effects @param {string} file @param {boolean} [elsewhere]
 * @returns {M}
 */
function withEffects(model, effects, file, elsewhere = false) {
  const components = model.components.map((component) => {
    if (component.name !== EMITTER) return component;
    const named = component.fields.find((f) => f.key === "particles");
    if (!named || typeof named.value !== "string") return component;
    const path = named.value.startsWith("#") ? file + named.value : named.value;
    const info = Object.prototype.hasOwnProperty.call(effects, path) ? effects[path] : null;
    const values = component.fields.find((f) => f.key === "values");
    const own = values ? inlineEntries(values.text) : [];
    if (!info || !Array.isArray(info.values) || own === null) return component;
    const rate = component.fields.find((f) => f.key === "rate");
    /** @type {any[]} */
    const fields = [
      named,
      rate ? { ...rate, inherited: true } : { key: "rate", value: parseValue(info.rate), text: info.rate, default: true, inherited: true },
    ];
    if (elsewhere) {
      fields.push({ key: "values", text: "written as a table: edit it in the text" });
      return { ...component, fields };
    }
    for (const { field, value } of info.values) {
      const set = own.find((e) => e.key === field);
      const shown = set ? set.text : value;
      const row = { key: `values.${field}`, label: field, value: parseValue(shown), text: shown, inherited: true };
      const length = (/** @type {any} */ v) => (Array.isArray(v) ? v.length : 1);
      if (!set) fields.push({ ...row, default: true });
      else if (length(row.value) === length(parseValue(value))) fields.push(row);
      else fields.push({ ...row, warning: `The effect takes a value like ${value}: this one changes nothing.` });
    }
    for (const { key, text } of own) {
      if (info.values.some((v) => v.field === key)) continue;
      const warning = "The effect has no setting of this name: it changes nothing.";
      fields.push({ key: `values.${key}`, label: key, value: parseValue(text), text, inherited: true, warning });
    }
    return { ...component, fields };
  });
  return { ...model, components };
}

/**
 * `text` with entity `index`'s emitter setting `name` of its effect to
 * `value` (null: the effect's own again), the other `values` as they were
 * written; `like`: how its number is written (the effect's). Null if
 * there's no emitter, or its `values` aren't an inline table.
 * @param {string} text @param {number} index @param {string} name @param {any} value @param {string} [like]
 * @returns {string | null}
 */
function setEffectValue(text, index, name, value, like = "") {
  const entity = entities(text)[index];
  if (!entity || !entity.components.includes(EMITTER) || !/^[A-Za-z0-9_-]+$/.test(name) || valuesElsewhere(text, index)) return null;
  const lines = text.split("\n");
  const table = /** @type {[number, number]} */ (tableRange(lines, entityRanges(lines)[index], EMITTER));
  const at = lines.findIndex((l, i) => i > table[0] && i < table[1] && keyOf(l) === "values");
  let entries = [];
  if (at >= 0) {
    const written = lines.slice(at, at + valueLines(lines.slice(at, table[1]))).join("\n");
    const found = inlineEntries(stripComment(written.slice(written.indexOf("=") + 1)));
    if (found === null) return null;
    entries = found;
  }
  if (value === null) entries = entries.filter((e) => e.key !== name);
  else {
    const shown = formatValue(value, like);
    if (shown === null) return null;
    const old = entries.find((e) => e.key === name);
    if (old) old.text = shown;
    else entries.push({ key: name, text: shown });
  }
  if (entries.length === 0) return removeComponentKey(text, index, EMITTER, "values");
  return setComponentKey(text, index, EMITTER, "values", `{ ${entries.map((e) => `${e.key} = ${e.text}`).join(", ")} }`);
}

// ---- state machines (docs/design/state-machines.md) -------------------------------------

/**
 * A scene's machines as written: each table's keys and its lines.
 * @typedef {{ name: string, initial: string | null, range: [number, number] }} SceneMachine
 * @typedef {{ machine: string, name: string, animations: string[], range: [number, number] }} SceneState
 * @typedef {{ machine: string, from: string, to: string, trigger: string | null, on_finish: boolean,
 *   animation: string | null, index: number, range: [number, number] }} SceneTransition
 */

/** @param {string[]} lines */
function machineTables(lines) {
  /** @param {[number, number]} range */
  const entries = (range) => Object.fromEntries(tableEntries(lines, range).map((e) => [e.key, e.value]));
  const str = (/** @type {any} */ v) => (typeof v === "string" ? v : null);
  /** @type {SceneMachine[]} */
  const machines = tableRanges(lines, MACHINE).map((range) => {
    const e = entries(range);
    return { name: str(e.name) || "", initial: str(e.initial), range };
  });
  /** @type {SceneState[]} */
  const states = tableRanges(lines, STATE).map((range) => {
    const e = entries(range);
    const animations = Array.isArray(e.animations) ? e.animations.filter((a) => typeof a === "string") : [];
    return { machine: str(e.machine) || "", name: str(e.name) || "", animations, range };
  });
  /** @type {Map<string, number>} */
  const counts = new Map();
  /** @type {SceneTransition[]} */
  const transitions = tableRanges(lines, TRANSITION).map((range) => {
    const e = entries(range);
    const machine = str(e.machine) || "";
    const index = counts.get(machine) || 0;
    counts.set(machine, index + 1);
    return {
      machine,
      from: str(e.from) || "",
      to: str(e.to) || "",
      trigger: str(e.trigger),
      on_finish: e.on_finish === true,
      animation: str(e.animation),
      index,
      range,
    };
  });
  return { machines, states, transitions };
}

/**
 * Where a new table goes: after the last of `same` (its kind and machine),
 * else of `kind`, else of `before`'s kinds (in order), else at the end.
 * @param {string[]} lines @param {[number, number][]} same @param {[number, number][][]} fallbacks
 */
function machinePlace(lines, same, ...fallbacks) {
  for (const ranges of [same, ...fallbacks]) {
    if (ranges.length) return ranges[ranges.length - 1][1];
  }
  return lines.length;
}

/** A list of names as TOML. @param {string[]} names */
const nameList = (names) => `[${names.map((n) => JSON.stringify(n)).join(", ")}]`;

/**
 * Animation `name` renamed `to` (`null`: deleted) in the states playing
 * it and the transitions playing it on the way.
 * @param {string[]} lines @param {string} name @param {string | null} to
 */
function renameInMachines(lines, name, to) {
  const { states, transitions } = machineTables(lines);
  /** @type {{ range: [number, number], key: string, value: string | null }[]} */
  const changes = [];
  for (const s of states) {
    if (!s.animations.includes(name)) continue;
    const list = to === null ? s.animations.filter((a) => a !== name) : s.animations.map((a) => (a === name ? to : a));
    changes.push({ range: s.range, key: "animations", value: list.length ? nameList(list) : null });
  }
  for (const t of transitions) {
    if (t.animation === name) changes.push({ range: t.range, key: "animation", value: to === null ? null : JSON.stringify(to) });
  }
  // From the end: each table's lines stay where they were found.
  for (const c of changes.sort((a, b) => b.range[0] - a.range[0])) setTableLine(lines, c.range, c.key, c.value);
}

/**
 * A change to the scene's state machines, as the State Machines view
 * sends it (crates/okami-webview/src/machines.rs `MachineEdit`).
 * @typedef {{ kind: string, [key: string]: any }} MachineEdit
 */

/**
 * `text` with `edit` made. Null if it can't be (a name taken or missing,
 * a state or transition that isn't there).
 * @param {string} text @param {MachineEdit} edit @returns {string | null}
 */
function editMachine(text, edit) {
  if (!edit || typeof edit.kind !== "string") return null;
  let lines = text.split("\n");
  const { machines, states, transitions } = machineTables(lines);
  const machine = machines.find((m) => m.name === (edit.machine ?? edit.name));
  const own = (/** @type {{ machine: string }} */ t) => machine !== undefined && t.machine === machine.name;
  const stateOf = (/** @type {string} */ name) => states.find((s) => own(s) && s.name === name);
  /** Set keys in tables, from the end so each stays where it was found. */
  const setAll = (/** @type {{ range: [number, number], key: string, value: string | null, after?: string }[]} */ changes) => {
    for (const c of changes.sort((a, b) => b.range[0] - a.range[0])) setTableLine(lines, c.range, c.key, c.value, c.after);
  };
  switch (edit.kind) {
    case "add_machine": {
      if (!goodName(edit.name) || machines.some((m) => m.name === edit.name)) return null;
      const at = machinePlace(lines, tableRanges(lines, MACHINE), tableRanges(lines, TRANSITION), tableRanges(lines, STATE));
      return insertTable(lines, at, ["[[machine]]", line("name", edit.name)]).join("\n");
    }
    case "rename_machine": {
      if (!machine || !goodName(edit.to) || machines.some((m) => m.name === edit.to)) return null;
      const to = JSON.stringify(edit.to);
      setAll([
        { range: machine.range, key: "name", value: to },
        ...[...states, ...transitions].filter(own).map((t) => ({ range: t.range, key: "machine", value: to })),
      ]);
      return lines.join("\n");
    }
    case "delete_machine": {
      if (!machine) return null;
      return removeTables(lines, [machine.range, ...[...states, ...transitions].filter(own).map((t) => t.range)]).join("\n");
    }
    case "set_initial": {
      if (!machine || !stateOf(edit.state)) return null;
      setTableLine(lines, machine.range, "initial", JSON.stringify(edit.state), "name");
      return lines.join("\n");
    }
    case "add_state": {
      if (!machine || !goodName(edit.name) || edit.name === ANY || stateOf(edit.name)) return null;
      const place = Array.isArray(edit.place) && edit.place.length === 2 && edit.place.every(Number.isFinite) ? edit.place : [0, 0];
      const at = machinePlace(lines, states.filter(own).map((s) => s.range), tableRanges(lines, STATE), tableRanges(lines, MACHINE));
      const table = ["[[state]]", line("machine", machine.name), line("name", edit.name), `place = [${number(place[0])}, ${number(place[1])}]`];
      return insertTable(lines, at, table).join("\n");
    }
    case "rename_state": {
      const state = stateOf(edit.name);
      if (!machine || !state || !goodName(edit.to) || edit.to === ANY || stateOf(edit.to)) return null;
      const to = JSON.stringify(edit.to);
      const changes = [{ range: state.range, key: "name", value: to }];
      for (const t of transitions.filter(own)) {
        if (t.from === edit.name) changes.push({ range: t.range, key: "from", value: to });
        if (t.to === edit.name) changes.push({ range: t.range, key: "to", value: to });
      }
      if (machine.initial === edit.name) changes.push({ range: machine.range, key: "initial", value: to });
      setAll(changes);
      return lines.join("\n");
    }
    case "delete_state": {
      const state = stateOf(edit.name);
      if (!machine || !state) return null;
      if (machine.initial === edit.name) setTableLine(lines, machine.range, "initial", null);
      // Read again: that line moved the tables after it.
      const again = machineTables(lines);
      const mine = (/** @type {{ machine: string }} */ t) => t.machine === machine.name;
      const gone = [
        ...again.states.filter((s) => mine(s) && s.name === edit.name),
        ...again.transitions.filter((t) => mine(t) && (t.from === edit.name || t.to === edit.name)),
      ].map((t) => t.range);
      return removeTables(lines, gone).join("\n");
    }
    case "set_animations": {
      const state = stateOf(edit.name);
      if (!state || !Array.isArray(edit.animations) || !edit.animations.every((a) => typeof a === "string")) return null;
      setTableLine(lines, state.range, "animations", edit.animations.length ? nameList(edit.animations) : null, "name");
      return lines.join("\n");
    }
    case "places": {
      if (!machine || !Array.isArray(edit.places)) return null;
      const changes = [];
      for (const [name, place] of edit.places) {
        const state = stateOf(name);
        if (!state || !Array.isArray(place) || place.length !== 2 || !place.every(Number.isFinite)) continue;
        changes.push({ range: state.range, key: "place", value: `[${number(place[0])}, ${number(place[1])}]`, after: "animations" });
      }
      if (!changes.length) return null;
      setAll(changes);
      return lines.join("\n");
    }
    case "add_transition": {
      if (!machine || !(edit.from === ANY || stateOf(edit.from)) || !stateOf(edit.to) || !goodName(edit.trigger)) return null;
      const mine = transitions.filter(own).map((t) => t.range);
      const at = machinePlace(lines, mine, tableRanges(lines, TRANSITION), states.filter(own).map((s) => s.range), tableRanges(lines, MACHINE));
      const table = ["[[transition]]", line("machine", machine.name), line("from", edit.from), line("to", edit.to), line("trigger", edit.trigger)];
      return insertTable(lines, at, table).join("\n");
    }
    case "set_transition": {
      const t = transitions.find((x) => own(x) && x.index === edit.index);
      if (!machine || !t) return null;
      const from = edit.from ?? t.from;
      const to = edit.to ?? t.to;
      if (!(from === ANY || stateOf(from)) || !stateOf(to)) return null;
      // Written in this order, each after the one before.
      if (edit.from !== undefined) setTableLine(lines, t.range, "from", JSON.stringify(from), "machine");
      if (edit.to !== undefined) setTableLine(lines, t.range, "to", JSON.stringify(to), "from");
      if (edit.trigger !== undefined) {
        if (!goodName(edit.trigger)) return null;
        setTableLine(lines, t.range, "on_finish", null);
        setTableLine(lines, t.range, "trigger", JSON.stringify(edit.trigger), "to");
      }
      if (edit.on_finish === true) {
        if (from === ANY) return null; // from any state, only a trigger
        setTableLine(lines, t.range, "trigger", null);
        setTableLine(lines, t.range, "on_finish", "true", "to");
      } else if (edit.on_finish === false) {
        setTableLine(lines, t.range, "on_finish", null);
        if (t.trigger === null && edit.trigger === undefined) setTableLine(lines, t.range, "trigger", JSON.stringify(`to ${to}`), "to");
      }
      if (from === ANY && t.on_finish && edit.on_finish === undefined && edit.trigger === undefined) return null;
      if (edit.duration !== undefined) {
        if (!Number.isFinite(edit.duration) || edit.duration < 0) return null;
        setTableLine(lines, t.range, "duration", edit.duration === 0 ? null : number(edit.duration), "trigger");
      }
      if (edit.animation !== undefined) {
        if (edit.animation !== null && typeof edit.animation !== "string") return null;
        setTableLine(lines, t.range, "animation", edit.animation === null ? null : JSON.stringify(edit.animation), "duration");
      }
      return lines.join("\n");
    }
    case "delete_transition": {
      const t = transitions.find((x) => own(x) && x.index === edit.index);
      if (!machine || !t) return null;
      return removeTables(lines, [t.range]).join("\n");
    }
  }
  return null;
}

/**
 * `text` with the `[timeline]`'s frame rate `value` (the table made, before
 * the animations, if it has none). Null if it isn't a positive number.
 * @param {string} text @param {number} value @returns {string | null}
 */
function setFps(text, value) {
  if (!Number.isFinite(value) || value <= 0) return null;
  let lines = text.split("\n");
  const range = tableRanges(lines, TIMELINE)[0];
  if (range) {
    setTableLine(lines, range, "fps", number(value));
    return lines.join("\n");
  }
  const first = Math.min(...[tableRanges(lines, ANIMATION)[0], tableRanges(lines, TRACK)[0]].filter(Boolean).map((r) => r[0]));
  let at = Number.isFinite(first) ? first : lines.length;
  while (at > 0 && /^\s*#/.test(lines[at - 1])) at--;
  lines = insertTable(lines, at, ["[timeline]", `fps = ${number(value)}`]);
  return lines.join("\n");
}

/**
 * `lines` with every track of entity `name` gone (only those animating
 * `component`, if given).
 * @param {string[]} lines @param {string} name @param {string} [component] @returns {string[]}
 */
function dropTracksOf(lines, name, component) {
  const gone = trackList(lines).filter(
    (t) => t.entity === name && (component === undefined || t.field === component || (t.field || "").startsWith(`${component}.`)),
  );
  return gone.length ? removeTables(lines, gone.map((t) => t.range)) : lines;
}

/**
 * A whole new text a view made (the Behaviours view's `text { base, text }`):
 * `text` if the document still has `base`, the text it was made from; else
 * nothing (it was made from an older text).
 * @param {string} current @param {any} message @returns {string | null}
 */
function textIfStill(current, message) {
  if (!message || typeof message.base !== "string" || typeof message.text !== "string") return null;
  return current === message.base ? message.text : null;
}

/**
 * `model` without the fields a tool writes, not a person (a voxel grid's
 * palette and cells, painted in the viewport): `toolFields` by component,
 * as the helper's `ready` gives them. Properties never shows them.
 * @template {{ components: { name: string, fields: { key: string }[] }[] }} M
 * @param {M} model @param {Record<string, string[]>} toolFields @returns {M}
 */
function withoutToolFields(model, toolFields) {
  const components = model.components.map((component) => {
    const hidden = toolFields[component.name];
    if (!Array.isArray(hidden) || hidden.length === 0) return component;
    return { ...component, fields: component.fields.filter((field) => !hidden.includes(field.key)) };
  });
  return { ...model, components };
}

/**
 * @typedef {{ grid: number, cell?: number[], chunk?: number[], generator?: string, name: string }} MadeRef
 * An entity a brush made (not in the file): its grid's entity, and what an
 * override of it names (design/brushes.md §7).
 * @typedef {{ name: string, text: string }} ComponentText
 * A component as a file writes it: its table's `key = value` lines.
 */

/**
 * Properties' model of an entity a brush made, from its components as the
 * helper said them: as if it were a file's entity, its grid's place
 * (`entity`) and name (`parent`), marked `made`.
 * @param {MadeRef} made @param {ComponentText[]} components @param {any} [defaults] @param {string | null} [gridName]
 */
function madeModel(made, components, defaults = {}, gridName = null) {
  const text = [
    "[[entity]]",
    line("name", made.name),
    ...components.flatMap((c) => [`[entity.${c.name}]`, ...c.text.split("\n").filter((l) => l.trim() !== "")]),
    "",
  ].join("\n");
  const model = entityModel(text, 0, undefined, defaults);
  return model && { ...model, entity: made.grid, parent: gridName, made };
}

/**
 * `text` with an override of `made` (a brush's entity) added under its
 * grid: a new entity, named after it and its cell, with a
 * `[entity.BrushOverride]` naming it and a copy of each of its components
 * in `carry` (as `components` gives them: an edit to one writes its every
 * value, the override's own winning whole). Its index too; null if the
 * grid isn't there.
 * @param {string} text @param {MadeRef} made @param {ComponentText[]} components @param {string[]} carry
 * @returns {{ text: string, index: number } | null}
 */
function addOverride(text, made, components, carry) {
  if (!entities(text)[made.grid]) return null;
  const where = made.cell ? made.cell.join(", ") : `chunk ${(made.chunk || []).join(", ")}`;
  const added = addEntity(text, made.grid, `${made.name} (${where})`);
  const lines = added.text.split("\n");
  while (lines.length && lines[lines.length - 1].trim() === "") lines.pop();
  lines.push("[entity.BrushOverride]");
  if (made.cell) lines.push(`cell = [${made.cell.join(", ")}]`);
  else {
    lines.push(`chunk = [${(made.chunk || []).join(", ")}]`);
    if (made.generator) lines.push(line("generator", made.generator));
  }
  lines.push(line("name", made.name));
  for (const name of carry) {
    const component = components.find((c) => c.name === name);
    if (!component || name === "BrushOverride") continue;
    lines.push(`[entity.${name}]`, ...component.text.split("\n").filter((l) => l.trim() !== ""));
  }
  lines.push("");
  return { text: lines.join("\n"), index: added.index };
}

/**
 * `model` (an override of what a brush made) with the components the world
 * says it has (`components`, the brush's) that its file doesn't write,
 * after its own: each `brush: true`, its fields `default: true` (shown
 * dimmed, as not written). An edit to one copies it whole into the file
 * first (an override's component replaces the brush's whole).
 * @template {{ components: { name: string, fields: any[] }[] }} M
 * @param {M} model @param {ComponentText[]} components @param {any} [defaults] @returns {M}
 */
function withBrushComponents(model, components, defaults = {}) {
  const own = new Set(model.components.map((c) => c.name));
  const missing = components.filter((c) => !own.has(c.name) && c.name !== "BrushOverride");
  if (!missing.length) return model;
  const shown = madeModel({ grid: 0, name: "brush" }, missing, defaults);
  const added = (shown ? shown.components : []).map((c) => ({
    ...c,
    brush: true,
    fields: c.fields.map((/** @type {any} */ f) => ({ ...f, default: true })),
  }));
  return { ...model, components: [...model.components, ...added] };
}

/** A component's table, or one in it: `[entity.Name]`, `[entity.Name.more]`. */
const PART = /^\s*\[\s*entity\s*\.\s*([A-Za-z_][A-Za-z0-9_]*)\s*(?:\.\s*([^\]]*?)\s*)?\]\s*(#.*)?$/;

/**
 * A scene's text in parts, to compare: what isn't an entity's, and each
 * entity's head and components (their lines under `[entity.X]`, a table
 * `[entity.X.y]` as `[y]`). Without blank lines and comments. Null: written
 * in a way this doesn't take apart.
 * @param {string} text @returns {{ rest: string, entities: { head: string, components: Map<string, string> }[] } | null}
 */
function sceneParts(text) {
  if (/"""|'''/.test(text)) return null; // a blank line or a `#` may be in one
  const lines = text.split(/\r?\n/);
  const said = (/** @type {string[]} */ some) => some.filter((line) => !/^\s*(#.*)?$/.test(line));
  const rest = [];
  const list = [];
  let from = 0;
  for (const [start, end] of entityRanges(lines)) {
    rest.push(...lines.slice(from, start));
    from = end;
    /** @type {string[]} */
    const head = [];
    /** @type {Map<string, string[]>} */
    const components = new Map();
    let into = head;
    for (const line of said(lines.slice(start + 1, end))) {
      if (!COMPONENT.test(line)) {
        into.push(line);
        continue;
      }
      const part = line.match(PART);
      if (!part) return null;
      const known = components.get(part[1]);
      into = known ?? [];
      if (part[2] !== undefined) into.push(`[${part[2]}]`);
      else if (known) return null; // its own lines after a table's of it
      components.set(part[1], into);
    }
    list.push({ head: head.join("\n"), components: new Map([...components].map(([name, body]) => [name, body.join("\n")])) });
  }
  rest.push(...lines.slice(from));
  return { rest: said(rest).join("\n"), entities: list };
}

/**
 * What an edit from `before` to `after` changed, if it's only entities'
 * components: each with its text as it is now (null: taken away). Null if
 * anything else changed too (an entity, its name or parent, a track, a
 * generator): the whole scene is sent then.
 * @param {string} before @param {string} after
 * @returns {{ entity: number, component: string, value: string | null }[] | null}
 */
function componentEdits(before, after) {
  const [old, now] = [sceneParts(before), sceneParts(after)];
  if (!old || !now || old.rest !== now.rest || old.entities.length !== now.entities.length) return null;
  const edits = [];
  for (const [entity, { head, components }] of now.entities.entries()) {
    const was = old.entities[entity];
    if (was.head !== head) return null;
    for (const [component, value] of components) {
      if (was.components.get(component) !== value) edits.push({ entity, component, value });
    }
    for (const component of was.components.keys()) {
      if (!components.has(component)) edits.push({ entity, component, value: null });
    }
  }
  return edits;
}

module.exports = {
  componentEdits,
  removeComponentKey,
  csgObjectOf,
  faceBrushes,
  csgMaterials,
  setFaceBrush,
  setFaceBrushes,
  faceModel,
  setFaceField,
  FACE_SECTION,
  layersInfo,
  withLayers,
  setVoxels,
  textIfStill,
  withBrushComponents,
  withoutToolFields,
  madeModel,
  addOverride,
  helperRun,
  setTranslation,
  setTransform,
  setCsgSize,
  setCsgMesh,
  entityModel,
  behaviourNames,
  behaviourInfo,
  behaviourRuns,
  setBehaviours,
  parseValue,
  formatValue,
  setComponentKey,
  addComponent,
  removeComponent,
  entityRanges,
  entities,
  hierarchy,
  subtree,
  addEntity,
  addAt,
  withEffects,
  setEffectValue,
  valuesElsewhere,
  deleteEntity,
  renameEntity,
  reparentEntity,
  copyEntities,
  pasteEntities,
  tracks,
  animations,
  fps,
  trackFields,
  keyTrack,
  editTrack,
  editAnimation,
  editMachine,
  dropAsset,
  setFps,
  MAIN,
  DEFAULT_FPS,
};
