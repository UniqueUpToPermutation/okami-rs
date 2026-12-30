// @ts-check
// An open scene as the views show it, from what the helper told of it
// (sceneCopy.js): the selected entity for Properties, its behaviours, its
// particle effect's settings, a selected face's brush. No `vscode` here.
"use strict";

const { parseValue, formatValue, inlineEntries, entries, tables } = require("./tomlValues");

/**
 * @typedef {import("./sceneCopy").SceneCopy} SceneCopy
 * @typedef {import("./sceneCopy").SceneEntity} SceneEntity
 * @typedef {import("./sceneCopy").ComponentText} ComponentText
 */

/** The animation a track without `animation` is in. */
const MAIN = "main";
const TRANSFORM = "Transform";
/** A key's parts of a `Transform`. */
const POSE_PARTS = ["translation", "rotation_degrees", "scale"];
/** The component that gives off particles. */
const EMITTER = "ParticleEmitter";
/** A CSG primitive's, whose `faces` are shown one at a time ({@link faceModel}). */
const CSG_SHAPE = "CsgShape";

/** @param {{ components: ComponentText[] } | undefined} entity @param {string} name @returns {ComponentText | undefined} */
const componentOf = (entity, name) => entity?.components.find((c) => c.name === name);

/** A component's value at `key`, tables read too; undefined: it has none. @param {ComponentText | undefined} component @param {string} key */
function valueOf(component, key) {
  const entry = component && entries(component.text).find((e) => e.key === key);
  return entry ? parseValue(entry.text, true) : undefined;
}

// ---- the selected entity -------------------------------------------------------------

/**
 * One of an entity's values, as the Properties view gets it: `value` a
 * JSON value (undefined: shown, not edited), `text` as the scene has it,
 * `animated` when a track animates it, `default` when the scene doesn't
 * have it (`text` the component's default then).
 * @typedef {{ key: string, value?: any, text: string, animated?: boolean, default?: boolean }} Field
 */

/**
 * A component field's default, from the helper's `ready` (TOML text).
 * @typedef {{ field: string, value: string }} FieldDefault
 */

/**
 * The fields (`Component.field`) the tracks of the entity named `name`
 * animate in `animation` (every one: `undefined`).
 * @param {SceneCopy} copy @param {string | undefined} name @param {string} [animation] @returns {Set<string>}
 */
function trackFields(copy, name, animation) {
  const fields = new Set();
  for (const track of name === undefined ? [] : tables(copy.partsText(["track"]))) {
    if (track.entity !== name || (animation !== undefined && (track.animation ?? MAIN) !== animation)) continue;
    if (track.field !== TRANSFORM) {
      fields.add(track.field);
      continue;
    }
    // A Transform track: each part some key has.
    const keys = Array.isArray(track.keys) ? track.keys : [];
    for (const part of POSE_PARTS) if (keys.some((k) => k[part] !== undefined)) fields.add(`${TRANSFORM}.${part}`);
  }
  return fields;
}

/**
 * `components` as Properties shows them. With `defaults` (by component), the
 * fields left out are there too, `default`, in the component's order after
 * those it has no default for (a mesh's paths); a `Transform` with a
 * `rotation` (a quaternion) gets no `rotation_degrees`.
 * @param {ComponentText[]} components @param {Record<string, FieldDefault[]>} defaults @param {Set<string>} animated
 * @returns {{ name: string, fields: Field[] }[]}
 */
function shownComponents(components, defaults, animated = new Set()) {
  return components.map(({ name, text }) => {
    /** @param {string} key @param {string} text @param {boolean} unwritten @returns {Field} */
    const field = (key, text, unwritten) => ({
      key,
      value: parseValue(text),
      text,
      ...(unwritten ? { default: true } : {}),
      ...(animated.has(`${name}.${key}`) ? { animated: true } : {}),
    });
    const shown = (/** @type {string} */ key) => name !== CSG_SHAPE || key !== "faces";
    const written = new Map(entries(text).filter((e) => shown(e.key)).map((e) => [e.key, field(e.key, e.text, false)]));
    const given = (Array.isArray(defaults[name]) ? defaults[name] : []).filter((d) => shown(d.field));
    const has = new Set(given.map((d) => d.field));
    const fields = [...written.values()].filter((f) => !has.has(f.key));
    for (const d of given) {
      const own = written.get(d.field);
      if (own) fields.push(own);
      else if (!(name === TRANSFORM && d.field === "rotation_degrees" && written.has("rotation"))) fields.push(field(d.field, d.value, true));
    }
    return { name, fields };
  });
}

/**
 * Entity `id` as the Properties view shows it; null: there's none.
 * @param {SceneCopy | null} copy @param {number | null} id
 * @param {string} [animation] the one whose tracks count as animating it (any: `undefined`)
 * @param {Record<string, FieldDefault[]>} [defaults]
 */
function entityModel(copy, id, animation, defaults = {}) {
  const entity = copy && id !== null ? copy.entities.get(id) : undefined;
  if (!copy || !entity) return null;
  return {
    entity: entity.id,
    name: entity.name ?? null,
    parent: copy.nameOf(entity.parent),
    components: shownComponents(entity.components, defaults, trackFields(copy, entity.name, animation)),
    behaviours: behaviourInfo(copy),
    runs: behaviourRuns(entity),
  };
}

/**
 * The scene's behaviours, each with its variables and their starting values:
 * what an entity may run, and start with its own values of.
 * @param {SceneCopy} copy @returns {{ name: string, variables: { key: string, value: any, text: string }[] }[]}
 */
function behaviourInfo(copy) {
  /** @type {Map<string, { key: string, value: any, text: string }[]>} */
  const found = new Map();
  // Each header (`[behaviours.door.variables]`), and what's under it.
  const parts = copy.partsText(["behaviours"]).split(/^\s*\[\s*behaviours\s*\.\s*([^\]]*)\].*$/m);
  for (let i = 1; i < parts.length; i += 2) {
    const path = /^("(?:[^"\\]|\\.)*"|'[^']*'|[A-Za-z0-9_-]+)\s*(?:\.\s*([A-Za-z0-9_-]+))?/.exec(parts[i]);
    if (!path) continue;
    const name = /^["']/.test(path[1]) ? String(parseValue(path[1])) : path[1];
    if (!found.has(name)) found.set(name, []);
    if (path[2] === "variables") found.get(name)?.push(...entries(parts[i + 1]).map((e) => ({ ...e, value: parseValue(e.text) })));
  }
  return [...found].map(([name, variables]) => ({ name, variables }));
}

/**
 * The behaviours `entity` runs, from its `Behaviour`: `run = [{ graph =
 * "<name>", <variable> = <value> }, …]`, or one as the component itself.
 * Null when it has none, or it isn't readable here (then its text is shown).
 * @param {SceneEntity} entity @returns {{ graph: string, values: Record<string, any> }[] | null}
 */
function behaviourRuns(entity) {
  const component = componentOf(entity, "Behaviour");
  if (!component) return null;
  /** @type {Record<string, any>} */
  const table = Object.fromEntries(entries(component.text).map((e) => [e.key, parseValue(e.text, true)]));
  if (Object.values(table).includes(undefined)) return null;
  const { run, ...alone } = table;
  if (run === undefined && Object.keys(alone).length === 0) return [];
  const items = run === undefined ? [alone] : run;
  if (!Array.isArray(items) || (run !== undefined && Object.keys(alone).length > 0)) return null;
  if (!items.every((item) => item && typeof item === "object" && typeof item.graph === "string")) return null;
  return items.map(({ graph, ...values }) => ({ graph, values }));
}

// ---- what the components' fields are --------------------------------------------------

/**
 * `model` without the fields a tool writes, not a person (a voxel grid's
 * palette and cells, painted in the viewport): `toolFields` by component,
 * as the helper's `ready` gives them.
 * @template {{ components: { name: string, fields: { key: string }[] }[] }} M
 * @param {M} model @param {Record<string, string[]>} toolFields @returns {M}
 */
function withoutToolFields(model, toolFields) {
  const components = model.components.map((component) => {
    const hidden = toolFields[component.name];
    if (!Array.isArray(hidden) || hidden.length === 0) return component;
    return { ...component, fields: component.fields.filter((field) => !hidden.includes(field.key)) };
  });
  return { ...model, components };
}

/**
 * The helper's collision layers (`{ names, hits }`), checked.
 * @param {any} info @returns {{ names: string[], hits: Record<string, string[]> }}
 */
function layersInfo(info) {
  const names = info && Array.isArray(info.names) ? info.names.filter((/** @type {any} */ n) => typeof n === "string") : [];
  const hits = info && info.hits && typeof info.hits === "object" ? info.hits : {};
  return { names, hits };
}

/**
 * `model` with each field of collision layers (`layerFields`, by
 * component) carrying the project's layers as `layers`, for checkboxes;
 * one the file leaves out (a `mask`: the matrix's) added, as a default.
 * @template {{ components: { name: string, fields: any[] }[] }} M
 * @param {M} model @param {Record<string, string[]>} layerFields
 * @param {{ names: string[], hits: Record<string, string[]> }} layers @returns {M}
 */
function withLayers(model, layerFields, layers) {
  const components = model.components.map((component) => {
    const keys = layerFields[component.name];
    if (!Array.isArray(keys) || keys.length === 0) return component;
    const fields = component.fields.map((field) => (keys.includes(field.key) ? { ...field, layers } : field));
    for (const key of keys) {
      if (!fields.some((f) => f.key === key)) fields.push({ key, value: null, text: "", default: true, layers });
    }
    return { ...component, fields };
  });
  return { ...model, components };
}

/**
 * A particle effect's settings, as the helper says them (`effects`): its
 * rate and what an emitter's `values` can set, as TOML text.
 * @typedef {{ rate: string, values: FieldDefault[] }} EffectInfo
 */

/**
 * Properties' `model` with a `ParticleEmitter`'s fields those of its
 * effect (`effects`, by path): the rate, and each setting a field
 * (`values.<name>`), at the effect's own value, dimmed, where the emitter
 * sets none. A value the effect has no setting for has a warning. As the
 * scene has them while the effect isn't known (still loading, or it doesn't
 * build).
 * `file`: the scene's path (what `#gen.out` is an output of).
 * @template {{ components: { name: string, fields: any[] }[] }} M
 * @param {M} model @param {Record<string, EffectInfo>} effects @param {string} file
 * @returns {M}
 */
function withEffects(model, effects, file) {
  const components = model.components.map((component) => {
    if (component.name !== EMITTER) return component;
    const named = component.fields.find((f) => f.key === "particles");
    if (!named || typeof named.value !== "string") return component;
    const path = named.value.startsWith("#") ? file + named.value : named.value;
    const info = Object.prototype.hasOwnProperty.call(effects, path) ? effects[path] : null;
    const values = component.fields.find((f) => f.key === "values");
    const own = values ? inlineEntries(values.text) : [];
    if (!info || !Array.isArray(info.values) || own === null) return component;
    const rate = component.fields.find((f) => f.key === "rate");
    /** @type {any[]} */
    const fields = [
      named,
      rate ? { ...rate, inherited: true } : { key: "rate", value: parseValue(info.rate), text: info.rate, default: true, inherited: true },
    ];
    for (const { field, value } of info.values) {
      const set = own.find((e) => e.key === field);
      const shown = set ? set.text : value;
      const row = { key: `values.${field}`, label: field, value: parseValue(shown), text: shown, inherited: true };
      const length = (/** @type {any} */ v) => (Array.isArray(v) ? v.length : 1);
      if (!set) fields.push({ ...row, default: true });
      else if (length(row.value) === length(parseValue(value))) fields.push(row);
      else fields.push({ ...row, warning: `The effect takes a value like ${value}: this one changes nothing.` });
    }
    for (const { key, text } of own) {
      if (info.values.some((v) => v.field === key)) continue;
      const warning = "The effect has no setting of this name: it changes nothing.";
      fields.push({ key: `values.${key}`, label: key, value: parseValue(text), text, inherited: true, warning });
    }
    return { ...component, fields };
  });
  return { ...model, components };
}

// ---- what a brush made ---------------------------------------------------------------

/**
 * @typedef {{ grid: number, cell?: number[], chunk?: number[], generator?: string, name: string }} MadeRef
 * An entity a brush made (not the scene's own): its grid's entity, and what an
 * override of it names (design/brushes.md §7).
 */

/**
 * Properties' model of an entity a brush made, from its components as the
 * helper said them: as if it were the scene's own, its grid (`entity`, and its
 * name, `parent`), marked `made`.
 * @param {SceneCopy | null} copy @param {MadeRef} made @param {ComponentText[]} components @param {Record<string, FieldDefault[]>} [defaults]
 */
function madeModel(copy, made, components, defaults = {}) {
  return {
    entity: made.grid,
    name: made.name,
    parent: copy ? copy.nameOf(made.grid) : null,
    components: shownComponents(components, defaults),
    behaviours: [],
    runs: null,
    made,
  };
}

/**
 * `model` (an override of what a brush made) with the components the world
 * says it has (`components`, the brush's) that the scene doesn't have,
 * after its own: each `brush: true`, its fields `default: true` (shown
 * dimmed, as not written). An edit to one copies it whole into the scene
 * first (an override's component replaces the brush's whole).
 * @template {{ components: { name: string, fields: any[] }[] }} M
 * @param {M} model @param {ComponentText[]} components @param {any} [defaults] @returns {M}
 */
function withBrushComponents(model, components, defaults = {}) {
  const own = new Set(model.components.map((c) => c.name));
  const missing = components.filter((c) => !own.has(c.name) && c.name !== "BrushOverride");
  if (!missing.length) return model;
  const added = shownComponents(missing, defaults).map((c) => ({
    ...c,
    brush: true,
    fields: c.fields.map((f) => ({ ...f, default: true })),
  }));
  return { ...model, components: [...model.components, ...added] };
}

// ---- CSG face brushes (okami's docs/design/csg.md) -----------------------------------

/** The Properties section of a selected face: `Face: <name>`. */
const FACE_SECTION = "Face: ";
/** A face's `type` when it has no brush of its own: the object's. */
const OBJECT_BRUSH = "object";
/** The `material` brush's fields as Properties shows them, and their defaults (okami-sim's `MaterialBrush`). */
const MATERIAL_FIELDS = [
  ["material", ""],
  ["emit", true],
  ["uv.scale", 1],
  ["uv.offset", [0, 0]],
  ["uv.rotation", 0],
];

/** @param {Record<string, any>} table @param {string} key dotted */
function getPath(table, key) {
  return key.split(".").reduce((at, part) => (at && typeof at === "object" ? at[part] : undefined), /** @type {any} */ (table));
}

/**
 * A CSG primitive's face brushes, by face name (each a brush: `type` and its
 * properties).
 * @param {ComponentText | undefined} shape its `CsgShape` @returns {Record<string, Record<string, any>>}
 */
function faceBrushes(shape) {
  const faces = valueOf(shape, "faces");
  return faces && typeof faces === "object" && !Array.isArray(faces) ? faces : {};
}

/**
 * Entity `id`'s face `face` as a section of Properties (`Face: <face>`,
 * shown when geometry edit selects one face of a CSG primitive): its brush's
 * `type` (a drop-down: `object`, its object's brush; `material`; the game's
 * face brush types, `faceTypes`) and its properties (unwritten ones
 * dimmed, at their defaults: the material brush's, else the type's). Null
 * if it has no `CsgShape`.
 * @param {SceneCopy} copy @param {number} id @param {string} face
 * @param {{ name: string, properties: Record<string, any> }[]} faceTypes
 */
function faceModel(copy, id, face, faceTypes) {
  const shape = componentOf(copy.entities.get(id), CSG_SHAPE);
  if (!shape) return null;
  const brush = faceBrushes(shape)[face] || null;
  const type = brush && typeof brush.type === "string" ? brush.type : brush ? "material" : OBJECT_BRUSH;
  const choices = [OBJECT_BRUSH, "material", ...faceTypes.map((t) => t.name).filter((n) => n !== "material")];
  if (!choices.includes(type)) choices.push(type);
  /** @param {string} key @param {any} value @param {boolean} unwritten */
  const field = (key, value, unwritten) => {
    const shown = formatValue(value, "") ?? JSON.stringify(value);
    return unwritten ? { key, value, text: shown, default: true } : { key, value, text: shown };
  };
  const fields = [{ ...field("type", type, !brush), choices }];
  if (brush) {
    const known = faceTypes.find((t) => t.name === type);
    const defaults =
      type === "material" ? MATERIAL_FIELDS : Object.entries(known ? known.properties : {}).map(([k, v]) => [k, v]);
    const listed = new Set();
    for (const [key, value] of defaults) {
      const written = getPath(brush, String(key));
      listed.add(String(key).split(".")[0]);
      fields.push(field(String(key), written === undefined ? value : written, written === undefined));
    }
    // Written, but not one the type lists.
    for (const [key, value] of Object.entries(brush)) {
      if (key !== "type" && !listed.has(key)) fields.push(field(key, value, false));
    }
  }
  return { name: FACE_SECTION + face, fields };
}

/**
 * The CSG object entity `id` is, or is a primitive of (its parent, if
 * that has a `Csg`): its id, else null.
 * @param {SceneCopy} copy @param {number | null} id @returns {number | null}
 */
function csgObjectOf(copy, id) {
  const entity = id === null ? undefined : copy.entities.get(id);
  if (!entity) return null;
  if (componentOf(entity, "Csg")) return entity.id;
  const parent = componentOf(entity, CSG_SHAPE) && entity.parent !== undefined ? copy.entities.get(entity.parent) : undefined;
  return parent && componentOf(parent, "Csg") ? parent.id : null;
}

/**
 * The materials the CSG object entity `id` is or is part of is finished
 * with: its own `brush`'s and its primitives' face brushes', each once, in
 * the order met. A scene's own material (`#stone.material`) as the content
 * path the palette uses, `<file>#stone.material`.
 * @param {SceneCopy | null} copy @param {number | null} id @param {string} file @returns {string[]}
 */
function csgMaterials(copy, id, file) {
  const object = copy && csgObjectOf(copy, id);
  if (!copy || object === null) return [];
  const parts = copy.order.map((i) => copy.entities.get(i)).filter((e) => e?.parent === object);
  const brushes = [valueOf(componentOf(copy.entities.get(object), "Csg"), "brush"), ...parts.flatMap((e) => Object.values(faceBrushes(componentOf(e, CSG_SHAPE))))];
  const paths = brushes
    .filter((b) => b && typeof b.material === "string" && (b.type === undefined || b.type === "material"))
    .map((b) => (b.material.startsWith("#") ? file + b.material : b.material));
  return [...new Set(paths)];
}

module.exports = {
  MAIN,
  EMITTER,
  CSG_SHAPE,
  FACE_SECTION,
  OBJECT_BRUSH,
  componentOf,
  valueOf,
  trackFields,
  entityModel,
  shownComponents,
  behaviourInfo,
  behaviourRuns,
  withoutToolFields,
  layersInfo,
  withLayers,
  withEffects,
  madeModel,
  withBrushComponents,
  faceBrushes,
  faceModel,
  csgObjectOf,
  csgMaterials,
};
