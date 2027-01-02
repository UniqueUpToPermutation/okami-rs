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
/** A CSG object's, and its pieces'. */
const CSG = "Csg";
/** The brushes an entity's numbers stand for: the sets offered, the palette. */
const BRUSH_SETS = "BrushSets";
/** The brush set every CSG object has, its palette's materials: never written, never taken away (okami-sim's `MATERIAL_BRUSHES`). */
const MATERIAL_BRUSHES = "material brushes";
/** A mesh's faces: their names, their brush numbers. */
const FACES = "FaceTopology";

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
    const written = new Map(entries(text).map((e) => [e.key, field(e.key, e.text, false)]));
    const given = Array.isArray(defaults[name]) ? defaults[name] : [];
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
 * Whether a track animates any field of `model`.
 * @param {{ components: { fields?: Field[] }[] }} model
 */
function isAnimated(model) {
  return model.components.some((c) => (c.fields || []).some((f) => f.animated));
}

/** What a character has. */
const PEOPLE = ["TreePlayer", "ClipPlayer", "ThirdPerson", "FirstPerson"];

/**
 * An entity's icon (a Codicon), in the scene tree and Properties.
 * @param {string[]} components their names @param {boolean} children whether it has any
 */
function entityIcon(components, children) {
  if (components.includes("Camera")) return "device-camera";
  if (components.includes("Light")) return "lightbulb";
  if (PEOPLE.some((name) => components.includes(name))) return "person";
  return children ? "symbol-namespace" : "symbol-misc";
}

/**
 * Every named entity's icon, by name (the Timeline names a track's entity).
 * @param {SceneCopy} copy @returns {Record<string, string>}
 */
function entityIcons(copy) {
  const parents = new Set([...copy.entities.values()].map((e) => e.parent));
  const named = [...copy.entities.values()].filter((e) => e.name);
  return Object.fromEntries(named.map((e) => [e.name, entityIcon(e.components.map((c) => c.name), parents.has(e.id))]));
}

/**
 * The named entities with a `Camera` (those the Timeline's camera icon puts
 * the scene editor's view through).
 * @param {SceneCopy} copy @returns {string[]}
 */
function cameraNames(copy) {
  return [...copy.entities.values()].filter((e) => e.name && e.components.some((c) => c.name === "Camera")).map((e) => /** @type {string} */ (e.name));
}

/**
 * The named entities an animation tree or clips pose, each with the named
 * entities it's under, nearest first: whom the Timeline adds clips for.
 * @param {SceneCopy} copy @returns {{ name: string, above: string[] }[]}
 */
function characters(copy) {
  const posed = [...copy.entities.values()].filter((e) => e.name && e.components.some((c) => c.name === "TreePlayer" || c.name === "ClipPlayer"));
  return posed.map((e) => {
    const above = [];
    const seen = new Set([e.id]);
    for (let up = copy.entities.get(e.parent ?? -1); up && !seen.has(up.id); up = copy.entities.get(up.parent ?? -1)) {
      seen.add(up.id);
      if (up.name) above.push(up.name);
    }
    return { name: /** @type {string} */ (e.name), above };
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
    icon: entityIcon(entity.components.map((c) => c.name), [...copy.entities.values()].some((e) => e.parent === entity.id)),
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

/** What there is of each mesh component, by the field that lists it. @type {Record<string, [string, string, string]>} */
const MESH_ITEMS = { Points: ["positions", "point", "points"], EdgeTopology: ["edges", "edge", "edges"], FaceTopology: ["faces", "face", "faces"] };

/**
 * `model` with a `note` on each component that has no value to show: how
 * much there is of mesh data (its fields, among `toolFields`, are edited in
 * the viewport), else "" if it has nothing to set. None if its defaults
 * aren't known. Before `withoutToolFields`, which takes what's counted out.
 * @template {{ components: { name: string, fields: Field[] }[] }} M
 * @param {M} model @param {Record<string, string[]>} toolFields @param {Record<string, FieldDefault[]>} defaults @returns {M}
 */
function withNotes(model, toolFields, defaults) {
  const components = model.components.map((component) => {
    const hidden = toolFields[component.name] ?? [];
    if (component.fields.some((field) => !hidden.includes(field.key))) return component;
    const mesh = MESH_ITEMS[component.name];
    if (mesh) {
      const written = component.fields.find((field) => field.key === mesh[0]);
      const items = written ? parseValue(written.text, true) : [];
      const count = Array.isArray(items) ? items.length : 0;
      return { ...component, note: `${count} ${count === 1 ? mesh[1] : mesh[2]}, edited in the viewport` };
    }
    return Array.isArray(defaults[component.name]) ? { ...component, note: "" } : component;
  });
  return { ...model, components };
}

/** A sprite: it has one of these, a path to the texture it shows or to a material of its own (okami-visual's `SpriteDraw`). */
const SPRITE = "SpriteDraw";
const SPRITE_LOOKS = ["texture", "material"];

/**
 * `model` with both of a sprite's {@link SPRITE_LOOKS} first, the one it
 * hasn't got empty: a field to choose one (`asset`, its kind).
 * @template {{ components: { name: string, fields: { key: string }[] }[] }} M
 * @param {M} model @returns {M}
 */
function withSpriteLooks(model) {
  const components = model.components.map((component) => {
    if (component.name !== SPRITE) return component;
    const looks = SPRITE_LOOKS.map((key) => component.fields.find((f) => f.key === key) ?? { key, value: "", text: '""', default: true, asset: key });
    return { ...component, fields: [...looks, ...component.fields.filter((f) => !SPRITE_LOOKS.includes(f.key))] };
  });
  return { ...model, components };
}

/** An entity's textures, by name, each with its `file` and what it's for (`use`). */
const TEXTURES = "TextureCollection";

/** The textures of a {@link TEXTURES}, by name. @param {ComponentText | undefined} component @returns {Record<string, any>} */
function texturesOf(component) {
  const textures = valueOf(component, "textures");
  return textures && typeof textures === "object" && !Array.isArray(textures) ? textures : {};
}

/**
 * `model` with a {@link TEXTURES}' `textures` a field each, its file
 * (`textures.<name>`); `height`, which a terrain stands on, there to choose if it has none.
 * @template {{ components: { name: string, fields: any[] }[] }} M
 * @param {M} model @returns {M}
 */
function withTextures(model) {
  const components = model.components.map((component) => {
    if (component.name !== TEXTURES) return component;
    const row = component.fields.find((f) => f.key === "textures");
    const textures = texturesOf({ name: TEXTURES, text: row ? `textures = ${row.text}` : "" });
    const files = Object.entries({ ...(Object.keys(textures).length ? {} : { height: {} }), ...textures }).map(([name, texture]) => {
      const file = typeof texture?.file === "string" ? texture.file : "";
      const field = { key: `textures.${name}`, label: name, value: file, text: JSON.stringify(file) };
      return file ? field : { ...field, default: true, asset: ["weights", "density"].includes(texture?.use) ? texture.use : "heightmap" };
    });
    return { ...component, fields: [...files, ...component.fields.filter((f) => f !== row)] };
  });
  return { ...model, components };
}

/** What can be placed on a terrain: its component, and its brushes of prefabs by number (okami-sim's `PrefabBrush`). */
const POINT_BRUSHES = "PointBrushes";
const PLACED_DEFAULTS = { spacing: 3.0, size: [0.8, 1.2], lean: false, steepest: 45.0 };

/** A {@link POINT_BRUSHES}' palette, by number. @param {ComponentText | undefined} component @returns {Record<string, any>} */
function pointPalette(component) {
  const palette = valueOf(component, "palette");
  return palette && typeof palette === "object" && !Array.isArray(palette) ? palette : {};
}

/**
 * `model` with the prefabs of a {@link POINT_BRUSHES}' palette a few fields
 * each: its file and its settings (`palette.<number>.<setting>`).
 * @template {{ components: { name: string, fields: any[] }[] }} M
 * @param {M} model @returns {M}
 */
function withPlaced(model) {
  const components = model.components.map((component) => {
    const row = component.name === POINT_BRUSHES ? component.fields.find((f) => f.key === "palette") : undefined;
    const palette = row ? pointPalette({ name: POINT_BRUSHES, text: `palette = ${row.text}` }) : {};
    const prefabs = Object.entries(palette).filter(([, brush]) => brush && brush.type === "prefab" && typeof brush.prefab === "string");
    if (!prefabs.length) return component;
    const fields = prefabs.flatMap(([number, brush]) => {
      const name = String(brush.prefab.split("/").pop()).split(".")[0];
      const settings = Object.entries(PLACED_DEFAULTS).map(([key, usual]) => {
        const value = brush[key] ?? usual;
        return { key: `palette.${number}.${key}`, label: `${name}: ${key}`, value, text: JSON.stringify(value), ...(key in brush ? {} : { default: true }) };
      });
      return [{ key: `palette.${number}.prefab`, label: name, value: brush.prefab, text: JSON.stringify(brush.prefab) }, ...settings];
    });
    const others = prefabs.length < Object.keys(palette).length;
    return { ...component, fields: [...fields, ...component.fields.filter((f) => f !== row || others)] };
  });
  return { ...model, components };
}

/**
 * What fields' numbers mean, by component and field, as the helper's
 * `ready` gives them (`field_marks`).
 * @typedef {Record<string, Record<string, { kind: string, min?: number, max?: number }>>} FieldMarks
 */

/**
 * `model` with each field marked a colour saying so (`color`), for a swatch,
 * and each with a range saying it (`range`), for a slider.
 * @template {{ components: { name: string, fields: { key: string }[] }[] }} M
 * @param {M} model @param {FieldMarks} marks @returns {M}
 */
function withMarks(model, marks) {
  const components = model.components.map((component) => {
    const marked = marks[component.name];
    if (!marked) return component;
    return { ...component, fields: component.fields.map((f) => markedField(f, marked[f.key])) };
  });
  return { ...model, components };
}

/**
 * @template {{ key: string }} F
 * @param {F} field @param {FieldMarks[string][string] | undefined} mark @returns {F}
 */
function markedField(field, mark) {
  if (mark?.kind === "color") return { ...field, color: true };
  if (mark?.kind === "range" && Number.isFinite(mark.min) && Number.isFinite(mark.max)) return { ...field, range: [mark.min, mark.max] };
  return field;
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
 * @typedef {{ grid: number, cell?: number[], chunk?: number[], generator?: string, point?: number, name: string }} MadeRef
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
/** A face's `brush` when it has no number: the object's. */
const OBJECT_BRUSH = "object";
/** The `brush` choice giving a face a copy of its brush, under a number of its own. */
const MAKE_UNIQUE = "make unique";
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
 * The CSG object entity `id` is, or is a piece of: up to the first entity
 * with a `Csg`, and on while its parent has one too. Null: none.
 * @param {SceneCopy} copy @param {number | null} id @returns {number | null}
 */
function csgObjectOf(copy, id) {
  let object = null;
  let at = id === null ? undefined : copy.entities.get(id);
  for (let hops = 0; at && hops <= copy.order.length; hops++) {
    if (componentOf(at, CSG)) object = at.id;
    else if (object !== null) break;
    at = at.parent === undefined ? undefined : copy.entities.get(at.parent);
  }
  return object;
}

/** The CSG object entity `id` is a piece of; null: it's none's. @param {SceneCopy} copy @param {number} id @returns {number | null} */
function objectOfPiece(copy, id) {
  const object = componentOf(copy.entities.get(id), CSG) ? csgObjectOf(copy, id) : null;
  return object !== null && copy.entities.get(id)?.parent === object ? object : null;
}

/** CSG object `id`'s palette (its `BrushSets`'): its face brushes by number, each `type` and its properties (one written as its type alone too). @param {SceneCopy} copy @param {number} id @returns {Record<string, Record<string, any>>} */
function csgPalette(copy, id) {
  const palette = valueOf(componentOf(copy.entities.get(id), BRUSH_SETS), "palette");
  if (!palette || typeof palette !== "object" || Array.isArray(palette)) return {};
  return Object.fromEntries(Object.entries(palette).map(([number, brush]) => [number, typeof brush === "string" ? { type: brush } : brush]));
}

/** The brush sets entity `id` names (none: every brush is offered). @param {SceneCopy} copy @param {number} id @returns {string[]} */
function brushSets(copy, id) {
  const sets = valueOf(componentOf(copy.entities.get(id), BRUSH_SETS), "sets");
  return Array.isArray(sets) ? sets.filter((s) => typeof s === "string") : [];
}

/** Those of `faceTypes` an object naming `sets` is offered: the types in them, or every one if it names none. @template {{ sets?: string[] }} T @param {T[]} faceTypes @param {string[]} sets @returns {T[]} */
const offeredFaceTypes = (faceTypes, sets) => (sets.length ? faceTypes.filter((t) => (t.sets || []).some((s) => sets.includes(s))) : faceTypes);

/** What a brush set is for, by what paints with it. */
const PAINTED = { voxels: "voxel grids", pixels: "pixel grids", faces: "CSG objects" };

/**
 * `model` with its `BrushSets`' `sets` carrying what there is to add as
 * `brush_sets`: `names`, the sets with brushes for the entity (a voxel
 * grid's, a pixel grid's, a CSG object's faces'; one that's none of these:
 * every set); `elsewhere`, the others, by what they're for; `content`,
 * whether those made in content are for it too (pixel grids', unless the
 * game has content brush types for voxels, `voxelContent`); `built_in`, the
 * one a CSG object always has.
 * @template {{ components: { name: string, fields: any[] }[] }} M
 * @param {M} model
 * @param {{ grids: { name: string, grids?: string[] }[], faces: string[], voxelContent?: boolean }} known
 *   `grids`: the grids' sets (one that doesn't say its `grids` is made in content)
 * @returns {M}
 */
function withSetOptions(model, known) {
  const has = (/** @type {string} */ name) => model.components.some((c) => c.name === name);
  const is = { voxels: has("VoxelGrid"), pixels: has("PixelGrid"), faces: has(CSG) };
  const any = !is.voxels && !is.pixels && !is.faces;
  const content = any || is.pixels || (is.voxels && !!known.voxelContent);
  const said = known.grids.filter((s) => s.grids && s.grids.length);
  const all = {
    voxels: said.filter((s) => s.grids?.includes("voxels")).map((s) => s.name),
    pixels: said.filter((s) => s.grids?.includes("pixels")).map((s) => s.name),
    faces: known.faces,
  };
  const kinds = /** @type {(keyof typeof PAINTED)[]} */ (Object.keys(PAINTED));
  const names = [...new Set(kinds.filter((k) => any || is[k]).flatMap((k) => all[k]))];
  const elsewhere = kinds
    .filter((k) => !any && !is[k])
    .map((k) => ({ what: PAINTED[k], names: [...new Set(all[k])].filter((n) => !names.includes(n)) }))
    .filter((e) => e.names.length > 0);
  const brush_sets = { names, built_in: is.faces ? [MATERIAL_BRUSHES] : [], content, elsewhere };
  const components = model.components.map((component) => {
    if (component.name !== BRUSH_SETS) return component;
    const fields = component.fields.map((field) => (field.key === "sets" ? { ...field, brush_sets } : field));
    if (!fields.some((f) => f.key === "sets")) fields.push({ key: "sets", value: [], text: "[]", default: true, brush_sets });
    return { ...component, fields };
  });
  return { ...model, components };
}

/** Entity `id`'s faces' brush numbers, in their order (0: none; not said: empty). @param {SceneCopy} copy @param {number} id @returns {number[]} */
function faceNumbers(copy, id) {
  const brush = valueOf(componentOf(copy.entities.get(id), FACES), "brush");
  return Array.isArray(brush) ? brush.map((n) => (Number.isInteger(n) && n > 0 ? n : 0)) : [];
}

/** The place of entity `id`'s face `face`: by its name, else its number; -1: it has none. @param {SceneCopy} copy @param {number} id @param {string} face */
function faceIndex(copy, id, face) {
  const faces = componentOf(copy.entities.get(id), FACES);
  const names = valueOf(faces, "names");
  const named = Array.isArray(names) ? names.indexOf(face) : -1;
  if (named >= 0) return named;
  return /^\d+$/.test(face) && Number(face) < faceCount(copy, id) ? Number(face) : -1;
}

/** How many faces entity `id`'s mesh has. @param {SceneCopy} copy @param {number} id */
function faceCount(copy, id) {
  const faces = valueOf(componentOf(copy.entities.get(id), FACES), "faces");
  return Array.isArray(faces) ? faces.length : 0;
}

/**
 * How many faces of CSG object `id` have each number of its palette, and
 * the object's own (`brush`, 0: none).
 * @param {SceneCopy} copy @param {number} id @returns {{ faces: Record<string, number>, own: number }}
 */
function brushUses(copy, id) {
  /** @type {Record<string, number>} */
  const faces = {};
  for (const piece of copy.entities.values()) {
    if (piece.parent !== id || !componentOf(piece, CSG)) continue;
    for (const number of faceNumbers(copy, piece.id)) if (number) faces[number] = (faces[number] || 0) + 1;
  }
  const own = valueOf(componentOf(copy.entities.get(id), CSG), "brush");
  return { faces, own: Number.isInteger(own) ? own : 0 };
}

/** What to call a face brush: its material's name, else its type. @param {Record<string, any>} brush @returns {string} */
function brushLabel(brush) {
  if (brush.type !== "material") return String(brush.type);
  if (typeof brush.material !== "string") return "material";
  // `rock.gen.toml#rock.material`: rock; a scene's `#stone.material`: stone;
  // `blocks/stone.material.toml`, its only one: stone.
  const path = brush.material;
  return (path.split("#")[1] || path.split("/").pop() || path).replace(/\.material(\.toml)?$/, "");
}

/**
 * The palette of the CSG object entity `id` is or is a piece of, for the
 * Brush Palette: each brush's number, what to call it, its type, and a
 * `material` one's material (a scene's own, `#stone.material`, as the
 * content path `<file>#stone.material`; one turned says by how much, to
 * tell it from the same material's others).
 * @param {SceneCopy | null} copy @param {number | null} id @param {string} file
 * @returns {{ number: number, label: string, type: string, material: string | null }[]}
 */
function csgBrushes(copy, id, file) {
  const object = copy && csgObjectOf(copy, id);
  if (!copy || object === null) return [];
  return Object.entries(csgPalette(copy, object)).map(([number, brush]) => {
    const path = brush.type === "material" && typeof brush.material === "string" ? brush.material : null;
    const turned = path && brush.uv && typeof brush.uv === "object" && brush.uv.rotation ? ` ${brush.uv.rotation}°` : "";
    return { number: Number(number), label: brushLabel(brush) + turned, type: String(brush.type), material: path?.startsWith("#") ? file + path : path };
  });
}

/**
 * Entity `id`'s face `face` as a section of Properties (`Face: <face>`,
 * shown when geometry edit selects one face of a CSG object's piece): its
 * `brush`, a drop-down (`object`, its object's own; each of the object's
 * palette, with how many faces have it; `make unique`, a copy under a new
 * number), then that palette brush's `type` (`material`; the game's face
 * brush types, `faceTypes`, in the object's brush sets) and properties (unwritten ones dimmed, at their
 * defaults: the material brush's, else the type's). Null if it's no piece's.
 * @param {SceneCopy} copy @param {number} id @param {string} face
 * @param {{ name: string, properties: Record<string, any>, sets?: string[] }[]} faceTypes
 */
function faceModel(copy, id, face, faceTypes) {
  const object = objectOfPiece(copy, id);
  const at = faceIndex(copy, id, face);
  if (object === null || at < 0) return null;
  const palette = csgPalette(copy, object);
  const uses = brushUses(copy, object);
  const number = faceNumbers(copy, id)[at] || 0;
  const brush = palette[number] || null;
  /** @param {string} n */
  const choice = (n) => {
    const count = uses.faces[n] || 0;
    const users = [...(uses.own === Number(n) ? ["the object's"] : []), ...(count ? [`${count} face${count > 1 ? "s" : ""}`] : [])];
    return `${n}: ${brushLabel(palette[n])} (${users.join(", ") || "unused"})`;
  };
  /** @param {string} key @param {any} value @param {boolean} unwritten */
  const field = (key, value, unwritten) => {
    const shown = formatValue(value, "") ?? JSON.stringify(value);
    return unwritten ? { key, value, text: shown, default: true } : { key, value, text: shown };
  };
  // (A number the palette lacks: shown as it is, none of the choices.)
  const current = !number ? OBJECT_BRUSH : brush ? choice(String(number)) : String(number);
  /** @type {any[]} */
  const fields = [{ ...field("brush", current, !number), choices: [OBJECT_BRUSH, ...Object.keys(palette).map(choice), MAKE_UNIQUE] }];
  if (brush) {
    const type = String(brush.type);
    const types = ["material", ...offeredFaceTypes(faceTypes, brushSets(copy, object)).map((t) => t.name).filter((n) => n !== "material")];
    if (!types.includes(type)) types.push(type);
    fields.push({ ...field("type", type, false), choices: types });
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

module.exports = {
  MAIN,
  EMITTER,
  CSG,
  BRUSH_SETS,
  MATERIAL_BRUSHES,
  FACES,
  FACE_SECTION,
  OBJECT_BRUSH,
  MAKE_UNIQUE,
  componentOf,
  valueOf,
  POINT_BRUSHES,
  PLACED_DEFAULTS,
  pointPalette,
  withPlaced,
  trackFields,
  isAnimated,
  entityModel,
  shownComponents,
  behaviourInfo,
  behaviourRuns,
  entityIcon,
  entityIcons,
  cameraNames,
  characters,
  withoutToolFields,
  withMarks,
  withNotes,
  layersInfo,
  withLayers,
  withEffects,
  SPRITE,
  SPRITE_LOOKS,
  withSpriteLooks,
  TEXTURES,
  texturesOf,
  withTextures,
  madeModel,
  withBrushComponents,
  csgObjectOf,
  objectOfPiece,
  csgPalette,
  brushSets,
  offeredFaceTypes,
  withSetOptions,
  faceNumbers,
  faceIndex,
  faceCount,
  brushUses,
  csgBrushes,
  faceModel,
};
