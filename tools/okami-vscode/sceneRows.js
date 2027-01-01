// @ts-check
// The Scene panel's rows, in order: the scene's entities by `parent`, and
// under a grid what its brushes made, a group per cell or chunk (on a
// terrain, one for all that's placed). No
// `vscode` here.
"use strict";

const { entityIcon } = require("./sceneModel");
const { hierarchy } = require("./entityTree");

/** The components whose brushes make entities. */
const GRIDS = ["VoxelGrid", "PixelGrid", "PointBrushes"];
/** Who shares an entity (okami-ecs `marks.rs`), in words: what's under it goes by it too. */
const MARKS = { Server: "server", Client: "client", Disabled: "disabled" };

/**
 * A row: an entity of the file's (`entity`, its id), an entity a brush
 * `made`, or everything a cell's brush or chunk's generator made (`group`,
 * like `made`). `children`: it has some, the rows after it, deeper;
 * `folded`: they aren't shown until it's opened.
 * @typedef {import("./sceneModel").MadeRef} MadeRef
 * @typedef {{
 *   id: string, depth: number, label: string, icon: string, tooltip: string, description?: string,
 *   children: boolean, folded: boolean, entity?: number, made?: MadeRef, group?: boolean,
 * }} Row
 */

/** An entity's row. @param {number} entity */
const entityId = (entity) => `entity ${entity}`;
/** Which cell's or chunk's a made entity is, in its grid; what's placed on a terrain is one group. @param {MadeRef} ref */
const groupId = (ref) => (ref.point !== undefined ? `${ref.grid}/placed` : ref.cell ? `${ref.grid}/cell ${ref.cell.join(",")}` : `${ref.grid}/chunk ${(ref.chunk || []).join(",")} ${ref.generator || ""}`);
/** A made entity's row. @param {MadeRef} ref */
const madeId = (ref, name = ref.name) => `${groupId(ref)}/${ref.point !== undefined ? `${ref.point}/` : ""}${name}`;

/**
 * @param {import("./entityTree").ListedEntity[]} list
 * @param {{ made: MadeRef, parent?: string }[]} madeList
 * @returns {Row[]}
 */
function sceneRows(list, madeList) {
  const tree = hierarchy(list);
  const byId = new Map(list.map((e) => [e.index, e]));
  /** What brushes made: by grid, then by group. @type {Map<number, Map<string, { made: MadeRef, parent?: string }[]>>} */
  const grids = new Map();
  for (const item of madeList) {
    const { grid } = item.made;
    if (!byId.get(grid)?.components.some((c) => GRIDS.includes(c))) continue;
    const groups = grids.get(grid) ?? new Map();
    grids.set(grid, groups);
    const id = groupId(item.made);
    groups.set(id, [...(groups.get(id) ?? []), item]);
  }
  /** @type {Row[]} */
  const rows = [];
  const seen = new Set();
  const entity = (/** @type {number} */ index, /** @type {number} */ depth) => {
    const e = byId.get(index);
    if (!e || seen.has(index)) return;
    seen.add(index);
    const label = e.name ?? `entity ${index + 1}`;
    const under = tree.children.get(index) ?? [];
    const groups = grids.get(index) ?? new Map();
    const children = under.length + groups.size > 0;
    const marks = Object.entries(MARKS).flatMap(([component, word]) => (e.components.includes(component) ? [word] : []));
    rows.push({
      id: entityId(index),
      depth,
      label,
      icon: entityIcon(e.components, children),
      tooltip: e.name === null ? `${label} (no name)` : label,
      ...(marks.length ? { description: marks.join(", ") } : {}),
      children,
      folded: false,
      entity: index,
    });
    for (const child of under) entity(child, depth + 1);
    for (const [id, items] of groups) group(id, items, depth + 1);
  };
  const group = (/** @type {string} */ id, /** @type {{ made: MadeRef, parent?: string }[]} */ items, /** @type {number} */ depth) => {
    const { made } = items[0];
    const placed = made.point !== undefined;
    const at = (made.cell || made.chunk || []).join(", ");
    rows.push({
      id,
      depth,
      label: placed ? "placed" : made.cell ? `cell ${at}` : `chunk ${at}`,
      icon: placed ? "location" : made.cell ? "symbol-array" : "layers",
      tooltip: placed ? "What's placed on it: its points (Points), each made by its brush (PointBrushes)" : made.cell ? `What the brush of cell ${at} made` : `What ${made.generator} made for chunk ${at}`,
      description: placed ? `${new Set(items.map((i) => i.made.point)).size}` : made.cell ? "made" : `made by ${made.generator}`,
      children: true,
      folded: true,
      made,
      group: true,
    });
    /** By the row of what they're under (none listed: the group). @type {Map<string | undefined, typeof items>} */
    const under = new Map();
    const ids = new Set(items.map((i) => madeId(i.made)));
    for (const item of items) {
      const above = item.parent === undefined ? undefined : madeId(item.made, item.parent);
      const parent = above !== undefined && ids.has(above) ? above : undefined;
      under.set(parent, [...(under.get(parent) ?? []), item]);
    }
    const add = (/** @type {string | undefined} */ parent, /** @type {number} */ depth) => {
      for (const { made } of under.get(parent) ?? []) {
        rows.push({
          id: madeId(made),
          depth,
          label: placed ? `${made.name} ${made.point}` : made.name,
          icon: "symbol-misc",
          tooltip: `${made.name}: made by the brush (not in the file). An edit writes an override.`,
          description: "made",
          children: under.has(madeId(made)),
          folded: true,
          made,
        });
        add(madeId(made), depth + 1);
      }
    };
    add(undefined, depth + 1);
  };
  for (const root of tree.roots) entity(root, 0);
  return rows;
}

module.exports = { sceneRows, entityId, madeId };
