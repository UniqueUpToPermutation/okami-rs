// @ts-check
// An open scene's talk with the helper that holds it
// (docs/design/scene-session.md): edits, undo, saving, each asked for after
// the one before was answered, so an edit is always made from the scene as
// it is. No `vscode` here (sceneDocument.js).
"use strict";

const { SceneCopy } = require("./sceneCopy");

/** Changes of one value this close together (ms) are one step to undo. */
const DRAG_MS = 400;
/** How long an answer is waited for: an edit's, and a file written. */
const EDIT_MS = 1000;
const FILE_MS = 10_000;

/**
 * @typedef {{
 *   onTold: (opened: boolean) => void,      the copy changed
 *   onStep: () => void,                     an edit was made (not undone or redone): one more to undo
 *   onRefused: (message: string) => void,
 * }} Listener
 */

class SceneSession {
  /** @param {Listener} listener */
  constructor(listener) {
    this.listener = listener;
    /** @type {((command: any) => void) | null} */
    this.send = null;
    /** Null: not opened (yet, or it can't be). @type {SceneCopy | null} */
    this.copy = null;
    /** The step the scene is at, and the one its file is (null: as opened). @type {number | null} */
    this.at = null;
    /** @type {number | null} */
    this.savedAt = null;
    this.nextStep = 1;
    /** @type {{ key: string, step: number, time: number } | null} */
    this.drag = null;
    /** What's waited for. @type {{ wants: string[], done: (event: any) => void, kind: string } | null} */
    this.waiting = null;
    /** @type {Promise<any>} */
    this.last = Promise.resolve();
  }

  /** Whether it has edits its file hasn't. */
  get dirty() {
    return this.copy !== null && this.at !== this.savedAt;
  }

  /** A helper is there: the scene opened in it. @param {(command: any) => void} send @param {{ file: string, path: string, backup?: string }} from */
  start(send, from) {
    this.stop();
    this.send = send;
    send({ type: "load_file", ...from });
  }

  /** It's gone, and with it the scene and its undo steps. The copy stays, to be shown. */
  stop() {
    this.send = null;
    const waiting = this.waiting;
    this.waiting = null;
    if (waiting) waiting.done(null);
  }

  /** The scene's text (sceneCopy.js); empty: not opened. */
  text() {
    return this.copy ? this.copy.text() : "";
  }

  /** @param {number | null | undefined} id */
  place(id) {
    return this.copy ? this.copy.place(id) : -1;
  }

  /** An event of the helper's. @param {any} event */
  event(event) {
    const waiting = this.waiting;
    const answers = waiting !== null && waiting.wants.includes(event.type);
    switch (event.type) {
      case "scene_opened":
        this.copy = new SceneCopy(event);
        this.at = event.step ?? null;
        // Opened with a backup's edits: they aren't in the file.
        this.savedAt = null;
        this.drag = null;
        this.listener.onTold(true);
        break;
      case "scene_changed": {
        if (!this.copy) break;
        const step = event.step ?? null;
        const history = waiting?.kind === "history";
        // (A file read again has the same number each time.)
        const made = !history && step !== null && (step !== this.at || waiting?.kind === "reload");
        this.at = step;
        this.copy.changed(event);
        this.listener.onTold(false);
        if (made) this.listener.onStep();
        break;
      }
      case "refused":
        this.listener.onRefused(String(event.message));
        break;
    }
    if (answers) {
      this.waiting = null;
      waiting.done(event);
    }
  }

  /**
   * Ask the helper, once what was asked before is answered: `make` gives
   * the command then (null: nothing to ask). Its answer; null: none came.
   * @param {string} kind @param {() => any} make @param {string[]} wants @param {number} ms @returns {Promise<any>}
   */
  ask(kind, make, wants, ms) {
    const asked = this.last.then(
      () =>
        new Promise((resolve) => {
          const command = this.send && make();
          if (!command || !this.send) return resolve(null);
          const timer = setTimeout(() => {
            if (this.waiting === own) this.waiting = null;
            resolve(null);
          }, ms);
          const own = {
            kind,
            wants,
            done: (/** @type {any} */ event) => {
              clearTimeout(timer);
              resolve(event);
            },
          };
          this.waiting = own;
          this.send(command);
        }),
    );
    this.last = asked.catch(() => {});
    return asked;
  }

  /** The step of an edit: its own, or (`key`: the value changed) that of the change just before of the same. @param {string} [key] */
  #step(key) {
    const now = Date.now();
    const same = key !== undefined && this.drag?.key === key && now - this.drag.time < DRAG_MS && this.at === this.drag.step;
    const step = same && this.drag ? this.drag.step : this.nextStep++;
    this.drag = key === undefined ? null : { key, step, time: now };
    return step;
  }

  /**
   * Edit the scene: `make` gives the changes, from it as it is then
   * (nothing: not done). Whether it was done.
   * @param {(copy: SceneCopy) => import("./sceneCopy").EditChange[] | null} make @param {string} [key] {@link #step}'s
   * @returns {Promise<boolean>}
   */
  async edit(make, key) {
    let same = false;
    const answer = await this.ask(
      "edit",
      () => {
        const changes = this.copy && make(this.copy);
        same = !!changes && changes.length === 0;
        return changes && changes.length ? { type: "edit", step: this.#step(key), changes } : null;
      },
      ["scene_changed", "refused"],
      EDIT_MS,
    );
    return same || answer?.type === "scene_changed";
  }

  /**
   * Edit it as text: `make` is given {@link text} and returns it changed
   * (null: not done). Null if it wasn't done; else the ids of the entities
   * of the text it made, by place.
   * @param {(text: string) => string | null} make @param {string} [key] @returns {Promise<number[] | null>}
   */
  async editText(make, key) {
    /** @type {number[]} */
    let ids = [];
    const done = await this.edit((copy) => {
      const after = make(copy.text());
      if (after === null) return null;
      const made = copy.changes(after);
      ids = made.ids;
      return made.changes;
    }, key);
    return done ? ids : null;
  }

  /** Paste `text`'s entities under `parent`: the ids of those at its top; null: not done. @param {string} text @param {number | null} parent @returns {Promise<number[] | null>} */
  async paste(text, parent) {
    const make = () => ({ type: "paste", step: this.#step(), text, parent });
    const answer = await this.ask("edit", make, ["scene_changed", "refused"], EDIT_MS);
    if (answer?.type !== "scene_changed" || !this.copy) return null;
    return this.copy.tops(answer.spawned || []);
  }

  /** `ids` and what's under them as text. @param {number[]} ids @returns {Promise<string | null>} */
  async copied(ids) {
    const answer = await this.ask("copy", () => ({ type: "copy", entities: ids }), ["copied", "refused"], EDIT_MS);
    return answer?.type === "copied" ? answer.text : null;
  }

  /** @param {"undo" | "redo"} command */
  async history(command) {
    this.drag = null;
    await this.ask("history", () => ({ type: command }), ["scene_changed", "refused"], EDIT_MS);
  }

  /** Its file changed on disk: what differs taken, as one step. Whether something did. */
  async reload() {
    return (await this.ask("reload", () => ({ type: "reload" }), ["scene_changed", "error"], EDIT_MS))?.type === "scene_changed";
  }

  /** Write it into its file (or `file`, its own from then on). Throws, saying why it couldn't. @param {string} [file] */
  async save(file) {
    // An edit asked for meanwhile waits: what's written is the scene at `at`.
    const answer = await this.ask("save", () => ({ type: "save", ...(file === undefined ? {} : { file }) }), ["saved", "save_failed"], FILE_MS);
    if (answer?.type !== "saved") throw new Error(answer ? String(answer.message) : "the scene editor's helper isn't running");
    this.savedAt = this.at;
  }

  /** Write it into `file`, its edits still unsaved. Whether it was. @param {string} file */
  async backup(file) {
    return (await this.ask("backup", () => ({ type: "backup", file }), ["saved", "save_failed"], FILE_MS))?.type === "saved";
  }
}

module.exports = { SceneSession, DRAG_MS };
