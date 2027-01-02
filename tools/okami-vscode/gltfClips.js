// @ts-check
// The animations of a content folder's glTF files, as the Timeline offers
// them (`clips { files }`): each clip's name and length, and the names of the
// skeleton's joints. Only a file's JSON is read, not its meshes and textures,
// and again only once the file has changed.
"use strict";

const fs = require("fs");
const path = require("path");

/** @typedef {{ path: string, clips: { name: string, seconds: number }[], joints: string[] }} ClipFile */

/** Of files read, by full path. @type {Map<string, { stamp: string, read: Omit<ClipFile, "path"> | null }>} */
const known = new Map();

/** The most JSON a file is read for, in bytes. */
const MOST = 64 * 1024 * 1024;

/** A .glb's JSON chunk, or a .gltf whole. @param {string} file @returns {any} */
function json(file) {
  if (/\.gltf$/i.test(file)) return JSON.parse(fs.readFileSync(file, "utf8"));
  const fd = fs.openSync(file, "r");
  try {
    const head = Buffer.alloc(20);
    if (fs.readSync(fd, head, 0, 20, 0) < 20 || head.toString("latin1", 0, 4) !== "glTF" || head.toString("latin1", 16, 20) !== "JSON") throw new Error("not a .glb");
    const length = head.readUInt32LE(12);
    if (length > MOST) throw new Error("its JSON is too long");
    const text = Buffer.alloc(length);
    fs.readSync(fd, text, 0, length, 20);
    return JSON.parse(text.toString("utf8"));
  } finally {
    fs.closeSync(fd);
  }
}

/** @param {any} gltf @returns {Omit<ClipFile, "path">} */
function clipsOf(gltf) {
  const clips = (gltf.animations || []).flatMap((/** @type {any} */ animation) => {
    if (typeof animation.name !== "string") return [];
    const ends = (animation.samplers || []).map((/** @type {any} */ s) => Number(gltf.accessors?.[s.input]?.max?.[0]) || 0);
    return [{ name: animation.name, seconds: Math.max(0, ...ends) }];
  });
  const joints = (gltf.skins?.[0]?.joints || []).map((/** @type {number} */ node) => gltf.nodes?.[node]?.name);
  return { clips, joints: joints.filter((/** @type {any} */ name) => typeof name === "string") };
}

/**
 * Those of the content folder `root`'s `files` that have animations. One that
 * can't be read has none (the content build says why).
 * @param {string} root @param {{ path: string, size: number, mtime: number }[]} files
 * @returns {ClipFile[]}
 */
function clipFiles(root, files) {
  return files.flatMap(({ path: name, size, mtime }) => {
    if (!/\.(glb|gltf)$/i.test(name)) return [];
    const file = path.join(root, ...name.split("/"));
    const stamp = `${size} ${mtime}`;
    let entry = known.get(file);
    if (entry?.stamp !== stamp) {
      let read = null;
      try {
        read = clipsOf(json(file));
      } catch {
        // No clips to offer.
      }
      entry = { stamp, read };
      known.set(file, entry);
    }
    return entry.read?.clips.length ? [{ path: name, ...entry.read }] : [];
  });
}

module.exports = { clipFiles };
