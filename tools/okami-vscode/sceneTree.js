// @ts-check
// The Scene panel (docs/design/scene-editor.md): the entities of the scene
// editor last active, as a tree (by `parent`), read from its document's
// text as it is (saved or not). Selecting one puts the gizmo on it. Its
// commands (add, add child, rename, delete) and dragging one onto another
// (reparent; onto the empty space below: to the top) are edits of the
// document, one Ctrl+Z each in the scene editor (sceneText.js makes them).
// Under a voxel grid, what its brushes made (the helper's `made`), a group
// per cell or chunk, greyed: not the file's, but selecting one selects it
// (`select { made }`), and its first edit writes an override.
"use strict";

const vscode = require("vscode");
const sceneEditor = require("./sceneEditor");
const sceneText = require("./sceneText");

const VIEW = "okami.scene";
const DRAG = "application/vnd.code.tree.okami.scene";

/** The components whose brushes make entities. */
const GRIDS = ["VoxelGrid", "PixelGrid"];

/**
 * A tree element: an entity, by its place in the file; a cell's or chunk's
 * group of what a brush made, under its grid; or one of those.
 * @typedef {import("./sceneText").MadeRef} MadeRef
 * @typedef {{ index: number }} FileElement
 * @typedef {{ group: string, grid: number, ref: MadeRef }} GroupElement
 * @typedef {{ made: MadeRef, key: string, group: string, parent?: string }} MadeElement
 * @typedef {FileElement | GroupElement | MadeElement} Element
 */

/** Which cell's or chunk's a made entity is, in its grid. @param {MadeRef} ref */
const groupKey = (ref) => (ref.cell ? `${ref.grid}/cell ${ref.cell.join(",")}` : `${ref.grid}/chunk ${(ref.chunk || []).join(",")} ${ref.generator || ""}`);
/** @param {MadeRef} ref */
const madeKey = (ref) => `${groupKey(ref)}/${ref.name}`;
/** @param {Element | undefined} e @returns {e is FileElement} */
const isFile = (e) => !!e && "index" in e;

/**
 * Run by a click on an entity's row (its `command`; selecting is the
 * tree's own): a second click on the same row within {@link DOUBLE_CLICK}
 * ms opens the Properties view. Not in the palette.
 */
const CLICKED = "okami.sceneEntityClicked";
/** Two clicks on a row this close (ms) are a double-click. */
const DOUBLE_CLICK = 500;

/**
 * Register the Scene panel and its commands (at activation).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  const emitter = new vscode.EventEmitter();
  /** The current editor's entities, read once per change. */
  /** @type {sceneText.SceneEntity[]} */
  let list = [];
  let tree = sceneText.hierarchy(list);
  /** @type {Map<number, Element>} one element per index, so selection and reveal match */
  let elements = new Map();
  const element = (/** @type {number} */ index) => {
    let e = elements.get(index);
    if (!e) elements.set(index, (e = { index }));
    return e;
  };
  /** What brushes made, by grid: its groups in order, each group's entities. */
  /** @type {Map<number, GroupElement[]>} */
  let groups = new Map();
  /** @type {Map<string, MadeElement[]>} */
  let members = new Map();
  /** @type {Map<string, MadeElement>} */
  let mades = new Map();
  const read = () => {
    const editor = sceneEditor.currentEditor();
    list = editor ? sceneText.entities(sceneEditor.textOf(editor.document)) : [];
    tree = sceneText.hierarchy(list);
    elements = new Map();
    groups = new Map();
    members = new Map();
    mades = new Map();
    for (const { made, parent } of editor ? editor.madeList : []) {
      // By place in the file as the helper last loaded it: another entity may be
      // there now (a text it hasn't loaded, or can't).
      if (!list[made.grid]?.components.some((c) => GRIDS.includes(c))) continue;
      const group = groupKey(made);
      if (!members.has(group)) {
        members.set(group, []);
        const all = groups.get(made.grid) || [];
        all.push({ group, grid: made.grid, ref: made });
        groups.set(made.grid, all);
      }
      const element = { made, key: madeKey(made), group, parent };
      members.get(group)?.push(element);
      mades.set(element.key, element);
    }
  };
  /** A made entity's parent in its group (by name), if it's listed. @param {MadeElement} e */
  const madeParent = (e) => (e.parent === undefined ? undefined : mades.get(`${e.group}/${e.parent}`));

  /** @type {vscode.TreeDataProvider<Element>} */
  const provider = {
    onDidChangeTreeData: emitter.event,
    getChildren(parent) {
      if (!parent || isFile(parent)) {
        const indices = parent ? tree.children.get(parent.index) || [] : tree.roots;
        /** @type {Element[]} */
        const files = indices.map(element);
        return parent ? [...files, ...(groups.get(parent.index) || [])] : files;
      }
      if ("made" in parent) return (members.get(parent.group) || []).filter((m) => madeParent(m) === parent);
      return (members.get(parent.group) || []).filter((m) => !madeParent(m));
    },
    getParent(child) {
      if ("made" in child) return madeParent(child) || (groups.get(child.made.grid) || []).find((g) => g.group === child.group);
      if (!isFile(child)) return element(child.grid);
      const parent = list.find((e) => e.name !== null && e.name === list[child.index]?.parent);
      return parent && parent.index !== child.index ? element(parent.index) : undefined;
    },
    getTreeItem(e) {
      if (!isFile(e)) return madeItem(e);
      const { index } = e;
      const entity = list[index];
      const label = entity?.name ?? `entity ${index + 1}`;
      const children = [...(tree.children.get(index) || []), ...(groups.get(index) || [])];
      const item = new vscode.TreeItem(
        label,
        children.length ? vscode.TreeItemCollapsibleState.Expanded : vscode.TreeItemCollapsibleState.None,
      );
      // By place and name: a rename or a new order makes a new item.
      item.id = `${index}:${label}`;
      item.tooltip = entity?.name === null ? `entity ${index + 1} (no name)` : label;
      item.iconPath = new vscode.ThemeIcon(entity?.components.includes("Camera") ? "device-camera"
        : entity?.components.includes("Light") ? "lightbulb"
        : children.length ? "symbol-namespace" : "symbol-misc");
      item.contextValue = "sceneEntity";
      // Who shares it (okami-ecs `marks.rs`): what's under it goes by it too.
      const marks = [["Server", "server"], ["Client", "client"], ["Disabled", "disabled"]];
      const said = marks.filter(([component]) => entity?.components.includes(component)).map(([, word]) => word);
      if (said.length) item.description = said.join(", ");
      item.command = { command: CLICKED, title: "Select", arguments: [item.id] };
      return item;
    },
  };

  /** A group's or made entity's item: greyed, not the file's. @param {GroupElement | MadeElement} e */
  function madeItem(e) {
    const grey = new vscode.ThemeColor("disabledForeground");
    if ("made" in e) {
      const children = (members.get(e.group) || []).some((m) => madeParent(m) === e);
      const item = new vscode.TreeItem(e.made.name, children ? vscode.TreeItemCollapsibleState.Collapsed : vscode.TreeItemCollapsibleState.None);
      item.id = `made:${e.key}`;
      item.description = "made";
      item.tooltip = `${e.made.name}: made by the brush (not in the file). An edit writes an override.`;
      item.iconPath = new vscode.ThemeIcon("symbol-misc", grey);
      item.contextValue = "sceneMade";
      item.command = { command: CLICKED, title: "Select", arguments: [item.id] };
      return item;
    }
    const { ref } = e;
    const label = ref.cell ? `cell ${ref.cell.join(", ")}` : `chunk ${(ref.chunk || []).join(", ")}`;
    const item = new vscode.TreeItem(label, vscode.TreeItemCollapsibleState.Collapsed);
    item.id = `group:${e.group}`;
    item.description = ref.cell ? "made" : `made by ${ref.generator}`;
    item.tooltip = ref.cell ? `What the brush of cell ${ref.cell.join(", ")} made` : `What ${ref.generator} made for chunk ${(ref.chunk || []).join(", ")}`;
    item.iconPath = new vscode.ThemeIcon(ref.cell ? "symbol-array" : "layers", grey);
    item.contextValue = "sceneMadeGroup";
    return item;
  }

  /** @type {vscode.TreeDragAndDropController<Element>} */
  const dragAndDrop = {
    dragMimeTypes: [DRAG],
    dropMimeTypes: [DRAG],
    handleDrag(source, data) {
      data.set(DRAG, new vscode.DataTransferItem(source.filter(isFile).map((e) => e.index)));
    },
    async handleDrop(target, data) {
      const item = data.get(DRAG);
      const editor = sceneEditor.currentEditor();
      if (!item || !editor) return;
      let text = sceneEditor.textOf(editor.document);
      for (const index of /** @type {number[]} */ (item.value)) {
        if (target && !isFile(target)) return; // not into what a brush made
        const after = sceneText.reparentEntity(text, index, target ? target.index : null);
        if (after === null) {
          vscode.window.showInformationMessage("An entity can't go under itself or one of its children.");
          return;
        }
        text = after;
      }
      await editor.edit(text);
    },
  };

  const view = vscode.window.createTreeView(VIEW, {
    treeDataProvider: provider,
    dragAndDropController: dragAndDrop,
    showCollapseAll: true,
    canSelectMany: true,
  });
  /**
   * The entity this panel last showed selected itself (a click in the
   * viewport, a new entity): the tree selects only that one then, which
   * isn't the editor choosing it alone (a Ctrl/Cmd-click kept the others).
   * @type {number | null}
   */
  let revealing = null;
  /** Show entity `index` selected (only it, in the tree). @param {number} index @param {boolean} focus */
  const show = (index, focus) => {
    revealing = index;
    // Revealing what's selected already changes nothing: don't wait on it.
    setTimeout(() => {
      if (revealing === index) revealing = null;
    }, 500);
    return view.reveal(element(index), { select: true, focus, expand: true });
  };
  read();
  const refresh = () => {
    read();
    emitter.fire(undefined);
    const editor = sceneEditor.currentEditor();
    view.description = editor ? editor.document.uri.path.split("/").pop() : undefined;
  };
  refresh();

  /** The entity a command is for: the one it was given (a menu), else the selection. */
  const target = (/** @type {Element | undefined} */ given) => {
    const chosen = given || view.selection[0];
    return isFile(chosen) ? chosen : undefined;
  };
  /** The made entity this panel last showed selected itself (a pick in the viewport). @type {string | null} */
  let revealingMade = null;
  /** Show what a brush made selected (`ref`), if it's listed. @param {MadeRef} ref */
  const showMade = (ref) => {
    const made = mades.get(madeKey(ref));
    if (!made) return Promise.resolve();
    revealingMade = made.key;
    setTimeout(() => {
      if (revealingMade === made.key) revealingMade = null;
    }, 500);
    return view.reveal(made, { select: true, focus: false, expand: true });
  };
  /** Apply `after` to the current editor, then select entity `select` (if any; with `also`, those too). */
  const apply = async (/** @type {string} */ after, /** @type {number | null} */ select, /** @type {number[]} */ also = []) => {
    const editor = sceneEditor.currentEditor();
    if (!editor || !(await editor.edit(after))) return;
    refresh();
    if (select !== null) {
      editor.selectMany([...also, select], select);
      try {
        await show(select, true);
      } catch (err) {
        log.appendLine(`scene panel: ${String(err)}`);
      }
    } else {
      editor.select(null);
    }
  };
  const text = () => {
    const editor = sceneEditor.currentEditor();
    return editor ? sceneEditor.textOf(editor.document) : undefined;
  };

  context.subscriptions.push(
    view,
    sceneEditor.onDidChange(refresh),
    // A click in the viewport picked an entity: shown selected here too.
    sceneEditor.onDidPick(({ editor, index, made }) => {
      if (editor !== sceneEditor.currentEditor() || !view.visible) return;
      if (index === null && made) {
        showMade(made).then(undefined, (err) => {
          log.appendLine(`scene panel: ${String(err)}`);
        });
        return;
      }
      if (index === null) return;
      show(index, false).then(undefined, (err) => {
        log.appendLine(`scene panel: ${String(err)}`);
      });
    }),
    view.onDidChangeSelection((event) => {
      const editor = sceneEditor.currentEditor();
      if (!editor) return;
      const shown = revealing;
      revealing = null;
      const shownMade = revealingMade;
      revealingMade = null;
      // What a brush made: selected alone (the last chosen), unless this
      // panel showed it for the editor's selection.
      const made = /** @type {MadeElement[]} */ (event.selection.filter((e) => "made" in e));
      if (made.length) {
        const last = made[made.length - 1];
        if (shownMade === last.key && editor.made && madeKey(editor.made.ref) === last.key) return;
        editor.selectMade(last.made);
        return;
      }
      const files = event.selection.filter(isFile);
      if (event.selection.length && !files.length) return; // a group: nothing to select
      if (files.length) {
        const indices = files.map((e) => e.index);
        // Shown by this panel, not chosen: the editor's selection stands.
        if (indices.length === 1 && indices[0] === shown && editor.selection.includes(shown)) return;
        // The active one: the one just added, else the one that was.
        const added = indices.find((i) => !editor.selection.includes(i));
        const active = added !== undefined ? added : editor.selected !== null && indices.includes(editor.selected) ? editor.selected : indices[indices.length - 1];
        editor.selectMany(indices, active);
        return;
      }
      // Nothing selected: the selected item went away, as when its entity
      // is renamed (item ids include the name: from the Properties tab, the
      // text). While the entity is still there, it stays selected (its new
      // item selected again, not focused); deleting it deselects (`apply`).
      const kept = editor.selected;
      if (kept !== null && kept < list.length) {
        if (view.visible) {
          show(kept, false).then(undefined, (err) => {
            log.appendLine(`scene panel: ${String(err)}`);
          });
        }
        return;
      }
      editor.select(null);
    }),
    (() => {
      /** The last row clicked, and when. */
      let last = { id: "", at: 0 };
      return vscode.commands.registerCommand(CLICKED, (/** @type {string} */ id) => {
        const now = Date.now();
        const double = id === last.id && now - last.at < DOUBLE_CLICK;
        last = double ? { id: "", at: 0 } : { id, at: now };
        if (double) sceneEditor.currentEditor()?.showProperties();
      });
    })(),
    vscode.commands.registerCommand("okami.sceneAddEntity", async () => {
      const now = text();
      if (now === undefined) return;
      const added = sceneText.addEntity(now, null);
      await apply(added.text, added.index);
    }),
    vscode.commands.registerCommand("okami.sceneAddChild", async (/** @type {Element | undefined} */ given) => {
      const now = text();
      const parent = target(given);
      if (now === undefined) return;
      const added = sceneText.addEntity(now, parent ? parent.index : null);
      await apply(added.text, added.index);
    }),
    vscode.commands.registerCommand("okami.sceneRename", async (/** @type {Element | undefined} */ given) => {
      const now = text();
      const entity = target(given);
      if (now === undefined || !entity) return;
      const old = list[entity.index]?.name ?? "";
      const name = await vscode.window.showInputBox({
        title: "Rename entity",
        value: old,
        validateInput: (value) =>
          !value.trim() ? "A name can't be empty."
          : list.some((e) => e.index !== entity.index && e.name === value.trim()) ? "Another entity has this name."
          : undefined,
      });
      if (name === undefined || name.trim() === old) return;
      const latest = text();
      const after = latest === undefined ? null : sceneText.renameEntity(latest, entity.index, name);
      if (after !== null) await apply(after, entity.index);
    }),
    vscode.commands.registerCommand("okami.sceneDelete", async (/** @type {Element | undefined} */ given) => {
      const now = text();
      const indices = chosenAll(given);
      if (now === undefined || !indices.length) return;
      /** @type {Set<number>} */
      const gone = new Set();
      for (const i of indices) for (const n of sceneText.subtree(list, i)) gone.add(n);
      const under = gone.size - indices.length;
      if (under > 0) {
        const label = indices.length === 1 ? (list[indices[0]]?.name ?? `entity ${indices[0] + 1}`) : `these ${indices.length} entities`;
        const yes = "Delete";
        const pick = await vscode.window.showWarningMessage(
          `Delete ${label} and the ${under} ${under === 1 ? "entity" : "entities"} under ${indices.length === 1 ? "it" : "them"}?`,
          { modal: true },
          yes,
        );
        if (pick !== yes) return;
      }
      await apply(sceneText.deleteEntity(now, indices), null);
    }),
    // Copy, cut, paste, duplicate: the entity and everything under it, as
    // its text on the clipboard (sceneText.copyEntities); from the menu,
    // the panel's keys or the viewport's (sceneEditor.js).
    vscode.commands.registerCommand("okami.sceneCopy", async (/** @type {Element | undefined} */ given) => {
      const copied = copy(given);
      if (copied) await vscode.env.clipboard.writeText(copied.text);
    }),
    vscode.commands.registerCommand("okami.sceneCut", async (/** @type {Element | undefined} */ given) => {
      const copied = copy(given);
      if (!copied) return;
      await vscode.env.clipboard.writeText(copied.text);
      await apply(sceneText.deleteEntity(copied.scene, copied.indices), null);
    }),
    vscode.commands.registerCommand("okami.scenePaste", async (/** @type {Element | undefined} */ given) => {
      await paste(await vscode.env.clipboard.readText(), chosen(given));
    }),
    vscode.commands.registerCommand("okami.sceneDuplicate", async (/** @type {Element | undefined} */ given) => {
      const copied = copy(given);
      // Beside the original, the clipboard untouched.
      if (copied) await paste(copied.text, null);
    }),
  );

  /** The entity a paste goes beside: the one given (a menu), else the editor's active one. */
  function chosen(/** @type {Element | undefined} */ given) {
    const editor = sceneEditor.currentEditor();
    return isFile(given) ? given.index : editor ? editor.selected : null;
  }
  /**
   * The entities a command is for: the editor's selection, or the one
   * given (a menu on an entity outside the selection: it alone).
   * @param {Element | undefined} given @returns {number[]}
   */
  function chosenAll(given) {
    const editor = sceneEditor.currentEditor();
    const selection = editor ? editor.selection : [];
    if (given && !isFile(given)) return [];
    if (given && !selection.includes(given.index)) return [given.index];
    return [...selection];
  }
  /** The chosen entities' text (and the scene's, and their indices), if there are some. */
  function copy(/** @type {Element | undefined} */ given) {
    const scene = text();
    const indices = chosenAll(given);
    if (scene === undefined || !indices.length) return undefined;
    const copied = sceneText.copyEntities(scene, indices);
    return copied === null ? undefined : { text: copied, scene, indices };
  }
  /**
   * Paste `clip`: beside entity `beside` (under its parent), or with nothing
   * chosen, where the copy was (its parent, if this scene has it).
   * @param {string} clip @param {number | null} beside
   */
  async function paste(clip, beside) {
    const scene = text();
    if (scene === undefined) return;
    const all = sceneText.entities(scene);
    const parentName = beside === null ? undefined : all[beside]?.parent;
    const parent = parentName === undefined ? undefined : parentName === null ? null : all.find((e) => e.name === parentName)?.index ?? null;
    const result = sceneText.pasteEntities(scene, clip, parent);
    if ("error" in result) {
      vscode.window.showInformationMessage(result.error);
      return;
    }
    // Every top one pasted selected, the first the active one.
    await apply(result.text, result.index, result.tops);
  }
}

module.exports = { register };
