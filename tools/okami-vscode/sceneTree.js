// @ts-check
// The Scene panel (docs/design/scene-editor.md): the entities of the scene
// editor last active, as a tree (sceneRows.js), as the helper told them
// (sceneCopy.js), by their ids. A page of its own (media/sceneTree.js):
// VS Code's tree views never say what the pointer is over, and the entity
// under it here is outlined in the viewport (`editor.hover`). Selecting one
// puts the gizmo on it; what's selected is the editor's, shown here. Its
// commands (add, add child, rename, delete) and dragging one onto another
// (reparent; onto the empty space below: to the top) are asked of the
// helper, one Ctrl+Z each in the scene editor (sceneSession.js).
// Under a voxel grid, what its brushes made (the helper's `made`), a group
// per cell or chunk (on a terrain, one for all that's placed), greyed: not the file's, but selecting one selects it
// (`select { made }`), and its first edit writes an override.
"use strict";

const vscode = require("vscode");
const crypto = require("crypto");
const sceneEditor = require("./sceneEditor");
const sceneEdits = require("./sceneEdits");
const { subtree, uniqueName } = require("./entityTree");
const { sceneRows, entityId, madeId } = require("./sceneRows");

const VIEW = "okami.scene";

/** The commands the page asks for, by its keys and the rows' buttons. @type {Record<string, string>} */
const COMMANDS = {
  addChild: "okami.sceneAddChild",
  rename: "okami.sceneRename",
  delete: "okami.sceneDelete",
  copy: "okami.sceneCopy",
  cut: "okami.sceneCut",
  paste: "okami.scenePaste",
  duplicate: "okami.sceneDuplicate",
};

/**
 * What a command is given: a row's menu (its `data-vscode-context`) or
 * button, the entity it's on, or what's placed on a terrain (`made`); else
 * (the title bar, a key) nothing of ours.
 * @typedef {{ entity?: unknown, made?: import("./sceneModel").MadeRef } | undefined} Given
 */
/** @param {Given} given @returns {number | null} */
const givenEntity = (given) => (given && typeof given.entity === "number" ? given.entity : null);

/**
 * Register the Scene panel and its commands (at activation).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  /** @type {vscode.WebviewView | undefined} */
  let shown;
  let ready = false;
  /** The current editor's entities and rows, read once per change. */
  /** @type {import("./entityTree").ListedEntity[]} */
  let list = [];
  /** @type {import("./sceneRows").Row[]} */
  let rows = [];
  const byId = (/** @type {number} */ id) => list.find((e) => e.index === id);
  /** What the page shows, as last sent, by message type: the same again isn't (the editor says changes many times a second). @type {Record<string, string>} */
  let sent = {};
  const post = (/** @type {{ type: string }} */ message) => {
    const text = JSON.stringify(message);
    if (!shown || !ready || sent[message.type] === text) return;
    sent[message.type] = text;
    shown.webview.postMessage(message);
  };
  /** The editor the pointer is over an entity of (the page's hovered row). @type {import("./sceneEditor").SceneEditor | undefined} */
  let hovering;
  /** The pointer over row `id`, or none. @param {string | null} id */
  const hover = (id) => {
    const editor = sceneEditor.currentEditor();
    const row = rows.find((r) => r.id === id);
    if (hovering && (hovering !== editor || !row)) hovering.hover(null);
    hovering = editor && row ? editor : undefined;
    if (row?.entity !== undefined) hovering?.hover({ entity: row.entity });
    else if (row?.made) hovering?.hover({ made: row.made, group: !!row.group });
  };
  /** What the editor has selected, by row. */
  const selection = () => {
    const editor = sceneEditor.currentEditor();
    if (editor?.made) return { ids: [madeId(editor.made.ref)], active: madeId(editor.made.ref) };
    return { ids: (editor?.selection ?? []).map(entityId), active: editor && editor.selected !== null ? entityId(editor.selected) : null };
  };
  /** @param {boolean} [reveal] scroll to the active one */
  const sendSelection = (reveal = false) => {
    if (reveal) delete sent.selected;
    const message = { type: "selected", ...selection() };
    if (!reveal) post(message);
    else if (shown && ready) {
      shown.webview.postMessage({ ...message, reveal });
      sent.selected = JSON.stringify(message);
    }
  };
  const refresh = () => {
    const editor = sceneEditor.currentEditor();
    list = editor?.document.session.copy?.list() ?? [];
    rows = sceneRows(list, editor ? editor.madeList : []);
    if (hovering && hovering !== editor) hover(null);
    if (shown) shown.description = editor ? editor.document.uri.path.split("/").pop() : undefined;
    post(/** @type {any} */ ({ type: "tree", open: !!editor, scene: editor ? editor.document.uri.toString() : "", rows }));
    sendSelection();
  };
  refresh();

  /** The entity a command is for: the one it was given (a menu), else the active one. @param {Given} given */
  const target = (given) => {
    const id = givenEntity(given) ?? sceneEditor.currentEditor()?.selected ?? null;
    return id !== null && byId(id) ? id : null;
  };
  /** Select entity `select` (with `also`, those too), just added or changed, or nothing. */
  const choose = (/** @type {number | null} */ select, /** @type {number[]} */ also = []) => {
    const editor = sceneEditor.currentEditor();
    if (!editor) return;
    refresh();
    if (select === null) {
      editor.select(null);
      return;
    }
    editor.selectMany([...also, select], select);
    sendSelection(true);
    // The keyboard here, for the next key (F2, say).
    if (shown?.visible) shown.show(false);
  };
  /** Add an entity under `parent`, and select it. */
  const add = async (/** @type {number | null} */ parent) => {
    let id = 0;
    const done = await sceneEditor.currentEditor()?.run((session) =>
      session.edit((copy) => {
        id = copy.top + 1;
        return [{ change: "spawn", id, name: uniqueName(copy.list(), "entity"), parent }];
      }),
    );
    if (done) choose(id);
  };
  /** Delete `ids` and everything under them. */
  const remove = async (/** @type {number[]} */ ids) => {
    const done = await sceneEditor.currentEditor()?.run((session) =>
      // (What's placed on a terrain: its point, or it would be made again.)
      session.edit((copy) => copy.tops(ids.filter((id) => copy.entities.has(id))).map((entity) => sceneEdits.placedPoint(copy, entity) ?? { change: "despawn", entity })),
    );
    if (done) choose(null);
  };

  /** What's done in the page. @param {any} message */
  const received = async (message) => {
    const editor = sceneEditor.currentEditor();
    switch (message && message.type) {
      case "ready":
        ready = true;
        sent = {}; // the page (re)loaded: empty
        refresh();
        return;
      case "hover":
        hover(typeof message.id === "string" ? message.id : null);
        return;
      case "select": {
        if (!editor || !Array.isArray(message.ids)) return;
        const chosen = rows.filter((r) => message.ids.includes(r.id));
        const active = chosen.find((r) => r.id === message.active);
        // The page shows it already: told only if the editor makes it something else.
        sent.selected = JSON.stringify({ type: "selected", ids: message.ids, active: message.active });
        // What a brush made: selected alone.
        if (active?.made) editor.selectMade(active.made);
        else editor.selectMany(chosen.flatMap((r) => r.entity ?? []), active?.entity ?? null);
        sendSelection();
        return;
      }
      case "open":
        editor?.showProperties();
        return;
      case "command":
        if (Object.hasOwn(COMMANDS, message.command)) await vscode.commands.executeCommand(COMMANDS[message.command], { entity: message.entity, ...(message.made ? { made: message.made } : {}) });
        return;
      case "drop":
        if (Array.isArray(message.entities)) await reparent(message.entities, typeof message.parent === "number" ? message.parent : null);
        return;
    }
  };
  /** `moved` under `parent`, or to the top. @param {number[]} moved @param {number | null} parent */
  async function reparent(moved, parent) {
    if (parent !== null && moved.some((id) => subtree(list, id).has(parent))) {
      vscode.window.showInformationMessage("An entity can't go under itself or one of its children.");
      return;
    }
    await sceneEditor.currentEditor()?.run((session) => session.edit(() => moved.map((entity) => ({ change: "reparent", entity, parent }))));
  }

  context.subscriptions.push(
    vscode.window.registerWebviewViewProvider(VIEW, {
      resolveWebviewView(view) {
        shown = view;
        ready = false;
        view.webview.options = { enableScripts: true, localResourceRoots: [media] };
        view.webview.onDidReceiveMessage((message) => {
          received(message).catch((err) => log.appendLine(`scene panel: ${String(err)}`));
        });
        view.onDidChangeVisibility(() => {
          if (!view.visible) hover(null);
        });
        view.onDidDispose(() => {
          if (shown !== view) return;
          shown = undefined;
          ready = false;
          hover(null);
        });
        view.webview.html = html(view.webview, media);
        refresh();
      },
    }),
    sceneEditor.onDidChange(refresh),
    sceneEditor.onDidSelect((editor) => {
      if (editor === sceneEditor.currentEditor()) sendSelection();
    }),
    // A click in the viewport picked an entity: in view here too.
    sceneEditor.onDidPick(({ editor, index, made }) => {
      if (editor === sceneEditor.currentEditor() && (index !== null || made)) sendSelection(true);
    }),
    vscode.commands.registerCommand("okami.sceneCollapseAll", () => shown?.webview.postMessage({ type: "collapse" })),
    vscode.commands.registerCommand("okami.sceneAddEntity", () => add(null)),
    vscode.commands.registerCommand("okami.sceneAddChild", (/** @type {Given} */ given) => add(target(given))),
    vscode.commands.registerCommand("okami.sceneRename", async (/** @type {Given} */ given) => {
      const entity = target(given);
      if (entity === null) return;
      const old = byId(entity)?.name ?? "";
      const name = await vscode.window.showInputBox({
        title: "Rename entity",
        value: old,
        validateInput: (value) =>
          !value.trim() ? "A name can't be empty."
          : list.some((e) => e.index !== entity && e.name === value.trim()) ? "Another entity has this name."
          : undefined,
      });
      if (name === undefined || name.trim() === old) return;
      const change = { change: "rename", entity, name: name.trim() };
      if (await sceneEditor.currentEditor()?.run((session) => session.edit(() => [change]))) choose(entity);
    }),
    vscode.commands.registerCommand("okami.sceneDelete", async (/** @type {Given} */ given) => {
      // Something placed on a terrain: its point of it.
      const editor = sceneEditor.currentEditor();
      const made = given?.made ?? (givenEntity(given) === null ? editor?.made?.ref : undefined);
      if (editor && made && made.point !== undefined) {
        const change = { change: "remove_point", entity: made.grid, point: made.point };
        if (await editor.run((session) => session.edit(() => [change]))) choose(null);
        return;
      }
      const indices = chosenAll(given);
      if (!indices.length) return;
      /** @type {Set<number>} */
      const gone = new Set();
      for (const i of indices) for (const n of subtree(list, i)) gone.add(n);
      const under = gone.size - indices.length;
      if (under > 0) {
        const label = indices.length === 1 ? (byId(indices[0])?.name ?? `entity ${indices[0] + 1}`) : `these ${indices.length} entities`;
        const yes = "Delete";
        const pick = await vscode.window.showWarningMessage(
          `Delete ${label} and the ${under} ${under === 1 ? "entity" : "entities"} under ${indices.length === 1 ? "it" : "them"}?`,
          { modal: true },
          yes,
        );
        if (pick !== yes) return;
      }
      await remove(indices);
    }),
    // Copy, cut, paste, duplicate: the entity and everything under it, as
    // as a scene's text on the clipboard; from the menu,
    // the panel's keys or the viewport's (sceneEditor.js).
    vscode.commands.registerCommand("okami.sceneCopy", async (/** @type {Given} */ given) => {
      const text = await copy(chosenAll(given));
      if (text !== null) await vscode.env.clipboard.writeText(text);
    }),
    vscode.commands.registerCommand("okami.sceneCut", async (/** @type {Given} */ given) => {
      const ids = chosenAll(given);
      const text = await copy(ids);
      if (text === null) return;
      await vscode.env.clipboard.writeText(text);
      await remove(ids);
    }),
    vscode.commands.registerCommand("okami.scenePaste", async (/** @type {Given} */ given) => {
      await paste(await vscode.env.clipboard.readText(), chosen(given));
    }),
    vscode.commands.registerCommand("okami.sceneDuplicate", async (/** @type {Given} */ given) => {
      const ids = chosenAll(given);
      const text = await copy(ids);
      // Beside the original, the clipboard untouched.
      if (text !== null) await paste(text, ids[0]);
    }),
  );

  /** The entity a paste goes beside: the one given (a menu), else the editor's active one. */
  function chosen(/** @type {Given} */ given) {
    const editor = sceneEditor.currentEditor();
    return givenEntity(given) ?? (editor ? editor.selected : null);
  }
  /**
   * The entities a command is for: the editor's selection, or the one
   * given (a menu on an entity outside the selection: it alone).
   * @param {Given} given @returns {number[]}
   */
  function chosenAll(given) {
    const editor = sceneEditor.currentEditor();
    const selection = editor ? editor.selection : [];
    const entity = givenEntity(given);
    if (entity !== null && !selection.includes(entity)) return [entity];
    return [...selection];
  }
  /** `ids` and everything under them, as a scene's text; null: nothing. @param {number[]} ids @returns {Promise<string | null>} */
  async function copy(ids) {
    const session = sceneEditor.currentEditor()?.document.session;
    return session && ids.length ? session.copied(ids) : null;
  }
  /**
   * Paste `clip`: beside entity `beside` (under its parent), or with nothing
   * chosen, at the top.
   * @param {string} clip @param {number | null} beside
   */
  async function paste(clip, beside) {
    const tops = await sceneEditor.currentEditor()?.run((session) => {
      const parent = beside === null ? undefined : session.copy?.entities.get(beside)?.parent;
      return session.paste(clip, parent ?? null);
    });
    // Every top one pasted selected, the first the active one.
    if (tops && tops.length) choose(tops[0], tops);
  }
}

/** The page. @param {vscode.Webview} webview @param {vscode.Uri} media */
function html(webview, media) {
  const nonce = crypto.randomBytes(16).toString("base64");
  const script = webview.asWebviewUri(vscode.Uri.joinPath(media, "sceneTree.js"));
  const csp = ["default-src 'none'", `script-src 'nonce-${nonce}' ${webview.cspSource}`, "style-src 'unsafe-inline'"].join("; ");
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
  html, body { margin: 0; padding: 0; height: 100%; overflow: hidden; font-family: var(--vscode-font-family);
               font-size: var(--vscode-font-size); color: var(--vscode-foreground); }
  #rows { height: 100%; overflow: hidden auto; outline: none; user-select: none; }
  .row { display: flex; align-items: center; height: 22px; padding-right: 8px; cursor: pointer; white-space: nowrap;
         box-sizing: border-box; border: 1px solid transparent; }
  .row:hover { background: var(--vscode-list-hoverBackground); color: var(--vscode-list-hoverForeground, inherit); }
  .row.selected { background: var(--vscode-list-inactiveSelectionBackground); color: var(--vscode-list-inactiveSelectionForeground, inherit); }
  #rows:focus .row.selected { background: var(--vscode-list-activeSelectionBackground); color: var(--vscode-list-activeSelectionForeground); }
  #rows:focus .row.cursor { border-color: var(--vscode-list-focusOutline, var(--vscode-focusBorder)); }
  .row.target { background: var(--vscode-list-dropBackground); }
  .arrow, .icon { flex: none; width: 16px; height: 16px; }
  .arrow.open { transform: rotate(90deg); }
  .icon { margin: 0 6px 0 2px; }
  .made .icon { color: var(--vscode-disabledForeground); }
  svg { display: block; width: 16px; height: 16px; }
  .label { overflow: hidden; text-overflow: ellipsis; }
  .description { flex: 1 1 0; margin-left: 8px; overflow: hidden; text-overflow: ellipsis; font-size: 0.9em; opacity: 0.7; }
  .actions { display: none; flex: none; margin-left: auto; }
  .row:hover .actions { display: flex; }
  .actions button { padding: 2px; border: none; border-radius: 5px; background: none; color: inherit; cursor: pointer; }
  .actions button:hover { background: var(--vscode-toolbar-hoverBackground); }
  #empty { position: absolute; top: 0; padding: 8px 20px; line-height: 1.4; }
</style>
</head>
<body data-vscode-context='{"preventDefaultContextMenuItems": true}'>
<div id="rows" role="tree" aria-label="Scene" aria-multiselectable="true" tabindex="0"></div>
<div id="empty">Open a scene file (<code>.scene.toml</code> or <code>.prefab.toml</code>) to see its entities here.</div>
<script type="module" nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}

module.exports = { register };
