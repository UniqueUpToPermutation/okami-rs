// @ts-check
// Where a new Properties tab opens (propertiesView.js): plain, for tests.
"use strict";

/**
 * Below the editor when it's the only group and taller than wide (a
 * portrait window, or a tall editor), else beside it. `size`: the newest
 * size an okami editor reported of itself (the scene editor's viewport),
 * filling its group, so the editor area's shape; unknown: beside.
 * @param {number} groups the editor groups open
 * @param {{ width: number, height: number } | null} size
 * @returns {"below" | "beside"}
 */
function placement(groups, size) {
  return groups === 1 && size !== null && size.height > size.width ? "below" : "beside";
}

module.exports = { placement };
