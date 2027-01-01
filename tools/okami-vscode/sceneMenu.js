// @ts-check
// The scene editor's viewport menu (a right click that doesn't drag,
// media/sceneView.js): Add Entity ▸ Light (▸ Directional, Point), Camera, the first person character, Voxel Grid, Pixel Grid,
// Particles (▸ the project's effects), CSG (▸ Object, Box, Wedge),
// and prefabs, the ones placed lately first (this window's project:
// workspaceState), then the content folder's others. What's picked is
// placed on the ground under the click, as a drop is (`place` → `placed`,
// sceneEdits.addAt).
"use strict";

const fs = require("fs");
const path = require("path");
const { remember } = require("./recentScenes");
const { sceneStem } = require("./sceneFiles");

/** workspaceState key: the prefabs placed (absolute paths), most recent first. */
const KEY = "okami.recentPrefabs";
/** Prefabs the menu offers at most. */
const MAX_ITEMS = 12;
/** Effects it offers at most (the others: dragged from the content browser). */
const MAX_EFFECTS = 24;
const PREFAB = ".prefab.toml";
const EFFECT = ".particles.toml";
/** Folders not searched for prefabs. */
const SKIP = new Set(["node_modules", "target"]);

/**
 * What Add Entity makes, besides prefabs: the menu's label and
 * `sceneEdits.addAt`'s `what`, or a submenu of such (`items`); each its
 * `icon` (one of media/menuIcons.js).
 * @type {{ label: string, icon: string, what?: string, needs?: string, items?: { what: string, label: string, icon: string }[] }[]}
 */
const KINDS = [
  {
    label: "Light",
    icon: "lightbulb",
    items: [
      { what: "directional_light", label: "Directional", icon: "sun" },
      { what: "point_light", label: "Point", icon: "lightbulb" },
    ],
  },
  { what: "camera", label: "Camera", icon: "device-camera-video" },
  { what: "trigger_box", label: "Trigger Box", icon: "symbol-event" },
  // The engine's prefab: offered where the game has registered it (okami-character).
  { what: "first_person", label: "First Person Character", icon: "person", needs: "FirstPerson" },
  { what: "voxel_grid", label: "Voxel Grid", icon: "symbol-method" },
  { what: "pixel_grid", label: "Pixel Grid", icon: "table" },
  {
    // okami's docs/design/csg.md: a box or wedge goes under the CSG object
    // clicked (or the object of the primitive clicked); else a new object.
    label: "CSG",
    icon: "combine",
    items: [
      { what: "csg_object", label: "Object", icon: "combine" },
      { what: "csg_box", label: "Box", icon: "box" },
      { what: "csg_wedge", label: "Wedge", icon: "wedge" },
    ],
  },
];

/**
 * Every file ending in `suffix` under the content folder `root`, relative
 * and `/` separated, sorted (hidden folders skipped).
 * @param {string} root @param {string} suffix
 * @returns {string[]}
 */
function listFiles(root, suffix) {
  /** @type {string[]} */
  const found = [];
  /** @param {string} dir @param {string} rel @param {number} depth */
  const walk = (dir, rel, depth) => {
    let entries = [];
    try {
      entries = fs.readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      if (entry.name.startsWith(".")) continue;
      const child = rel ? `${rel}/${entry.name}` : entry.name;
      if (entry.isDirectory()) {
        if (!SKIP.has(entry.name) && depth < 12) walk(path.join(dir, entry.name), child, depth + 1);
      } else if (entry.name.endsWith(suffix)) {
        found.push(child);
      }
    }
  };
  walk(root, "", 0);
  return found.sort();
}

/** The content folder's prefabs. @param {string} root */
const listPrefabs = (root) => listFiles(root, PREFAB);
/** Its particle effects. @param {string} root */
const listEffects = (root) => listFiles(root, EFFECT);

/**
 * Particles ▸ the effects `found` (paths in the content folder), by name,
 * their folders beside them; none: a row saying so.
 * @param {string[]} found
 * @returns {{ label: string, icon: string, items: { what?: string, label: string, icon?: string, detail?: string, path?: string }[] }}
 */
function effectItems(found) {
  const items = found.slice(0, MAX_EFFECTS).map((p) => ({
    what: "particles",
    label: path.posix.basename(p, EFFECT),
    icon: "sparkle",
    detail: p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "",
    path: p,
  }));
  return { label: "Particles", icon: "sparkle", items: items.length ? items : [{ label: `No effects (${EFFECT.slice(1)} files) in the content folder` }] };
}

/**
 * The prefabs the menu offers: those placed lately (`recent`, absolute
 * paths, most recent first) that are in `found` (paths in the content
 * folder `root`), then the rest of `found`; never `self` (the scene
 * edited: not inside itself); at most `max`. Each by its stem, its folder
 * beside it.
 * @param {string[]} recent @param {string[]} found @param {string} root @param {string | null} self
 * @param {number} [max]
 * @returns {{ path: string, label: string, folder: string, recent: boolean }[]}
 */
function prefabItems(recent, found, root, self, max = MAX_ITEMS) {
  const inRoot = new Set(found);
  const rel = (/** @type {string} */ file) => path.relative(root, file).split(path.sep).join("/");
  const lately = recent.map(rel).filter((p) => inRoot.has(p));
  const order = [...lately, ...found.filter((p) => !lately.includes(p))].filter((p) => p !== self);
  return order.slice(0, max).map((p) => ({
    path: p,
    label: sceneStem(p),
    folder: p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "",
    recent: lately.includes(p),
  }));
}

/** @type {import("vscode").ExtensionContext | null} */
let state = null;

/** Keep the recent prefabs in `context`'s workspace state. @param {import("vscode").ExtensionContext} context */
function register(context) {
  state = context;
}

/** The prefabs placed lately (absolute paths), most recent first. */
function recentPrefabs() {
  return state ? state.workspaceState.get(KEY, /** @type {string[]} */ ([])) : [];
}

/** The prefab `file` (absolute) was placed: first in the list. @param {string} file */
function recordPrefab(file) {
  if (!state) return;
  const list = recentPrefabs();
  if (list[0] !== file) state.workspaceState.update(KEY, remember(list, file, 30)).then(undefined, () => {});
}

/**
 * What the menu shows for the scene `self` (its path in the content folder
 * `root`): the kinds (Particles after Light) and the prefabs. A kind that
 * needs a component is there only if the game's `components` have it.
 * @param {string} root @param {string | null} self @param {string[]} [components]
 */
function menu(root, self, components = []) {
  const [light, ...others] = KINDS.filter((kind) => !kind.needs || components.includes(kind.needs));
  return { kinds: [light, effectItems(listEffects(root)), ...others], prefabs: prefabItems(recentPrefabs(), listPrefabs(root), root, self) };
}

module.exports = { register, menu, recordPrefab, listPrefabs, listEffects, effectItems, prefabItems, KINDS };
