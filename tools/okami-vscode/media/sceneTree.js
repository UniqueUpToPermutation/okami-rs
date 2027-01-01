// @ts-check
// The Scene panel's page (sceneTree.js in the extension): the scene's
// entities as a tree of rows. It draws what it's sent (`tree`: every row, in
// order, each with its depth) and says what's done to it: `select`,
// `hover` (the row under the pointer: what the viewport outlines),
// `open` (a double-click), `command` (a key or a row's button), `drop`.
// A page of its own because VS Code's tree views never say what the
// pointer is over. Which rows are folded is the page's own.
"use strict";

import { ICONS } from "./menuIcons.js";

// @ts-ignore: given by VS Code to webviews
const vscode = acquireVsCodeApi();
const MAC = /mac/i.test(navigator.platform);
const list = /** @type {HTMLElement} */ (document.getElementById("rows"));
const empty = /** @type {HTMLElement} */ (document.getElementById("empty"));

/**
 * A row: an entity of the file (`entity`), or what a brush made
 * (`sceneRows.js` makes them).
 * @typedef {import("../sceneRows").Row} Row
 */

/** @type {Row[]} */
let rows = [];
/** The scene the rows are of (its folded rows are kept by it). */
let scene = "";
/** The rows selected, and the active one (the gizmo's). @type {Set<string>} */
let selected = new Set();
/** @type {string | null} */
let active = null;
/** The row the keyboard is on, and where a Shift-click's range begins. @type {string | null} */
let cursor = null;
/** @type {string | null} */
let anchor = null;
/** The row under the pointer, as last said. @type {string | null} */
let hovered = null;
/** The rows being dragged. @type {number[] | null} */
let dragged = null;
/**
 * Rows folded or unfolded by hand, by scene, then row; the others are as
 * they come (`Row.folded`).
 * @type {Record<string, Record<string, boolean>>}
 */
const folds = (vscode.getState() || {}).folds || {};
/** Each visible row's element. @type {Map<string, HTMLElement>} */
let elements = new Map();
/** The rows seen (none above them folded), in order. @type {Row[]} */
let shown = [];

/** @param {Row} row */
const isFolded = (row) => row.children && (folds[scene]?.[row.id] ?? row.folded);
const rowOf = (/** @type {string | null} */ id) => rows.find((r) => r.id === id);
const keepFolds = () => vscode.setState({ folds });
/** @param {Row} row @param {boolean} folded */
function fold(row, folded) {
  (folds[scene] ??= {})[row.id] = folded;
  keepFolds();
  draw();
}

/** Every row again. */
function draw() {
  shown = [];
  let under = Infinity; // below a folded row of this depth: not seen
  for (const row of rows) {
    if (row.depth > under) continue;
    under = isFolded(row) ? row.depth : Infinity;
    shown.push(row);
  }
  const at = list.scrollTop;
  elements = new Map(shown.map((row) => [row.id, element(row)]));
  list.replaceChildren(...elements.values());
  list.scrollTop = at;
  mark();
}

/** What's selected and where the keyboard is, on the rows there are. */
function mark() {
  for (const [id, e] of elements) {
    e.classList.toggle("selected", selected.has(id));
    e.classList.toggle("cursor", id === cursor);
    e.setAttribute("aria-selected", String(selected.has(id)));
    if (id === cursor) list.setAttribute("aria-activedescendant", e.id);
  }
}

/** One row's element. @param {Row} row */
function element(row) {
  const e = document.createElement("div");
  e.className = row.entity === undefined ? "row made" : "row";
  e.id = `row-${row.id}`;
  e.dataset.id = row.id;
  e.title = row.tooltip;
  e.style.paddingLeft = `${4 + row.depth * 12}px`;
  e.setAttribute("role", "treeitem");
  e.setAttribute("aria-level", String(row.depth + 1));
  const arrow = document.createElement("span");
  arrow.className = "arrow";
  if (row.children) {
    arrow.innerHTML = ICONS["chevron-right"];
    arrow.classList.toggle("open", !isFolded(row));
    e.setAttribute("aria-expanded", String(!isFolded(row)));
  }
  const icon = document.createElement("span");
  icon.className = "icon";
  icon.innerHTML = ICONS[row.icon] || "";
  const label = document.createElement("span");
  label.className = "label";
  label.textContent = row.label;
  e.append(arrow, icon, label);
  if (row.description) {
    const description = document.createElement("span");
    description.className = "description";
    description.textContent = row.description;
    e.append(description);
  }
  if (row.entity !== undefined) {
    e.draggable = true;
    // VS Code's menu for it (package.json `webview/context`).
    e.dataset.vscodeContext = JSON.stringify({ webviewSection: "sceneEntity", entity: row.entity });
    const actions = document.createElement("span");
    actions.className = "actions";
    actions.append(action("add", "Add Child Entity", "addChild", { entity: row.entity }), action("trash", "Delete Entity", "delete", { entity: row.entity }));
    e.append(actions);
  } else if (row.made && !row.group && row.made.point !== undefined) {
    // Placed on a terrain: its point can be taken away.
    e.dataset.vscodeContext = JSON.stringify({ webviewSection: "scenePlaced", made: row.made });
    const actions = document.createElement("span");
    actions.className = "actions";
    actions.append(action("trash", "Take Away", "delete", { made: row.made }));
    e.append(actions);
  }
  return e;
}

/** A button on a row. @param {string} icon @param {string} title @param {string} command @param {{ entity?: number, made?: import("../sceneModel").MadeRef }} on */
function action(icon, title, command, on) {
  const button = document.createElement("button");
  button.innerHTML = ICONS[icon];
  button.title = title;
  button.tabIndex = -1;
  button.setAttribute("aria-label", title);
  button.addEventListener("click", (e) => {
    e.stopPropagation();
    vscode.postMessage({ type: "command", command, ...on });
  });
  button.addEventListener("dblclick", (e) => e.stopPropagation());
  return button;
}

// ---- hovering --------------------------------------------------------------------------

/** The pointer is over row `id`, or none: said when it changes. @param {string | null} id */
function hover(id) {
  if (id === hovered) return;
  hovered = id;
  vscode.postMessage({ type: "hover", id });
}
/** The row an event is on. @param {Event} e @returns {Row | undefined} */
function rowAt(e) {
  const on = e.target instanceof Element ? /** @type {HTMLElement | null} */ (e.target.closest(".row")) : null;
  return on ? rowOf(on.dataset.id ?? null) : undefined;
}
// (Over, not enter on each row: rows drawn again under a still pointer say so too.)
list.addEventListener("pointerover", (e) => hover(rowAt(e)?.id ?? null));
document.documentElement.addEventListener("pointerleave", () => hover(null));

// ---- selecting -------------------------------------------------------------------------

/**
 * Select `ids`, the active one `on`; said to the extension. Made entities
 * are selected alone, and a cell's or chunk's row selects nothing.
 * @param {string[]} ids @param {string | null} on
 */
function select(ids, on) {
  const found = ids.map(rowOf);
  const made = rowOf(on);
  if (made?.made) {
    if (made.group) return;
    ids = [made.id];
  } else {
    ids = found.flatMap((r) => (r?.entity !== undefined ? [r.id] : []));
    if (on !== null && !ids.includes(on)) on = ids.length ? ids[ids.length - 1] : null;
  }
  selected = new Set(ids);
  active = on;
  mark();
  vscode.postMessage({ type: "select", ids, active });
}

/** The rows from the range's start to `id`, in order. @param {string} id */
function range(id) {
  const from = shown.findIndex((r) => r.id === (anchor ?? id));
  const to = shown.findIndex((r) => r.id === id);
  return shown.slice(Math.min(from < 0 ? to : from, to), Math.max(from, to) + 1).map((r) => r.id);
}

list.addEventListener("click", (e) => {
  const row = rowAt(e);
  if (!row) {
    select([], null);
    return;
  }
  cursor = row.id;
  if (e.target instanceof Element && e.target.closest(".arrow") && row.children) {
    fold(row, !isFolded(row));
    return;
  }
  const more = MAC ? e.metaKey : e.ctrlKey;
  if (e.shiftKey) {
    select(range(row.id), row.id);
    return;
  }
  anchor = row.id;
  if (more && selected.has(row.id)) {
    const left = [...selected].filter((id) => id !== row.id);
    select(left, active !== row.id ? active : (left[left.length - 1] ?? null));
  } else if (more) select([...selected, row.id], row.id);
  else {
    select([row.id], row.id);
    if (row.group) fold(row, !isFolded(row));
  }
  mark();
});
list.addEventListener("dblclick", (e) => {
  const row = rowAt(e);
  if (row && !row.group && !(e.target instanceof Element && e.target.closest(".arrow"))) vscode.postMessage({ type: "open" });
});

// ---- keys ------------------------------------------------------------------------------

/** The keyboard to row `row`, in view. @param {Row | undefined} row @param {KeyboardEvent} [e] selects it too */
function go(row, e) {
  if (!row) return;
  cursor = row.id;
  if (e && e.shiftKey) select(range(row.id), row.id);
  else if (e) {
    anchor = row.id;
    select([row.id], row.id);
  }
  mark();
  elements.get(row.id)?.scrollIntoView({ block: "nearest" });
}
/** The row above `row` in the tree. @param {Row} row */
const parentOf = (row) => shown.slice(0, shown.indexOf(row)).reverse().find((r) => r.depth < row.depth);

/** What's typed to find a row by its name's start, and when last. */
let typed = { text: "", at: -Infinity };

/** The command a key is, for what's selected. @param {KeyboardEvent} e @returns {string | null} */
function commandOf(e) {
  const mod = MAC ? e.metaKey : e.ctrlKey;
  if (e.altKey || e.shiftKey) return null;
  if (e.key === (MAC ? "Enter" : "F2") && !mod) return "rename";
  // Delete, or Cmd/Ctrl+Backspace (a Mac's delete key is Backspace).
  if ((e.key === "Delete" && !e.ctrlKey && !e.metaKey) || (e.key === "Backspace" && (e.ctrlKey || e.metaKey))) return "delete";
  return mod && e.key.toLowerCase() === "d" ? "duplicate" : null;
}

window.addEventListener("keydown", (e) => {
  const command = commandOf(e);
  if (command) {
    e.preventDefault();
    if (!e.repeat) vscode.postMessage({ type: "command", command });
    return;
  }
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  const at = shown.findIndex((r) => r.id === cursor);
  const row = shown[at];
  const page = Math.max(1, Math.floor(list.clientHeight / 22) - 1);
  const last = shown.length - 1;
  /** @type {Record<string, () => void>} */
  const keys = {
    ArrowDown: () => go(shown[Math.min(at + 1, last)], e),
    ArrowUp: () => go(shown[Math.max(at - 1, 0)], e),
    PageDown: () => go(shown[Math.min(at + page, last)], e),
    PageUp: () => go(shown[Math.max(at - page, 0)], e),
    Home: () => go(shown[0], e),
    End: () => go(shown[last], e),
    ArrowRight: () => row && row.children && (isFolded(row) ? fold(row, false) : go(shown[at + 1], e)),
    ArrowLeft: () => row && (row.children && !isFolded(row) ? fold(row, true) : go(parentOf(row), e)),
  };
  if (keys[e.key]) {
    e.preventDefault();
    keys[e.key]();
  } else if (e.key.length === 1 && e.key !== " ") {
    // Typed: the next row whose name starts with it.
    const now = performance.now();
    typed = { text: (now - typed.at < 800 ? typed.text : "") + e.key.toLowerCase(), at: now };
    const from = typed.text.length > 1 ? Math.max(at, 0) : at + 1;
    const turned = [...shown.slice(from), ...shown.slice(0, from)];
    go(turned.find((r) => r.label.toLowerCase().startsWith(typed.text)), e);
  }
});

// The keyboard given to the panel is the tree's.
window.addEventListener("focus", () => list.focus());

// VS Code runs Ctrl/Cmd+C, X and V in a webview as the page's copy, cut and
// paste events; one can come twice (the browser's and VS Code's): once.
/** @type {Record<string, number>} */
const lastClip = {};
for (const command of ["copy", "cut", "paste"]) {
  document.addEventListener(command, (e) => {
    e.preventDefault();
    const now = performance.now();
    if (now - (lastClip[command] ?? -Infinity) < 150) return;
    lastClip[command] = now;
    vscode.postMessage({ type: "command", command });
  });
}

// ---- dragging onto another row (its child), or below them all (to the top) ------------

/** The row a drop would go under, lit. @param {HTMLElement | null} on */
function aim(on) {
  for (const e of elements.values()) e.classList.toggle("target", e === on);
}
list.addEventListener("dragstart", (e) => {
  const row = rowAt(e);
  if (!row || row.entity === undefined || !e.dataTransfer) return;
  // All that's selected, if it's one of them.
  const ids = selected.has(row.id) ? [...selected] : [row.id];
  dragged = ids.flatMap((id) => rowOf(id)?.entity ?? []);
  e.dataTransfer.effectAllowed = "move";
  e.dataTransfer.setData("application/vnd.okami.entities", JSON.stringify(dragged));
  hover(null);
});
list.addEventListener("dragover", (e) => {
  if (!dragged) return;
  const row = rowAt(e);
  aim(row?.entity !== undefined ? (elements.get(row.id) ?? null) : null);
  if (!row || row.entity !== undefined) e.preventDefault(); // (not into what a brush made)
});
list.addEventListener("drop", (e) => {
  const row = rowAt(e);
  if (!dragged || (row && row.entity === undefined)) return;
  e.preventDefault();
  vscode.postMessage({ type: "drop", entities: dragged, parent: row?.entity ?? null });
});
list.addEventListener("dragend", () => {
  dragged = null;
  aim(null);
});

// ---- from the extension ----------------------------------------------------------------

window.addEventListener("message", ({ data: message }) => {
  if (!message) return;
  if (message.type === "tree") {
    const kept = rowOf(cursor);
    rows = message.rows;
    scene = message.scene;
    empty.style.display = message.open ? "none" : "block";
    if (!rowOf(cursor)) cursor = kept && rowOf(active) ? active : null;
    draw();
    // What was under the pointer is gone.
    if (hovered !== null && !elements.has(hovered)) hover(null);
  } else if (message.type === "selected") {
    selected = new Set(message.ids);
    active = message.active;
    if (active !== null) cursor = anchor = active;
    if (message.reveal && active !== null) reveal(active);
    mark();
  } else if (message.type === "collapse") {
    for (const row of rows) if (row.children) (folds[scene] ??= {})[row.id] = true;
    keepFolds();
    draw();
  }
});

/** Row `id` in view, what it's under unfolded. @param {string} id */
function reveal(id) {
  let at = rows.findIndex((r) => r.id === id);
  if (at < 0) return;
  let { depth } = rows[at];
  let opened = false;
  while (--at >= 0 && depth > 0) {
    if (rows[at].depth >= depth) continue;
    depth = rows[at].depth;
    if (!isFolded(rows[at])) continue;
    (folds[scene] ??= {})[rows[at].id] = false;
    opened = true;
  }
  if (opened) {
    keepFolds();
    draw();
  }
  elements.get(id)?.scrollIntoView({ block: "nearest" });
}

vscode.postMessage({ type: "ready" });
