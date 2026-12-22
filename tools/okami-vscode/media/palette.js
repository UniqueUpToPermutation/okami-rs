// @ts-check
// The Palette view's page (paletteView.js): the brushes as tiles; a click
// picks one, a digit over one gives it that key.
"use strict";

// @ts-ignore: given by VS Code to webviews
const vscode = acquireVsCodeApi();
const tiles = /** @type {HTMLElement} */ (document.getElementById("tiles"));
const empty = /** @type {HTMLElement} */ (document.getElementById("empty"));
/** The kind of the tile under the pointer (or focused): a digit pressed gives it the key. @type {string | null} */
let hovered = null;

/**
 * @typedef {{ kind: string, src: string | null, key: string | null, current: boolean, style: { size: string, position: string } }} Tile
 * @param {Tile[]} items @param {string | null} message
 */
function show(items, message) {
  tiles.replaceChildren(
    ...items.map((item) => {
      const tile = document.createElement("button");
      tile.className = item.current ? "tile current" : "tile";
      tile.title = `${item.kind}${item.src ? "" : " (picture not built)"}\nHover and press 1–9 to bind a key; Backspace unbinds`;
      const picture = document.createElement("div");
      picture.className = "picture";
      if (item.src) {
        picture.style.backgroundImage = `url("${item.src}")`;
        picture.style.backgroundSize = item.style.size;
        picture.style.backgroundPosition = item.style.position;
      } else {
        picture.textContent = item.kind.slice(0, 1).toUpperCase();
      }
      tile.append(picture);
      if (item.kind) {
        const name = document.createElement("div");
        name.className = "name";
        name.textContent = item.kind;
        tile.append(name);
      }
      if (item.key) {
        const key = document.createElement("div");
        key.className = "key";
        key.textContent = item.key;
        tile.append(key);
      }
      tile.addEventListener("click", () => vscode.postMessage({ type: "pick", kind: item.kind }));
      const enter = () => (hovered = item.kind);
      const leave = () => {
        if (hovered === item.kind) hovered = null;
      };
      tile.addEventListener("mouseenter", enter);
      tile.addEventListener("focus", enter);
      tile.addEventListener("mouseleave", leave);
      tile.addEventListener("blur", leave);
      return tile;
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
  if (message && message.type === "palette") show(Array.isArray(message.items) ? message.items : [], message.empty || null);
});
vscode.postMessage({ type: "ready" });
