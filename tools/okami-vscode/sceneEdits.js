// @ts-check
// Edits of an open scene, as the changes asked of the helper
// (docs/design/scene-session.md; okami-protocol's `EditChange`): Properties',
// what's dropped or added in the viewport, CSG faces'. Each is given the
// scene as it is told (sceneCopy.js) and returns the changes, or why it
// can't be done (`{ error }`). No `vscode` here.
"use strict";

const sceneModel = require("./sceneModel");
const { uniqueName } = require("./entityTree");
const { formatValue, inlineTable, entries } = require("./tomlValues");

const { componentOf, CSG, BRUSH_SETS, FACES, EMITTER, FACE_SECTION, OBJECT_BRUSH, MAKE_UNIQUE } = sceneModel;

/**
 * @typedef {import("./sceneCopy").SceneCopy} SceneCopy
 * @typedef {import("./sceneCopy").SceneEntity} SceneEntity
 * @typedef {import("./sceneCopy").ComponentText} ComponentText
 * @typedef {import("./sceneCopy").EditChange} EditChange
 * @typedef {{ error: string }} Refusal
 * @typedef {{ changes: EditChange[], select: number }} Added the changes, and the entity to select once they're made
 */

/** @param {number[]} point to a millimetre @returns {string} */
const vector = (point) => `[${point.map((x) => formatValue(Math.round(x * 1000) / 1000)).join(", ")}]`;

/** @param {number} entity @param {string} component @param {string[]} path @param {string | null} value TOML; null: taken out @returns {EditChange} */
const setField = (entity, component, path, value) => ({ change: "set_field", entity, component, path, ...(value === null ? {} : { value }) });

/** @param {number} id @param {string} name @param {number | null} parent @param {ComponentText[]} components @returns {EditChange} */
const spawn = (id, name, parent, components) => ({ change: "spawn", id, name, ...(parent === null ? {} : { parent }), components });

// ---- added and dropped in the viewport ---------------------------------------------------

/** What `addAt` makes for each `what`: its name and component, and another beside it (sceneMenu.KINDS). */
const ADDED = {
  // Slanting down, so it lights the ground (it shines along its -Z).
  directional_light: { base: "directional light", component: "Light", body: 'kind = "directional"', rotation: [-50, 30, 0] },
  point_light: { base: "point light", component: "Light", body: 'kind = "point"' },
  camera: { base: "camera", component: "Camera" },
  // Standing on what was clicked; seen by its icon, as nothing of it is drawn.
  trigger_box: {
    base: "trigger", component: "Collider", body: "shape = { box = { size = [2, 2, 2] } }\ntrigger = true", lift: 1,
    beside: { name: "EditorIcon", text: 'icon = "symbol-event"\ncolor = [1, 0.75, 0.2, 1]' },
  },
  // Drawn on from its ends in brush mode (a generator's `lines`, or point and edge brushes).
  line: {
    base: "line", component: "Points", body: "positions = [[-1, 0, 0], [1, 0, 0]]",
    beside: { name: "EdgeTopology", text: "edges = [[0, 1]]" },
  },
  voxel_grid: { base: "voxel grid", component: "VoxelGrid", also: "BrushSets" },
  pixel_grid: { base: "pixel grid", component: "PixelGrid", also: "BrushSets" },
};

/**
 * The meshes `addAt` adds to CSG objects (okami's docs/design/csg.md): name,
 * size, and what they are at half of it: `corners`, `edges` (their two
 * ends), `faces` (each the halves of edges round it: `2 * edge` as listed,
 * one more the other way; okami-geometry's `PrimitiveShape`, as mesh data).
 */
const CSG_SHAPES = {
  csg_box: { base: "box", size: [1, 1, 1], ...{
    corners: [[-1, -1, -1], [1, -1, -1], [-1, 1, -1], [1, 1, -1], [-1, -1, 1], [1, -1, 1], [-1, 1, 1], [1, 1, 1]],
    edges: [[6, 7], [7, 3], [3, 2], [2, 6], [0, 1], [1, 5], [5, 4], [4, 0], [4, 6], [2, 0], [1, 3], [7, 5]],
    faces: [[0, 2, 4, 6], [8, 10, 12, 14], [16, 7, 18, 15], [20, 3, 22, 11], [13, 23, 1, 17], [5, 21, 9, 19]],
    names: ["top", "bottom", "left", "right", "front", "back"],
  } },
  csg_wedge: { base: "wedge", size: [1, 1, 2], ...{
    corners: [[-1, -1, 1], [1, -1, 1], [-1, -1, -1], [1, -1, -1], [-1, 1, -1], [1, 1, -1]],
    edges: [[2, 3], [3, 1], [1, 0], [0, 2], [4, 5], [5, 3], [2, 4], [1, 5], [4, 0]],
    faces: [[0, 2, 4, 6], [8, 10, 1, 12], [5, 14, 9, 16], [13, 7, 17], [3, 11, 15]],
    names: ["bottom", "back", "slope", "left", "right"],
  } },
};

/** @param {object} table @param {string} key */
const has = (table, key) => Object.prototype.hasOwnProperty.call(table, key);

/**
 * A new entity at `point`, called `base` (or that and a number).
 * @param {SceneCopy} copy @param {string} base @param {number[]} point @param {ComponentText | ComponentText[]} component @param {number[]} [rotation]
 * @returns {Added}
 */
function placed(copy, base, point, component, rotation) {
  const id = copy.top + 1;
  const transform = `translation = ${vector(point)}${rotation ? `\nrotation_degrees = ${vector(rotation)}` : ""}`;
  return { changes: [spawn(id, uniqueName(copy.list(), base), null, [{ name: "Transform", text: transform }].concat(component))], select: id };
}

/**
 * An asset from the content browser dropped into the viewport: a scene
 * placed (a new entity with a `PrefabInstance`), a mesh (with a `MeshDraw`,
 * no material: the engine's default), a particle effect (with a
 * `ParticleEmitter`), at `point`; a material put on the entity under the
 * pointer (`entity`: its `MeshDraw` or `SkinnedDraw`; a CSG piece's
 * `face`: its brush). `file`: this scene's path in the content folder (its
 * own outputs are written `#gen.out`).
 * @param {SceneCopy} copy
 * @param {{ kind: string, path: string, point: number[], entity: number | null, file: string, face?: string | null }} drop
 * @returns {Added | Refusal}
 */
function dropAsset(copy, { kind, path, point, entity, file, face }) {
  const ref = path.startsWith(`${file}#`) ? path.slice(file.length) : path;
  const [source, part] = path.split("#");
  const name = (source.split("/").pop() || "asset").replace(/\.(scene|prefab|gen|mesh|material|particles)\.toml$/, "").replace(/\.[^.]*$/, "");
  // An output's generator names it (`#rock.mesh`: rock).
  const output = part ? part.split(".")[0] : name;
  /** @param {string} key */
  const naming = (key) => `${key} = ${JSON.stringify(ref)}`;
  switch (kind) {
    case "scene":
      // (A prefab one of its generators makes can be.)
      if (source === file && !part) return { error: "A scene can't be placed inside itself." };
      return placed(copy, output, point, { name: "PrefabInstance", text: naming("prefab") });
    case "mesh":
      return placed(copy, output, point, { name: "MeshDraw", text: naming("mesh") });
    case "particles":
      return placed(copy, output, point, { name: EMITTER, text: naming("particles") });
    case "material": {
      const target = entity === null ? undefined : copy.entities.get(entity);
      if (!target) return { error: "Drop a material onto an object in the scene." };
      if (face && sceneModel.objectOfPiece(copy, target.id) !== null) {
        const changes = setFaceBrushes(copy, [{ entity: target.id, face }], { type: "material", material: ref });
        return changes ? { changes, select: target.id } : { error: `Couldn't set the ${face} face's brush.` };
      }
      const draw = ["MeshDraw", "SkinnedDraw"].find((c) => componentOf(target, c));
      if (!draw) return { error: `${target.name || "That entity"} has no mesh to put a material on.` };
      return { changes: [setField(target.id, draw, ["material"], JSON.stringify(ref))], select: target.id };
    }
    default:
      return { error: `A ${kind || "file like that"} can't be dropped into the scene (scenes, meshes, materials and particle effects can).` };
  }
}

/**
 * A CSG piece (`what`: "csg_box", "csg_wedge") at `point` (its bottom
 * there), under the CSG object `entity` is or is a piece of; with none,
 * a new object (at `point`) holding it.
 * @param {SceneCopy} copy @param {keyof typeof CSG_SHAPES} what @param {number[]} point @param {number | null} entity
 * @returns {Added & { object: number }}
 */
function addCsgShape(copy, what, point, entity) {
  const { base, size, corners, edges, faces, names } = CSG_SHAPES[what];
  /** @type {EditChange[]} */
  const changes = [];
  let object = sceneModel.csgObjectOf(copy, entity);
  let id = copy.top + 1;
  let origin = point;
  if (object === null) {
    object = id++;
    const name = uniqueName(copy.list(), "csg object");
    changes.push(spawn(object, name, null, [{ name: "Transform", text: `translation = ${vector(point)}` }, { name: CSG, text: "" }, { name: BRUSH_SETS, text: "" }]));
  } else {
    // In the object's space: from where it is (not turned or scaled by it).
    const own = sceneModel.valueOf(componentOf(copy.entities.get(object), "Transform"), "translation");
    origin = Array.isArray(own) && own.length === 3 && own.every((v) => typeof v === "number") ? own : [0, 0, 0];
  }
  const local = point.map((x, i) => x - origin[i] + (i === 1 ? size[1] / 2 : 0));
  const text = (/** @type {Record<string, any>} */ table) => Object.entries(table).map(([key, value]) => `${key} = ${formatValue(value)}`).join("\n");
  const components = [
    { name: "Transform", text: `translation = ${vector(local)}` },
    { name: CSG, text: "" },
    { name: "Points", text: text({ positions: corners.map((p) => p.map((x, i) => (x * size[i]) / 2)) }) },
    { name: "EdgeTopology", text: text({ edges }) },
    { name: FACES, text: text({ faces, names }) },
  ];
  changes.push(spawn(id, uniqueName(copy.list(), base), object, components));
  return { changes, select: id, object };
}

/**
 * An entity added from the viewport's menu (sceneMenu.js) at `point` (what's
 * under the click, else the ground): a directional or point light, a camera, a trigger box, a
 * voxel or pixel grid (the component with its defaults), a CSG object (with
 * a box) or a CSG box or wedge (under the CSG object `entity`, the entity
 * clicked, is or is part of: {@link addCsgShape}), or a prefab placed, or an
 * emitter of a particle effect (`what` "prefab", "particles", `path` its path
 * in the content folder; as one dropped). `file`: this scene's path.
 * @param {SceneCopy} copy
 * @param {{ what: string, path?: string, point: number[], file: string, entity?: number | null }} add
 * @returns {Added | Refusal}
 */
function addAt(copy, { what, path, point, file, entity = null }) {
  if (has(CSG_SHAPES, what)) return addCsgShape(copy, /** @type {keyof typeof CSG_SHAPES} */ (what), point, entity);
  if (what === "csg_object") {
    const { changes, object } = addCsgShape(copy, "csg_box", point, null);
    return { changes, select: object };
  }
  if (what === "prefab" || what === "particles") {
    if (typeof path !== "string") return { error: what === "prefab" ? "No prefab named." : "No effect named." };
    return dropAsset(copy, { kind: what === "prefab" ? "scene" : what, path, point, entity: null, file });
  }
  if (!has(ADDED, what)) return { error: `Nothing called ${what} can be added.` };
  const made = ADDED[/** @type {keyof typeof ADDED} */ (what)];
  const component = [{ name: made.component, text: "body" in made ? made.body : "" }];
  if ("also" in made) component.push({ name: made.also, text: "" });
  if ("beside" in made) component.push(made.beside);
  if ("lift" in made) point = [point[0], point[1] + made.lift, point[2]];
  return placed(copy, made.base, point, component, "rotation" in made ? made.rotation : undefined);
}

// ---- CSG face brushes (okami's docs/design/csg.md) -----------------------------------

/** `value` as text two equal values share, whatever their keys' order. @param {any} value @returns {string} */
function canonical(value) {
  if (Array.isArray(value)) return `[${value.map(canonical).join()}]`;
  if (!value || typeof value !== "object") return JSON.stringify(value);
  return `{${Object.keys(value).sort().map((key) => `${key}:${canonical(value[key])}`).join()}}`;
}

/** `table` with dotted `key` set to `value` (undefined: taken out, and an emptied table with it). @param {Record<string, any>} table @param {string} key @param {any} value */
function setPath(table, key, value) {
  const [head, ...rest] = key.split(".");
  const out = { ...table };
  if (rest.length === 0) {
    if (value === undefined) delete out[head];
    else out[head] = value;
    return out;
  }
  const inner = out[head] && typeof out[head] === "object" && !Array.isArray(out[head]) ? out[head] : {};
  const changed = setPath(inner, rest.join("."), value);
  if (Object.keys(changed).length) out[head] = changed;
  else delete out[head];
  return out;
}

/** Faces of CSG objects being given brushes: the objects' palettes and the pieces' faces' numbers as the changes so far make them. */
class FaceEdit {
  /** @param {SceneCopy} copy */
  constructor(copy) {
    this.copy = copy;
    /** Each object's: its palette, the numbers changed in it. @type {Map<number, { palette: Record<string, Record<string, any>>, changed: Set<number> }>} */
    this.objects = new Map();
    /** Each piece's faces' numbers. @type {Map<number, number[]>} */
    this.numbers = new Map();
  }

  /** @param {number} object */
  #object(object) {
    const found = this.objects.get(object) ?? { palette: { ...sceneModel.csgPalette(this.copy, object) }, changed: new Set() };
    this.objects.set(object, found);
    return found;
  }

  /**
   * Face `face` of piece `id`: its object, its place, its number (0: none)
   * and the palette's brush of that. Null if it's no piece's face.
   * @param {number} id @param {string} face
   */
  face(id, face) {
    const object = sceneModel.objectOfPiece(this.copy, id);
    const at = sceneModel.faceIndex(this.copy, id, face);
    if (object === null || at < 0) return null;
    const { palette } = this.#object(object);
    const number = this.#numbers(id)[at];
    return { id, object, at, number, palette, brush: /** @type {Record<string, any> | undefined} */ (palette[number]) };
  }

  /** @param {number} id */
  #numbers(id) {
    const said = sceneModel.faceNumbers(this.copy, id);
    const found = this.numbers.get(id) ?? Array.from({ length: sceneModel.faceCount(this.copy, id) }, (_, i) => said[i] || 0);
    this.numbers.set(id, found);
    return found;
  }

  /** The face given `number` (0: none, the object's own). @param {{ id: number, at: number }} face @param {number} number */
  number({ id, at }, number) {
    this.#numbers(id)[at] = number;
  }

  /** The palette's `number` as `brush`, for every face that has it. @param {number} object @param {number} number @param {Record<string, any>} brush */
  set(object, number, brush) {
    const found = this.#object(object);
    found.palette[number] = brush;
    found.changed.add(number);
  }

  /**
   * The face finished by `brush`: its number in the object's palette, added
   * there if it hasn't it (`fresh`: even if it has), under the first number
   * nothing says.
   * @param {{ id: number, at: number, object: number }} face @param {Record<string, any>} brush @param {boolean} [fresh]
   */
  give(face, brush, fresh = false) {
    const { palette } = this.#object(face.object);
    const same = fresh ? undefined : Object.keys(palette).find((n) => canonical(palette[n]) === canonical(brush));
    if (same !== undefined) return this.number(face, Number(same));
    const uses = sceneModel.brushUses(this.copy, face.object);
    let number = 1;
    while (palette[number] || uses.faces[number] || uses.own === number) number++;
    this.set(face.object, number, brush);
    this.number(face, number);
  }

  /** What all that changes. Null: a brush can't be written. @returns {EditChange[] | null} */
  changes() {
    const changes = [];
    for (const [object, { palette, changed }] of this.objects) {
      for (const number of changed) {
        const value = inlineTable(palette[number]);
        if (value === null) return null;
        changes.push(setField(object, BRUSH_SETS, ["palette", String(number)], value));
      }
    }
    for (const [id, numbers] of this.numbers) {
      const said = sceneModel.faceNumbers(this.copy, id);
      if (numbers.every((n, i) => n === (said[i] || 0))) continue;
      changes.push(setField(id, FACES, ["brush"], numbers.some((n) => n) ? formatValue(numbers) : null));
    }
    return changes;
  }
}

/**
 * Each face of `faces` (elements selected in geometry edit: other kinds
 * left out) finished by `brush`: a brush, a number of the object's palette,
 * or null (theirs taken away, the object's then). A material brush keeps
 * the rest of a face's material brush (its `uv`). Null if there's no face,
 * or one can't be written.
 * @param {SceneCopy} copy @param {{ entity: number, face?: string }[]} faces @param {Record<string, any> | number | null} brush
 * @returns {EditChange[] | null}
 */
function setFaceBrushes(copy, faces, brush) {
  const edit = new FaceEdit(copy);
  const named = faces.filter((f) => typeof f.face === "string");
  if (!named.length) return null;
  for (const { entity, face } of named) {
    const at = edit.face(entity, /** @type {string} */ (face));
    if (!at) return null;
    if (brush === null) edit.number(at, 0);
    else if (typeof brush === "number") {
      if (!at.palette[brush]) return null;
      edit.number(at, brush);
    } else edit.give(at, brush.type === "material" && at.brush?.type === "material" ? { ...at.brush, ...brush } : brush);
  }
  return edit.changes();
}

/**
 * A field of face `face` of piece `id` (its Properties section,
 * `faceModel`) set to `value`. `brush`: which the face has (one of the
 * choices). Another: its palette brush's `type` or property (dotted: inside
 * a table; null: taken out), for every face with that number; a face
 * without a brush gets one of its own first. Null if it can't be written.
 * @param {SceneCopy} copy @param {number} id @param {string} face @param {string} key @param {any} value
 * @returns {EditChange[] | null}
 */
function setFaceField(copy, id, face, key, value) {
  const edit = new FaceEdit(copy);
  const at = edit.face(id, face);
  if (!at) return null;
  const { palette, brush } = at;
  if (key === "brush") {
    const chosen = Number(/^\d+/.exec(String(value))?.[0]);
    if (value === OBJECT_BRUSH) edit.number(at, 0);
    else if (value === MAKE_UNIQUE) edit.give(at, brush || palette[sceneModel.brushUses(copy, at.object).own] || { type: "material" }, true);
    else if (palette[chosen]) edit.number(at, chosen);
    else return null;
    return edit.changes();
  }
  if (key === "type" && (typeof value !== "string" || !/^[A-Za-z0-9_-]+$/.test(value))) return null;
  if (key === "type" && brush?.type === value) return [];
  const changed = key === "type" ? { type: value } : setPath(brush || { type: "material" }, key, value === null ? undefined : value);
  if (brush) edit.set(at.object, at.number, changed);
  else edit.give(at, changed, true);
  return edit.changes();
}

// ---- Properties ---------------------------------------------------------------------------

/**
 * What the Properties tab's changes are made with, besides the scene.
 * @typedef {{
 *   animation: string, time: number,                    the playhead: where animated values are keyed
 *   defaults: Record<string, import("./sceneModel").FieldDefault[]>,
 *   effects: Record<string, import("./sceneModel").EffectInfo>,
 *   brush: ComponentText[],                             of an override: what its brush made, as the world has it
 *   firstEffect: () => string | undefined,              an emitter added gives off this, to change
 *   face: { entity: number, face: string } | null,      the face selected in geometry edit
 * }} Context
 */

/**
 * `entity`'s `Behaviour` running `runs` (each `{ graph, values }`). Null if a
 * value can't be written.
 * @param {SceneCopy} copy @param {number} id @param {{ graph: string, values?: Record<string, any> }[]} runs @returns {EditChange | null}
 */
function setBehaviours(copy, id, runs) {
  if (!Array.isArray(runs)) return null;
  const info = sceneModel.behaviourInfo(copy);
  const key = (/** @type {string} */ k) => (/^[A-Za-z0-9_-]+$/.test(k) ? k : JSON.stringify(k));
  const items = [];
  for (const r of runs) {
    if (!r || typeof r.graph !== "string") return null;
    const parts = [`graph = ${JSON.stringify(r.graph)}`];
    const variables = info.find((b) => b.name === r.graph)?.variables ?? [];
    for (const [k, v] of Object.entries(r.values || {})) {
      // Written like the graph's starting value (2.0 if it's 1.0).
      const value = formatValue(v, variables.find((x) => x.key === k)?.text ?? "");
      if (value === null) return null;
      parts.push(`${key(k)} = ${value}`);
    }
    items.push(`{ ${parts.join(", ")} }`);
  }
  return { change: "set", entity: id, component: "Behaviour", value: `run = [${items.join(", ")}]` };
}

/**
 * A change made in the Properties tab to entity `id`
 * (crates/okami-webview/src/entity.rs, `EntityChange`).
 * @param {SceneCopy} copy @param {number} id @param {any} change @param {Context} context
 * @returns {EditChange[] | Refusal | null} null: it can't be, for no reason to tell
 */
function propertyChange(copy, id, change, context) {
  const component = String(change.component);
  // The selected face's section: its brush, of the face's object.
  if (component.startsWith(FACE_SECTION)) {
    const face = component.slice(FACE_SECTION.length);
    const at = context.face?.face === face ? context.face.entity : id;
    if (change.kind === "set" && typeof change.key === "string") return setFaceField(copy, at, face, change.key, change.value);
    if (change.kind === "remove_component") return setFaceBrushes(copy, [{ entity: at, face }], null);
    return { error: "A face's brush isn't animated." };
  }
  const entity = copy.entities.get(id);
  if (!entity) return null;
  if (change.kind === "rename") {
    const name = typeof change.name === "string" ? change.name.trim() : "";
    if (!name || copy.list().some((e) => e.index !== id && e.name === name)) return { error: `"${change.name}" is empty or another entity's name.` };
    return [{ change: "rename", entity: id, name }];
  }
  return entityChange(copy, entity, change, context);
}

/**
 * {@link propertyChange} to `entity`, which may be one the same edit adds.
 * @param {SceneCopy} copy @param {SceneEntity} entity @param {any} change @param {Context} context
 * @returns {EditChange[] | Refusal | null}
 */
function entityChange(copy, entity, change, context) {
  const { id } = entity;
  const component = String(change.component);
  let own = componentOf(entity, component);
  /** @type {EditChange[]} */
  const changes = [];
  const brushes = own ? undefined : context.brush.find((c) => c.name === component);
  // One an override has from its brush, not the scene: copied whole first.
  if (brushes && (change.kind === "set" || change.kind === "key")) {
    changes.push({ change: "set", entity: id, component, value: brushes.text });
    own = brushes;
  }
  /** @returns {EditChange} */
  const key = () => ({
    change: "key",
    edit: { animation: context.animation, entity: entity.name, field: `${component}.${change.key}`, time: context.time, value: change.value },
  });
  switch (change.kind) {
    case "set": {
      if (typeof change.key !== "string") return null;
      const setting = component === EMITTER && /^values\.(.+)$/.exec(change.key);
      // A setting of its effect: one of its `values` (null: the effect's again).
      if (setting) {
        const info = Object.values(context.effects).flatMap((e) => e.values).find((v) => v.field === setting[1]);
        const value = change.value === null ? null : formatValue(change.value, info ? info.value : "");
        return change.value !== null && value === null ? null : [...changes, setField(id, component, ["values", setting[1]], value)];
      }
      const texture = component === sceneModel.TEXTURES && /^textures\.(.+)$/.exec(change.key);
      // A texture's file: what it's for stays as it is.
      if (texture && typeof change.value === "string") {
        const use = sceneModel.texturesOf(own)[texture[1]]?.use ?? "height";
        const value = `{ file = ${JSON.stringify(change.value)}, use = ${JSON.stringify(use)} }`;
        return [...changes, setField(id, component, ["textures", texture[1]], value)];
      }
      // One of a prefab's placed on a terrain.
      const placed = component === sceneModel.POINT_BRUSHES && /^palette\.(\d+)\.(\w+)$/.exec(change.key);
      if (placed) {
        const [, number, setting] = placed;
        const now = sceneModel.pointPalette(own)[number]?.[setting] ?? sceneModel.PLACED_DEFAULTS[/** @type {"lean"} */ (setting)];
        // (Its numbers are all floats.)
        const value = change.value === null ? null : formatValue(change.value, Array.isArray(now) ? "[0.0]" : typeof now === "number" ? "0.0" : JSON.stringify(now ?? ""));
        return change.value !== null && value === null ? null : [...changes, setField(id, component, ["palette", number, setting], value)];
      }
      // Taken out (a mask back to the collision matrix's).
      if (change.value === null) return [...changes, setField(id, component, [change.key], null)];
      const animated = sceneModel.trackFields(copy, entity.name, context.animation).has(`${component}.${change.key}`);
      // Animated: keyed at the playhead, the entity's own value kept.
      if (animated) return [...changes, key()];
      const written = entries(own?.text ?? "").find((e) => e.key === change.key)?.text;
      const value = formatValue(change.value, written ?? context.defaults[component]?.find((d) => d.field === change.key)?.value ?? "");
      if (value === null) return null;
      // A sprite's texture and material take each other's place.
      const other = component === sceneModel.SPRITE && sceneModel.SPRITE_LOOKS.includes(change.key) && sceneModel.SPRITE_LOOKS.find((key) => key !== change.key);
      if (other && entries(own?.text ?? "").some((e) => e.key === other)) changes.push(setField(id, component, [other], null));
      return [...changes, setField(id, component, [change.key], value)];
    }
    case "behaviours": {
      const set = setBehaviours(copy, id, change.runs);
      return set && [set];
    }
    case "add_component": {
      if (own) return { error: `It has a ${component} already.` };
      const first = component === EMITTER ? context.firstEffect() : undefined;
      return [{ change: "set", entity: id, component, value: first ? `particles = ${JSON.stringify(first)}` : "" }];
    }
    case "remove_component":
      if (brushes) return { error: `${component} is the brush's: an override can't take it away.` };
      return own ? [{ change: "remove", entity: id, component }] : null;
    case "key":
      // The key button: the value keyed at the playhead (a new track if it has none).
      if (entity.name === undefined) return { error: "Name the entity to animate it: tracks name their entity." };
      return [...changes, key()];
  }
  return null;
}

/**
 * A change made in the Properties tab to an entity a brush made: its
 * override added under its grid (named after it and its cell, with a copy of
 * the component edited, since an override's replaces the brush's whole), and
 * the change made to that.
 * @param {SceneCopy} copy @param {import("./sceneModel").MadeRef} made @param {ComponentText[]} components its own, as the world has them
 * @param {any} change @param {Context} context @returns {EditChange[] | Refusal | null}
 */
function madeChange(copy, made, components, change, context) {
  if (!copy.entities.has(made.grid)) return null;
  if (change.kind === "remove_component") return { error: `${made.name} is the brush's: its components come from the brush.` };
  const where = made.point !== undefined ? `${made.point}` : made.cell ? made.cell.join(", ") : `chunk ${(made.chunk || []).join(", ")}`;
  const name = uniqueName(copy.list(), made.point !== undefined ? `${made.name} ${where}` : `${made.name} (${where})`);
  const which = made.point !== undefined ? [`point = ${made.point}`] : made.cell ? [`cell = [${made.cell.join(", ")}]`] : [`chunk = [${(made.chunk || []).join(", ")}]`];
  if (made.chunk && made.generator) which.push(`generator = ${JSON.stringify(made.generator)}`);
  const carried = change.kind === "set" || change.kind === "key" ? components.filter((c) => c.name === change.component && c.name !== "BrushOverride") : [];
  const entity = {
    id: copy.top + 1,
    name,
    parent: made.grid,
    components: [{ name: "BrushOverride", text: [...which, `name = ${JSON.stringify(made.name)}`].join("\n") }, ...carried],
  };
  const added = spawn(entity.id, name, made.grid, entity.components);
  if (change.kind === "rename") {
    const to = typeof change.name === "string" ? change.name.trim() : "";
    if (!to || copy.list().some((e) => e.name === to)) return { error: `"${change.name}" is empty or another entity's name.` };
    return [{ ...added, name: to }];
  }
  const changes = entityChange(copy, entity, change, context);
  return Array.isArray(changes) ? [added, ...changes] : changes;
}

/** A terrain's `PointBrushes`' new brush of `prefab`: okami-sim's `PrefabBrush`, as it is by itself, to see and change. */
const placedBrush = (/** @type {string} */ prefab) => `{ type = "prefab", prefab = ${JSON.stringify(prefab)}, spacing = 3.0, size = [0.8, 1.2], lean = false, steepest = 45.0 }`;

/**
 * The prefab at `path` among what brush mode places on the terrain `id`: its
 * brush's number, and the changes (none: it's there already).
 * @param {SceneCopy} copy @param {number} id @param {string} path @returns {{ number: number, changes: EditChange[] }}
 */
function addPlaced(copy, id, path) {
  const brushes = componentOf(copy.entities.get(id), "PointBrushes");
  const palette = sceneModel.pointPalette(brushes);
  const same = Object.keys(palette).find((n) => palette[n] && palette[n].type === "prefab" && palette[n].prefab === path);
  if (same !== undefined) return { number: Number(same), changes: [] };
  // (Not one that points say, whose brush was taken out.)
  const said = sceneModel.valueOf(componentOf(copy.entities.get(id), "Points"), "brush");
  const numbers = [...Object.keys(palette).map(Number), ...(Array.isArray(said) ? said : [])].filter((n) => Number.isInteger(n));
  const number = numbers.reduce((a, b) => Math.max(a, b), 0) + 1;
  const value = placedBrush(path);
  return {
    number,
    changes: [brushes ? setField(id, "PointBrushes", ["palette", String(number)], value) : { change: "set", entity: id, component: "PointBrushes", value: `palette.${number} = ${value}` }],
  };
}

/** The point of a terrain's that entity `id` overrides what it made (a tree changed), as `remove_point`. @param {SceneCopy} copy @param {number} id @returns {EditChange | null} */
function placedPoint(copy, id) {
  const entity = copy.entities.get(id);
  const point = sceneModel.valueOf(componentOf(entity, "BrushOverride"), "point");
  return entity && entity.parent !== undefined && Number.isInteger(point) ? { change: "remove_point", entity: entity.parent, point } : null;
}

module.exports = { addPlaced, placedPoint, addAt, dropAsset, setFaceBrushes, setFaceField, propertyChange, madeChange };
