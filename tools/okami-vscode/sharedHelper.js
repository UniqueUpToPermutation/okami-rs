// @ts-check
"use strict";

/**
 * One scene editor helper per project, shared by its scene tabs
 * (docs/design/scene-forest.md step 3d) and its inspectors' live previews
 * (`attachPreview`: tabs too, their commands wrapped as `preview`'s). The helper runs with
 * `OKAMI_EDITOR` empty (no default tab); each tab is opened in it by id
 * (`open { path }`), every command it sends names its tab, and the
 * helper's events reach the tab they name (those naming none, every tab).
 *
 * A tab gets a handle like `materialPreview.startPreview`'s (`send`,
 * `stop`), plus `restart`, so the scene editor talks to it as it did to a
 * helper of its own:
 *
 * - `ready` comes once a process: kept, and given to each tab that opens
 *   later (after `attach` returns, as a process's first events come).
 *   `collision_layers` or `choices` updates the kept one.
 * - The last tab closed, the helper is kept `KEEP_MS` for a tab opened
 *   again soon, then stopped.
 * - `restart` starts a new helper for every tab (each opened again, each
 *   given the new `ready`); a helper that stops otherwise tells every tab
 *   (`stopped`), and the next `attach` starts another.
 */

/** How long a helper with no tabs is kept. */
const KEEP_MS = 30_000;

/**
 * @typedef {{ send(message: any): void, stop(): void }} Process
 * @typedef {(options: any) => Process} Start
 * @typedef {{
 *   opening: () => any[],               what opens it (again, in a new process)
 *   wrap: (message: any) => any,        a message of its own as the helper's
 *   onEvent: (event: any) => void,
 * }} Tab
 * @typedef {{
 *   key: string,
 *   run: any,
 *   log: (line: string) => void,
 *   process: Process | null,
 *   tabs: Map<string, Tab>,
 *   ready: any,
 *   keep: ReturnType<typeof setTimeout> | null,
 * }} Shared
 */

/** The helpers running, by project folder. @type {Map<string, Shared>} */
const helpers = new Map();
let nextTab = 1;

/**
 * Start (or start again) `shared`'s process, and open its tabs in it.
 * @param {Shared} shared
 * @param {Start} start
 */
function launch(shared, start) {
  shared.ready = null;
  /** @type {Process} */
  const process = start({
    ...shared.run,
    label: "scene editor helper",
    // Editor mode with no default tab: tabs come by `open`.
    env: { OKAMI_EDITOR: "" },
    onEvent: (/** @type {any} */ event) => route(shared, process, event),
    log: shared.log,
  });
  shared.process = process;
  for (const [id, tab] of shared.tabs) open(process, id, tab);
}

/** Open `tab` in `process`. @param {Process} process @param {string} id @param {Tab} tab */
function open(process, id, tab) {
  for (const message of tab.opening()) process.send({ ...tab.wrap(message), tab: id });
}

/**
 * An event of `process` (stale ones, a replaced process's, dropped).
 * @param {Shared} shared
 * @param {Process} process
 * @param {any} event
 */
function route(shared, process, event) {
  if (shared.process !== process || !event) return;
  switch (event.type) {
    case "ready":
      shared.ready = event;
      break;
    case "collision_layers":
      if (shared.ready) shared.ready = { ...shared.ready, collision_layers: event.collision_layers };
      break;
    case "choices":
      if (shared.ready) shared.ready = { ...shared.ready, choices: event.choices, choice_icons: event.choice_icons };
      break;
    case "stopped":
      shared.process = null;
      if (shared.keep) clearTimeout(shared.keep);
      helpers.delete(shared.key);
      break;
  }
  if (typeof event.tab === "string" && event.tab !== "") {
    const tab = shared.tabs.get(event.tab);
    if (tab) tab.onEvent(event);
    return;
  }
  for (const tab of [...shared.tabs.values()]) tab.onEvent(event);
  // Stopped: every tab has let go of it (the next `attach` starts another).
  if (event.type === "stopped") shared.tabs.clear();
}

/**
 * Open a scene tab in the project's helper (started if none runs).
 * @param {{
 *   key: string,          the project's folder: tabs of one share a helper
 *   run: any,             how to run it (`helperRun`)
 *   path: string,         the scene's path in the content folder
 *   onEvent: (event: any) => void,
 *   log?: (line: string) => void,
 *   start: Start,         `materialPreview.startPreview`, or a fake
 * }} options
 * @returns {{ id: string, send(message: any): void, stop(): void, restart(): void }}
 */
function attach({ key, run, path, onEvent, log, start }) {
  return add({ key, run, log, start }, { opening: () => [{ type: "open", path }], wrap: (message) => message, onEvent });
}

/**
 * Whether an event naming no tab says something to a preview: the helper
 * stopped, or an error logged about what previews draw (a shader the GPU
 * refuses; the rest are the scenes').
 * @param {any} event
 */
function forPreviews(event) {
  if (typeof event.tab === "string" && event.tab !== "") return true;
  if (event.type === "error") return /@shaders\/|gen:preview\//.test(String(event.message));
  return event.type === "stopped";
}

/**
 * Open an inspector's live preview in the project's helper (started if
 * none runs): `send` takes the preview's own commands
 * (crates/okami-protocol/src/preview.rs), its events come as they are.
 * @param {{
 *   key: string,
 *   run: any,
 *   opening: () => any[],   its commands to start with, `open { path }` first; asked again for a new helper
 *   onEvent: (event: any) => void,
 *   log?: (line: string) => void,
 *   start: Start,
 * }} options
 * @returns {{ id: string, send(message: any): void, stop(): void, restart(): void }}
 */
function attachPreview({ key, run, opening, onEvent, log, start }) {
  return add({ key, run, log, start }, {
    opening,
    wrap: (command) => ({ type: "preview", command }),
    onEvent: (event) => {
      if (forPreviews(event)) onEvent(event);
    },
  });
}

/**
 * @param {{ key: string, run: any, log?: (line: string) => void, start: Start }} helper
 * @param {Tab} tab
 */
function add({ key, run, log = () => {}, start }, tab) {
  let shared = helpers.get(key);
  if (!shared) {
    shared = { key, run, log, process: null, tabs: new Map(), ready: null, keep: null };
    helpers.set(key, shared);
  }
  if (shared.keep) {
    clearTimeout(shared.keep);
    shared.keep = null;
  }
  const id = `t${nextTab++}`;
  shared.tabs.set(id, tab);
  const own = shared;
  if (!own.process) launch(own, start);
  else {
    open(own.process, id, tab);
    // Ready already: told as a new process would tell it (after the
    // caller has the handle).
    const ready = own.ready;
    if (ready) {
      setImmediate(() => {
        if (own.tabs.has(id) && own.ready === ready) tab.onEvent(ready);
      });
    }
  }
  let closed = false;
  return {
    id,
    send(message) {
      if (!closed && own.process) own.process.send({ ...tab.wrap(message), tab: id });
    },
    stop() {
      if (closed) return;
      closed = true;
      own.tabs.delete(id);
      if (!own.process) return;
      own.process.send({ ...tab.wrap({ type: "close" }), tab: id });
      if (own.tabs.size === 0) {
        own.keep = setTimeout(() => {
          own.keep = null;
          if (own.tabs.size > 0 || !own.process) return;
          const process = own.process;
          own.process = null;
          helpers.delete(own.key);
          process.stop();
        }, KEEP_MS);
        if (own.keep.unref) own.keep.unref();
      }
    },
    restart() {
      if (closed || !own.tabs.has(id)) return;
      const old = own.process;
      if (!helpers.has(own.key)) helpers.set(own.key, own);
      launch(own, start);
      if (old) old.stop();
    },
  };
}

/** The helpers running (tests). */
function running() {
  return [...helpers.values()].filter((s) => s.process).map((s) => ({ key: s.key, tabs: [...s.tabs.keys()] }));
}

/** Stop every helper (the extension deactivated; tests). */
function stopAll() {
  for (const shared of helpers.values()) {
    if (shared.keep) clearTimeout(shared.keep);
    const process = shared.process;
    shared.process = null;
    if (process) process.stop();
  }
  helpers.clear();
}

module.exports = { attach, attachPreview, running, stopAll, KEEP_MS };
