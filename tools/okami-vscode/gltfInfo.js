// @ts-check
// What the Animation Tree editor offers of a character's glTF file: its
// animations and its skeleton's joints, read from the file's JSON. No
// `vscode` import, so it's testable with plain Node (`npm test`).
"use strict";

const fs = require("fs");

/** The start of a `.glb`: "glTF", and its first chunk's kind, "JSON". */
const GLB = 0x46546c67;
const JSON_CHUNK = 0x4e4f534a;

/**
 * The JSON of the glTF file `full` (a `.glb`'s without reading the rest).
 * @param {string} full
 */
function readJson(full) {
  const file = fs.openSync(full, "r");
  try {
    const head = Buffer.alloc(20);
    if (fs.readSync(file, head, 0, 20, 0) < 20 || head.readUInt32LE(0) !== GLB) return JSON.parse(fs.readFileSync(full, "utf8"));
    if (head.readUInt32LE(16) !== JSON_CHUNK) throw new Error("not a glTF file");
    const length = head.readUInt32LE(12);
    if (length > fs.fstatSync(file).size) throw new Error("cut short");
    const json = Buffer.alloc(length);
    fs.readSync(file, json, 0, length, 20);
    return JSON.parse(json.toString("utf8"));
  } finally {
    fs.closeSync(file);
  }
}

/**
 * The animations of the glTF file `full` (each its name and how long it
 * is), and its first skin's joints, by name.
 * @param {string} full
 * @returns {{ clips: { name: string, seconds: number }[], joints: string[] }}
 */
function gltfInfo(full) {
  const gltf = readJson(full);
  const clips = (gltf.animations || [])
    .filter((/** @type {any} */ a) => typeof a.name === "string")
    .map((/** @type {any} */ a) => {
      const ends = (a.samplers || []).map((/** @type {any} */ s) => Number(gltf.accessors?.[s.input]?.max?.[0]) || 0);
      return { name: a.name, seconds: Math.max(0, ...ends) };
    });
  const joints = (gltf.skins?.[0]?.joints || []).map((/** @type {number} */ i) => gltf.nodes?.[i]?.name).filter((/** @type {any} */ n) => typeof n === "string");
  return { clips, joints };
}

/**
 * The glTF files an animation tree's text names (`models/person.glb`, or
 * one of its clips, `models/person.glb#anim.Walk`).
 * @param {string} text @returns {string[]}
 */
function modelsNamed(text) {
  const names = [...text.matchAll(/["']([^"'#\n]+\.(?:glb|gltf))(?:#[^"'\n]*)?["']/gi)].map((m) => m[1]);
  return [...new Set(names)];
}

module.exports = { gltfInfo, modelsNamed };
