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

const { componentOf, faceBrushes, CSG_SHAPE, EMITTER, FACE_SECTION, OBJECT_BRUSH } = sceneModel;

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

/** What `addAt` makes for each `what`: its name and component (sceneMenu.KINDS). */
const ADDED = {
  // Slanting down, so it lights the ground (it shines along its -Z).
  directional_light: { base: "directional light", component: "Light", body: 'kind = "directional"', rotation: [-50, 30, 0] },
  point_light: { base: "point light", component: "Light", body: 'kind = "point"' },
  camera: { base: "camera", component: "Camera" },
  voxel_grid: { base: "voxel grid", component: "VoxelGrid" },
  pixel_grid: { base: "pixel grid", component: "PixelGrid" },
};

/** CSG primitives `addAt` adds (okami's docs/design/csg.md): name and shape. */
const CSG_SHAPES = {
  csg_box: { base: "box", shape: "box", size: [1, 1, 1] },
  csg_wedge: { base: "wedge", shape: "wedge", size: [1, 1, 2] },
};

/** @param {object} table @param {string} key */
const has = (table, key) => Object.prototype.hasOwnProperty.call(table, key);

/**
 * A new entity at `point`, called `base` (or that and a number).
 * @param {SceneCopy} copy @param {string} base @param {number[]} point @param {ComponentText} component @param {number[]} [rotation]
 * @returns {Added}
 */
function placed(copy, base, point, component, rotation) {
  const id = copy.top + 1;
  const transform = `translation = ${vector(point)}${rotation ? `\nrotation_degrees = ${vector(rotation)}` : ""}`;
  return { changes: [spawn(id, uniqueName(copy.list(), base), null, [{ name: "Transform", text: transform }, component])], select: id };
}

/**
 * An asset from the content browser dropped into the viewport: a scene
 * placed (a new entity with a `PrefabInstance`), a mesh (with a `MeshDraw`,
 * no material: the engine's default), a particle effect (with a
 * `ParticleEmitter`), at `point`; a material put on the entity under the
 * pointer (`entity`: its `MeshDraw` or `SkinnedDraw`; a CSG primitive's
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
      if (source === file) return { error: "A scene can't be placed inside itself." };
      return placed(copy, name, point, { name: "PrefabInstance", text: naming("prefab") });
    case "mesh":
      return placed(copy, output, point, { name: "MeshDraw", text: naming("mesh") });
    case "particles":
      return placed(copy, output, point, { name: EMITTER, text: naming("particles") });
    case "material": {
      const target = entity === null ? undefined : copy.entities.get(entity);
      if (!target) return { error: "Drop a material onto an object in the scene." };
      if (face && componentOf(target, CSG_SHAPE)) {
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
 * A CSG primitive (`what`: "csg_box", "csg_wedge") at `point` (its bottom
 * there), under the CSG object `entity` is or is a primitive of; with none,
 * a new object (at `point`) holding it.
 * @param {SceneCopy} copy @param {keyof typeof CSG_SHAPES} what @param {number[]} point @param {number | null} entity
 * @returns {Added & { object: number }}
 */
function addCsgShape(copy, what, point, entity) {
  const { base, shape, size } = CSG_SHAPES[what];
  /** @type {EditChange[]} */
  const changes = [];
  let object = sceneModel.csgObjectOf(copy, entity);
  let id = copy.top + 1;
  let origin = point;
  if (object === null) {
    object = id++;
    const name = uniqueName(copy.list(), "csg object");
    changes.push(spawn(object, name, null, [{ name: "Transform", text: `translation = ${vector(point)}` }, { name: "Csg", text: "" }]));
  } else {
    // In the object's space: from where it is (not turned or scaled by it).
    const own = sceneModel.valueOf(componentOf(copy.entities.get(object), "Transform"), "translation");
    origin = Array.isArray(own) && own.length === 3 && own.every((v) => typeof v === "number") ? own : [0, 0, 0];
  }
  const local = point.map((x, i) => x - origin[i] + (i === 1 ? size[1] / 2 : 0));
  const body = `shape = { ${shape} = { size = [${size.join(", ")}] } }`;
  changes.push(spawn(id, uniqueName(copy.list(), base), object, [{ name: "Transform", text: `translation = ${vector(local)}` }, { name: CSG_SHAPE, text: body }]));
  return { changes, select: id, object };
}

/**
 * An entity added from the viewport's menu (sceneMenu.js) at `point` (what's
 * under the click, else the ground): a directional or point light, a camera, a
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
  const component = { name: made.component, text: "body" in made ? made.body : "" };
  return placed(copy, made.base, point, component, "rotation" in made ? made.rotation : undefined);
}

// ---- CSG face brushes (okami's docs/design/csg.md) -----------------------------------

/**
 * Face `face` of primitive `id` finished by `brush` (`type` and properties;
 * null: its brush taken away, the object's then). Null if it can't be
 * written.
 * @param {number} id @param {string} face @param {Record<string, any> | null} brush @returns {EditChange | null}
 */
function setFaceBrush(id, face, brush) {
  const value = brush === null ? null : inlineTable(brush);
  return brush !== null && value === null ? null : setField(id, CSG_SHAPE, ["faces", face], value);
}

/**
 * Each face of `faces` (elements selected in geometry edit: other kinds
 * left out) finished by `brush` (null: their brushes taken away). A material
 * brush keeps the rest of a face's material brush (its `uv`). Null if
 * there's no face, or one can't be written.
 * @param {SceneCopy} copy @param {{ entity: number, face?: string }[]} faces @param {Record<string, any> | null} brush
 * @returns {EditChange[] | null}
 */
function setFaceBrushes(copy, faces, brush) {
  const changes = [];
  for (const { entity, face } of faces) {
    if (typeof face !== "string") continue;
    const shape = componentOf(copy.entities.get(entity), CSG_SHAPE);
    if (!shape) return null;
    const before = faceBrushes(shape)[face];
    // Nothing there to take away.
    if (brush === null && !before) continue;
    const kept = brush?.type === "material" && before?.type === "material" ? { ...before, ...brush } : brush;
    const change = setFaceBrush(entity, face, kept);
    if (!change) return null;
    changes.push(change);
  }
  return changes.length || faces.some((f) => typeof f.face === "string") ? changes : null;
}

/**
 * A field of face `face` of primitive `id` (its Properties section,
 * `faceModel`) set to `value`: `type` gives it a brush of that type
 * (`object`: none, its object's), another its brush's property (dotted:
 * inside a table; null: taken out). A face without a brush gets a
 * `material` one first. Null if it can't be written.
 * @param {SceneCopy} copy @param {number} id @param {string} face @param {string} key @param {any} value
 * @returns {EditChange[] | null}
 */
function setFaceField(copy, id, face, key, value) {
  const shape = componentOf(copy.entities.get(id), CSG_SHAPE);
  if (!shape) return null;
  const brush = faceBrushes(shape)[face];
  if (key === "type") {
    if (typeof value !== "string" || !/^[A-Za-z0-9_-]+$/.test(value)) return null;
    if (value === (brush ? brush.type || "material" : OBJECT_BRUSH)) return [];
    const change = setFaceBrush(id, face, value === OBJECT_BRUSH ? null : { type: value });
    return change && [change];
  }
  const text = value === null ? null : formatValue(value);
  if (value !== null && text === null) return null;
  const field = setField(id, CSG_SHAPE, ["faces", face, ...key.split(".")], text);
  return brush ? [field] : [setField(id, CSG_SHAPE, ["faces", face], '{ type = "material" }'), field];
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
  // The selected face's section: its brush, in the face's primitive.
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
      // Taken out (a mask back to the collision matrix's).
      if (change.value === null) return [...changes, setField(id, component, [change.key], null)];
      const animated = sceneModel.trackFields(copy, entity.name, context.animation).has(`${component}.${change.key}`);
      // Animated: keyed at the playhead, the entity's own value kept.
      if (animated) return [...changes, key()];
      const written = entries(own?.text ?? "").find((e) => e.key === change.key)?.text;
      const value = formatValue(change.value, written ?? context.defaults[component]?.find((d) => d.field === change.key)?.value ?? "");
      return value === null ? null : [...changes, setField(id, component, [change.key], value)];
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
  const where = made.cell ? made.cell.join(", ") : `chunk ${(made.chunk || []).join(", ")}`;
  const name = uniqueName(copy.list(), `${made.name} (${where})`);
  const which = made.cell ? [`cell = [${made.cell.join(", ")}]`] : [`chunk = [${(made.chunk || []).join(", ")}]`];
  if (!made.cell && made.generator) which.push(`generator = ${JSON.stringify(made.generator)}`);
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

module.exports = { addAt, dropAsset, setFaceBrushes, setFaceField, propertyChange, madeChange };
