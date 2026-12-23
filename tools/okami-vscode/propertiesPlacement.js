// @ts-check
// Where a new Properties tab opens (propertiesView.js): plain, for tests.
"use strict";

/**
 * Below the active editor when it's taller than wide (its group split
 * downward), else beside it. `size`: the newest size an okami editor
 * reported of itself (the scene editor's viewport, filling its group);
 * unknown: beside.
 * @param {{ width: number, height: number } | null} size
 * @returns {"below" | "beside"}
 */
function placement(size) {
  return size !== null && size.height > size.width ? "below" : "beside";
}

/** VS Code's command focusing the editor group in column `column` (1 to 8), if there is one. @param {number} column */
function focusGroupCommand(column) {
  const names = ["First", "Second", "Third", "Fourth", "Fifth", "Sixth", "Seventh", "Eighth"];
  const name = names[column - 1];
  return name ? `workbench.action.focus${name}EditorGroup` : null;
}

module.exports = { placement, focusGroupCommand };
