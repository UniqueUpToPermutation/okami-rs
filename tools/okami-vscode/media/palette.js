// @ts-check
// The Brush Palette view's page (paletteView.js): the brushes as tiles; a click
// picks one, a digit over one gives it that key.
"use strict";

// @ts-ignore: given by VS Code to webviews
const vscode = acquireVsCodeApi();
const tiles = /** @type {HTMLElement} */ (document.getElementById("tiles"));
const empty = /** @type {HTMLElement} */ (document.getElementById("empty"));
/** The kind of the tile under the pointer (or focused): a digit pressed gives it the key. @type {string | null} */
let hovered = null;
/** A brush type with no picture (no icon, or not built yet): a plain paintbrush, in the theme's colour. */
const BRUSH = `<svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M20.5 3.5 11 13"/><path d="M14.5 3.5c1.5-.8 4.6 2.6 3.9 3.9L12.6 14l-2.6-2.6z" fill="currentColor" fill-opacity=".25"/><path d="M9.6 12.6c-2.4-.2-4.1 1.4-4.3 3.6-.2 1.7-.9 2.6-2.3 3.3 3.3 1.3 7.4.6 8.6-2.1.6-1.5.3-3.1-.6-3.9z" fill="currentColor" fill-opacity=".55"/></svg>`;

/** Adds something to the palette. */
const PLUS = `<svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M12 5v14M5 12h14"/></svg>`;

/**
 * @typedef {{ kind: string, label?: string, image: string | null, src: string | null, key: string | null, current: boolean, add?: boolean, style: { size: string, position: string } }} Tile
 * @param {{ set: string | null, builtIn?: boolean, items: Tile[] }[]} groups @param {string | null} message
 */
function show(groups, message) {
  // Set names only when there's more than one group to tell apart (or it's one that's always there).
  const named = groups.length > 1 || groups.some((g) => g.builtIn);
  tiles.replaceChildren(
    ...groups.flatMap((group) => {
      const heading = document.createElement("div");
      heading.className = "set";
      heading.textContent = `${group.set ?? "other"}${group.builtIn ? " (built in)" : ""}`;
      if (group.builtIn) heading.title = "Every CSG object has this set: the materials its faces use. Drop a material on a face to add one.";
      const grid = document.createElement("div");
      grid.className = "grid";
      grid.append(...group.items.map(tile));
      return named ? [heading, grid] : [grid];
    }),
  );
  empty.textContent = message || "";
  empty.style.display = message ? "block" : "none";
}

window.addEventListener("keydown", (e) => {
  if (hovered === null || e.ctrlKey || e.metaKey || e.altKey) return;
  if (/^[1-9]$/.test(e.key)) {
    e.preventDefault();
    vscode.postMessage({ type: "assign", kind: hovered, digit: e.key });
  } else if (e.key === "Backspace" || e.key === "Delete" || e.key === "0") {
    e.preventDefault();
    vscode.postMessage({ type: "assign", kind: hovered, digit: null });
  }
});

window.addEventListener("message", (event) => {
  const message = event.data;
  if (message && message.type === "palette") show(Array.isArray(message.groups) ? message.groups : [], message.empty || null);
});
vscode.postMessage({ type: "ready" });

/** One brush's tile. @param {Tile} item */
function tile(item) {
  const button = document.createElement("button");
  button.className = item.current ? "tile current" : "tile";
  const face = /^(brush|type|material):/.test(item.kind);
  const how = face
    ? "Click: the selected face gets it; Ctrl/Cmd-click: its brush taken away\nHover and press 1–9 to bind a key (face mode); Backspace unbinds\nDouble-click to open its definition"
    : "Hover and press 1–9 to bind a key; Backspace unbinds\nDouble-click to open its definition";
  const ground = /^(layer|plant|place):/.test(item.kind);
  const does = item.kind.startsWith("plant:") ? "plants it on the terrain (Ctrl/Cmd: thins it out)" : item.kind.startsWith("place:") ? "places it on the terrain (Ctrl/Cmd: takes it away)" : "paints the terrain with it";
  button.title = ground ? `${item.label}\nClick: brush mode ${does}\nHover and press 1–9 to bind a key; Backspace unbinds` : `${item.label ?? item.kind}${item.image && !item.src ? " (picture not built)" : ""}\n${how}`;
  if (item.add) button.title = "Add a prefab to place on the terrain (trees, boulders)";
  const picture = document.createElement("div");
  picture.className = "picture";
  if (item.src) {
    picture.style.backgroundImage = `url("${item.src}")`;
    picture.style.backgroundSize = item.style.size;
    picture.style.backgroundPosition = item.style.position;
  } else {
    picture.innerHTML = item.add ? PLUS : BRUSH;
    picture.classList.add("plain");
  }
  button.append(picture);
  if (item.kind) {
    const name = document.createElement("div");
    name.className = "name";
    name.textContent = item.label ?? item.kind;
    button.append(name);
  }
  if (item.key) {
    const key = document.createElement("div");
    key.className = "key";
    key.textContent = item.key;
    button.append(key);
  }
  button.addEventListener("click", (e) => vscode.postMessage({ type: "pick", kind: item.kind, remove: e.ctrlKey || e.metaKey }));
  button.addEventListener("dblclick", () => vscode.postMessage({ type: "open", kind: item.kind, set: item.set }));
  const enter = () => (hovered = item.add ? null : item.kind);
  const leave = () => {
    if (hovered === item.kind) hovered = null;
  };
  button.addEventListener("mouseenter", enter);
  button.addEventListener("focus", enter);
  button.addEventListener("mouseleave", leave);
  button.addEventListener("blur", leave);
  return button;
}
