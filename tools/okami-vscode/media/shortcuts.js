// The scene editor's keys and mouse, as its help panel lists them
// (sceneView.js, "help"). A key added, changed or taken away there is here too.
"use strict";

/**
 * What to press, and what it does, by when it works. In a shortcut, `Mod` is
 * Cmd on a Mac and Ctrl elsewhere; ` / ` is between keys that do alike.
 * @type {{ title: string, when?: string, rows: [string, string][] }[]}
 */
export const SHORTCUTS = [
  {
    title: "View",
    rows: [
      ["Left or right drag", "Turn around the pivot"],
      ["Shift drag / Space drag / Middle drag", "Pan (in a flat view, a right drag too)"],
      ["Wheel", "Zoom"],
      ["C", "Fly camera on or off"],
    ],
  },
  {
    title: "Fly camera",
    when: "while the right button is held",
    rows: [
      ["Mouse", "Look around"],
      ["W / A / S / D", "Forward, left, back, right"],
      ["E / Q", "Up, down"],
      ["Shift", "Faster"],
      ["Wheel", "Change the speed"],
    ],
  },
  {
    title: "Selecting and editing",
    rows: [
      ["Click", "Select"],
      ["Mod Click", "Add to the selection, or take out"],
      ["Double-click", "Open Properties"],
      ["Right click", "Add an entity there"],
      ["Mod C / Mod X / Mod V", "Copy, cut, paste"],
      ["Mod D", "Duplicate"],
      ["Delete / Mod Backspace", "Delete"],
      ["Mod Z / Mod Shift Z", "Undo, redo"],
      ["Mod S", "Save"],
    ],
  },
  {
    title: "Gizmo",
    rows: [
      ["W / E / T", "Move, rotate, scale"],
      ["Mod while dragging", "Snap the other way"],
    ],
  },
  {
    title: "Transform by keys",
    when: "with something selected",
    rows: [
      ["G / R / S", "Move, rotate, scale with the pointer"],
      ["X / Y / Z", "Along that axis; again: its own axis; again: free"],
      ["Shift X / Shift Y / Shift Z", "Along the other two axes"],
      ["0–9 / . / -", "Type an exact amount"],
      ["Click / Enter / Space", "Done"],
      ["Right click / Escape", "Cancel"],
    ],
  },
  {
    title: "Brush mode",
    when: "with a grid, a CSG object or a mesh selected",
    rows: [["B", "Brush mode on or off"]],
  },
  {
    title: "Painting a grid",
    when: "in brush mode",
    rows: [
      ["Click / Drag", "Paint"],
      ["Mod Click / Mod drag", "Erase"],
      ["Shift while dragging", "Raise a rectangle into a box"],
      ["1–9", "The brush you gave that number in the palette"],
    ],
  },
  {
    title: "CSG objects and meshes",
    when: "in brush mode",
    rows: [
      ["Tab", "Next mode"],
      ["1 / 2 / 3", "A mesh's points, edges, faces"],
      ["1–9", "Face mode, on a CSG object: finish the face with that brush"],
      ["X", "X-ray, where vertices, points or edges are picked"],
      ["Mod Click / Mod drag", "Vertices: add to the selection"],
      ["Mod Alt drag", "Vertices: take out of the selection"],
      ["Drag a face", "Push it; one half of a cut face: extrude it"],
    ],
  },
  {
    title: "Mesh tools",
    when: "on selected vertices, edges or faces, in brush mode",
    rows: [
      ["D", "Subdivide edges, cutting the faces between them, or a face"],
      ["L", "Loop cut: from an edge, all the way round"],
      ["J", "Connect points: cut the face between them"],
      ["I", "Inset a face"],
      ["M", "Merge points into one"],
      ["Shift D", "Dissolve edges and points a flat face doesn't need"],
    ],
  },
  { title: "Help", rows: [["?", "This list on or off"]] },
];

/** What a key is called. @param {string} key @param {boolean} mac */
function keyName(key, mac) {
  if (key === "Mod") return mac ? "⌘" : "Ctrl";
  return mac ? ({ Shift: "⇧", Alt: "⌥" }[key] ?? key) : key;
}

/** The list as HTML (its words are all from here: nothing to escape). @param {boolean} mac */
export function shortcutsHtml(mac) {
  const keys = (/** @type {string} */ text) =>
    text
      .split(" / ")
      .map((one) => `<kbd>${one.split(" ").map((key) => keyName(key, mac)).join(" ")}</kbd>`)
      .join(" ");
  return SHORTCUTS.map(({ title, when, rows }) => {
    const lines = rows.map(([press, does]) => `<dt>${keys(press)}</dt><dd>${does}</dd>`).join("");
    return `<section><h3>${title}${when ? ` <small>${when}</small>` : ""}</h3><dl>${lines}</dl></section>`;
  }).join("");
}
