// @ts-check
// What VS Code knows of an open scene (docs/design/scene-session.md): what
// the helper told it (`scene_opened`, then only what changed), its entities
// by their numbers (`id`: an entity's own as long as the scene is open).
// The scene itself is the helper's; nothing here is written to its file.
"use strict";

/**
 * @typedef {{ name: string, text: string }} ComponentText
 * @typedef {{ id: number, name?: string, parent?: number, components: ComponentText[] }} SceneEntity
 * @typedef {{ change: string, [key: string]: any }} EditChange
 */

/** Every state told has its own number ({@link SceneCopy.revision}). */
let told = 0;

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
    /** Which state of which scene this is: an edit made from another isn't this one's. */
    this.revision = ++told;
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
    this.revision = ++told;
  }

  /** The entities, in the scene's order. @returns {import("./entityTree").ListedEntity[]} */
  list() {
    return this.order.flatMap((id) => {
      const e = this.entities.get(id);
      return e ? [{ index: id, name: e.name ?? null, parent: this.nameOf(e.parent), components: e.components.map((c) => c.name) }] : [];
    });
  }

  /** @param {number | undefined} id @returns {string | null} */
  nameOf(id) {
    return (id === undefined ? undefined : this.entities.get(id)?.name) ?? null;
  }

  /** The scene's own tables `names` (none said: all of them) as one text. @param {string[]} [names] */
  partsText(names = [...this.parts.keys()]) {
    const texts = names.flatMap((name) => this.parts.get(name)?.trim() || []);
    // A value (`track = []`) is written before any table.
    const tables = texts.filter((text) => text.startsWith("["));
    return [...texts.filter((text) => !text.startsWith("[")), ...tables, ""].join("\n\n");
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
