// @ts-check
// What scene files are called: a scene (`level.scene.toml`) or a prefab
// (`crate.prefab.toml`, a scene meant to be placed in others). The same
// file and importer; the name says how it's meant to be used (okami-asset's
// SCENE_EXTENSIONS). Plain, for tests.
"use strict";

/** The suffixes, with their dot. */
const SCENE_SUFFIXES = [".scene.toml", ".prefab.toml"];

/** Whether `name` (a path or file name) is a scene file, any case. @param {string} name */
function isScene(name) {
  const lower = name.toLowerCase();
  return SCENE_SUFFIXES.some((suffix) => lower.endsWith(suffix));
}

/** `name`'s base name without its scene suffix (`crate` of `props/crate.prefab.toml`). @param {string} name */
function sceneStem(name) {
  const base = name.split(/[\\/]/).pop() || name;
  const suffix = SCENE_SUFFIXES.find((s) => base.toLowerCase().endsWith(s));
  return suffix ? base.slice(0, -suffix.length) : base;
}

/** Whether `name` is a prefab (`.prefab.toml`). @param {string} name */
function isPrefab(name) {
  return name.toLowerCase().endsWith(".prefab.toml");
}

module.exports = { SCENE_SUFFIXES, isScene, sceneStem, isPrefab };
