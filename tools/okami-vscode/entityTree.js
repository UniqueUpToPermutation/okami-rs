// @ts-check
// The tree of a scene's entities, from the list of them (sceneCopy.js
// `list`). No `vscode` here.
"use strict";

/**
 * An entity as listed: `index` its number in the scene, its parent by name.
 * @typedef {{ index: number, name: string | null, parent: string | null, components: string[] }} ListedEntity
 */

/**
 * Each entity's children (by `index`), and the roots.
 * @param {ListedEntity[]} list @returns {{ roots: number[], children: Map<number, number[]> }}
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
 * @param {ListedEntity[]} list @param {number} index @returns {Set<number>}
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
 * @param {ListedEntity[]} list @param {string} base
 */
function uniqueName(list, base) {
  const taken = new Set(list.map((e) => e.name));
  if (!taken.has(base)) return base;
  for (let n = 2; ; n++) if (!taken.has(`${base} ${n}`)) return `${base} ${n}`;
}

module.exports = { hierarchy, subtree, uniqueName };
