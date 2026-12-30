// @ts-check
// What VS Code knows of an open scene (docs/design/scene-session.md): what
// the helper told it (`scene_opened`, then only what changed), its entities
// by their numbers (`id`: an entity's own as long as the scene is open).
// The scene itself is the helper's; nothing here is written to its file.
//
// `text` lays it out as TOML, for what reads that (the Timeline, State
// Machines and Behaviours views, sceneText.js), each entity's id beside its
// header; `changes` is what an edit made to that text asks of the helper.
"use strict";

const sceneText = require("./sceneText");

/**
 * @typedef {{ name: string, text: string }} ComponentText
 * @typedef {{ id: number, name?: string, parent?: number, components: ComponentText[] }} SceneEntity
 * @typedef {{ change: string, [key: string]: any }} EditChange
 */

/** An entity's header, its id beside it. */
const HEADER = /^\s*\[\[\s*entity\s*\]\]\s*#\s*(\d+)\s*$/;
/** A table's header, its first key. (Not an array's line.) */
const TABLE = /^\s*\[\[?\s*(?:"([^"]+)"|([A-Za-z_][A-Za-z0-9_-]*))[^\]]*\]\]?\s*(?:#.*)?$/;
/** The inspector's: it writes them itself, into the file. */
const NOT_OURS = ["generators"];

const said = (/** @type {string[]} */ lines) => lines.filter((l) => l.trim() !== "").join("\n");

/** A component's lines; a CSG primitive's faces each on its own (`faces.top = {...}`), as sceneText.js edits them. @param {ComponentText} component */
function body({ name, text }) {
  const lines = text.split("\n");
  if (name !== "CsgShape") return said(lines);
  return said(
    lines.flatMap((line) => {
      const faces = /^faces = (\{.*\})$/.exec(line);
      const entries = faces && sceneText.inlineEntries(faces[1]);
      return entries ? entries.map((e) => `faces.${e.key} = ${e.text}`) : [line];
    }),
  );
}

class SceneCopy {
  /** @param {{ entities: SceneEntity[], parts?: Record<string, string | null> }} opened the helper's `scene_opened` */
  constructor(opened) {
    /** @type {Map<number, SceneEntity>} */
    this.entities = new Map(opened.entities.map((e) => [e.id, e]));
    /** In the file's order. */
    this.order = opened.entities.map((e) => e.id);
    /** The scene's own tables, by name: each as text. @type {Map<string, string>} */
    this.parts = new Map();
    this.#take(opened.parts);
    /** The highest number seen: an entity added gets the next. */
    this.top = Math.max(-1, ...this.order);
    /** @type {string | null} */
    this.laid = null;
  }

  /** @param {Record<string, string | null> | undefined} parts */
  #take(parts) {
    for (const [name, text] of Object.entries(parts || {})) {
      if (typeof text === "string") this.parts.set(name, text);
      else this.parts.delete(name);
    }
  }

  /** @param {{ entities?: SceneEntity[], gone?: number[], order?: number[], parts?: Record<string, string | null> }} event the helper's `scene_changed` */
  changed(event) {
    for (const id of event.gone || []) this.entities.delete(id);
    for (const e of event.entities || []) {
      this.entities.set(e.id, e);
      this.top = Math.max(this.top, e.id);
    }
    if (event.order) this.order = event.order;
    this.#take(event.parts);
    this.laid = null;
  }

  /** The entities as sceneText.js lists them, but `index` their id. @returns {import("./sceneText").SceneEntity[]} */
  list() {
    return this.order.flatMap((id) => {
      const e = this.entities.get(id);
      if (!e) return [];
      const parent = e.parent === undefined ? undefined : this.entities.get(e.parent);
      return [{ index: id, name: e.name ?? null, parent: parent?.name ?? null, components: e.components.map((c) => c.name) }];
    });
  }

  /** Entity `id`'s place in `text`; -1: there's none. @param {number | null | undefined} id */
  place(id) {
    return id === null || id === undefined ? -1 : this.order.indexOf(id);
  }

  /** The scene as TOML. */
  text() {
    if (this.laid !== null) return this.laid;
    const parts = [...this.parts].map(([, text]) => text.trim());
    const tables = parts.filter((text) => text.startsWith("["));
    const blocks = parts.filter((text) => !text.startsWith("["));
    const list = this.list();
    for (const { index, name, parent } of list) {
      const lines = [`[[entity]] # ${index}`];
      if (name !== null) lines.push(`name = ${JSON.stringify(name)}`);
      if (parent !== null) lines.push(`parent = ${JSON.stringify(parent)}`);
      for (const c of /** @type {SceneEntity} */ (this.entities.get(index)).components) {
        lines.push(`[entity.${c.name}]`);
        const written = body(c);
        if (written) lines.push(written);
      }
      blocks.push(lines.join("\n"));
    }
    this.laid = [...blocks, ...tables].join("\n\n") + "\n";
    return this.laid;
  }

  /**
   * What makes the scene what `after` says, an edit of `text`; and the ids
   * of `after`'s entities, by place.
   * @param {string} after @returns {{ changes: EditChange[], ids: number[] }}
   */
  changes(after) {
    const lines = after.split("\n");
    const ranges = sceneText.entityRanges(lines);
    const list = sceneText.entities(after);
    const known = new Set();
    let next = this.top;
    const ids = ranges.map(([start]) => {
      const id = Number(HEADER.exec(lines[start])?.[1] ?? -1);
      if (!this.entities.has(id) || known.has(id)) return ++next;
      known.add(id);
      return id;
    });
    const byName = new Map(list.map((e, place) => [e.name, ids[place]]));

    /** @type {EditChange[]} */
    const spawned = [];
    /** @type {EditChange[]} */
    const heads = [];
    /** @type {EditChange[]} */
    const values = [];
    list.forEach((entity, place) => {
      const id = ids[place];
      const parent = entity.parent === null ? undefined : byName.get(entity.parent);
      /** @type {ComponentText[]} */
      const components = entity.components.map((name) => {
        const [from, to] = sceneText.tableRange(lines, ranges[place], name) || [0, 1];
        return { name, text: said(lines.slice(from + 1, to)) };
      });
      const was = this.entities.get(id);
      if (!was) {
        const before = ids.slice(place + 1).find((i) => this.entities.has(i));
        spawned.push({ change: "spawn", id, name: entity.name, parent, components, before });
        return;
      }
      if ((was.name ?? null) !== entity.name) heads.push({ change: "rename", entity: id, name: entity.name });
      if (was.parent !== parent) heads.push({ change: "reparent", entity: id, parent });
      for (const { name, text } of components) {
        const old = was.components.find((c) => c.name === name);
        if (!old || body(old) !== text) values.push({ change: "set", entity: id, component: name, value: text });
      }
      for (const { name } of was.components) {
        if (!components.some((c) => c.name === name)) values.push({ change: "remove", entity: id, component: name });
      }
    });
    const gone = this.order.filter((id) => !known.has(id));
    const despawned = this.tops(gone).map((entity) => ({ change: "despawn", entity }));

    /** @type {Map<string, string[]>} */
    const parts = new Map();
    /** @type {string[] | null} */
    let into = null;
    lines.forEach((line, i) => {
      if (ranges.some(([start, end]) => i >= start && i < end)) {
        into = null;
        return;
      }
      const header = TABLE.exec(line);
      if (header) {
        const name = header[1] ?? header[2];
        into = parts.get(name) ?? [];
        parts.set(name, into);
      }
      if (into) into.push(line);
    });
    /** @type {EditChange[]} */
    const tables = [];
    for (const [part, own] of parts) {
      const old = this.parts.get(part);
      if (!NOT_OURS.includes(part) && (old === undefined || said(old.split("\n")) !== said(own))) {
        tables.push({ change: "set_part", part, value: own.join("\n") });
      }
    }
    for (const [part, old] of this.parts) {
      if (old.trim().startsWith("[") && !parts.has(part) && !NOT_OURS.includes(part)) tables.push({ change: "set_part", part });
    }
    return { changes: [...spawned, ...heads, ...values, ...despawned, ...tables], ids };
  }

  /** Those of `ids` that aren't under another of them. @param {number[]} ids */
  tops(ids) {
    const all = new Set(ids);
    return ids.filter((id) => {
      let at = this.entities.get(id)?.parent;
      for (let hops = 0; at !== undefined && hops <= this.order.length; hops++) {
        if (all.has(at)) return false;
        at = this.entities.get(at)?.parent;
      }
      return true;
    });
  }
}

module.exports = { SceneCopy };
