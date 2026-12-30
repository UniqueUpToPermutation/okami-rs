// @ts-check
// Values as the helper says them (docs/design/scene-session.md): TOML text,
// a component's `key = value` lines, the scene's own tables (`[[track]]`);
// read, and written for it.
"use strict";

/**
 * A number as a scene file writes it: up to 4 decimals, no trailing zeros.
 * @param {number} x
 */
function number(x) {
  const s = String(Number(x.toFixed(4)));
  return s === "-0" ? "0" : s;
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
 * An object as a TOML inline table (nested ones too). Null if a value
 * can't be written.
 * @param {Record<string, any>} table @returns {string | null}
 */
function inlineTable(table) {
  const parts = [];
  for (const [key, value] of Object.entries(table)) {
    const text = value && typeof value === "object" && !Array.isArray(value) ? inlineTable(value) : formatValue(value);
    if (text === null || !/^[A-Za-z0-9_-]+$/.test(key)) return null;
    parts.push(`${key} = ${text}`);
  }
  return parts.length ? `{ ${parts.join(", ")} }` : "{}";
}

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

/**
 * The `key = value` lines of `text` (up to its first table's header): each
 * key and its value's text, without comments.
 * @param {string} text @returns {{ key: string, text: string }[]}
 */
function entries(text) {
  const lines = text.split("\n");
  const out = [];
  for (let i = 0; i < lines.length; ) {
    if (/^\s*\[/.test(lines[i])) break;
    const key = keyOf(lines[i]);
    const count = key === null ? 1 : valueLines(lines.slice(i));
    if (key !== null) {
      const written = lines.slice(i, i + count).join("\n");
      // (An array's lines each keep their own place.)
      out.push({ key, text: written.slice(written.indexOf("=") + 1).split("\n").map(stripComment).join("\n").trim() });
    }
    i += count;
  }
  return out;
}

/**
 * The `[[part]]` tables of `text`, each as an object (a value not readable
 * here: undefined).
 * @param {string} text @returns {Record<string, any>[]}
 */
function tables(text) {
  const own = text.split(/^\s*\[\[[^\]]*\]\].*$/m).slice(1);
  return own.map((t) => Object.fromEntries(entries(t).map((e) => [e.key, parseValue(e.text, true)])));
}

module.exports = { parseValue, formatValue, inlineTable, inlineEntries, entries, tables };
