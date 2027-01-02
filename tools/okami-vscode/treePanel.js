// @ts-check
// The Animation Tree editor (docs/design/third-person.md §6): the default
// editor of `*.animation.toml` (a custom editor, `okami.animationTree`;
// *Reopen Editor With… → Text Editor* shows the TOML), running okami-webview's
// AnimationTreeApp (crates/okami-webview/src/tree.rs), which draws the tree
// and makes every change to its text. This side keeps the document: the
// view's edits are put in it, unsaved until Ctrl+S, and what's changed
// elsewhere goes to the view. It reads which clips and joints the character's
// glTF file has (gltfInfo.js), gives what's selected to the Properties tab
// (propertiesView.js), whose edits go to the view, and runs the character's
// preview in the project's helper (sharedHelper.js).
// Message formats: the doc comment at the top of tree.rs.
"use strict";

const vscode = require("vscode");
const path = require("path");
const content = require("./content");
const materialPreview = require("./materialPreview");
const projects = require("./projects");
const properties = require("./propertiesView");
const sharedHelper = require("./sharedHelper");
const { gltfInfo, modelsNamed } = require("./gltfInfo");
const { helperRun } = require("./helperRun");
const { TextHistory } = require("./textHistory");
const { webviewHtml } = require("./webviewHtml");

/** The custom editor's view type (package.json `customEditors`). */
const VIEW_TYPE = "okami.animationTree";

/** The open editors. @type {Set<{ panel: vscode.WebviewPanel, history: (way: "undo" | "redo") => void }>} */
const open = new Set();
let nextSource = 1;

/** @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log */
function register(context, log) {
  const active = (/** @type {"undo" | "redo"} */ way) => {
    for (const editor of open) if (editor.panel.active) editor.history(way);
  };
  context.subscriptions.push(
    // Ctrl+Z, Ctrl+Shift+Z / Ctrl+Y in the editor (package.json
    // `keybindings`): the history Properties' Ctrl+Z goes back in too.
    vscode.commands.registerCommand("okami.undoTree", () => active("undo")),
    vscode.commands.registerCommand("okami.redoTree", () => active("redo")),
    vscode.window.registerCustomEditorProvider(
      VIEW_TYPE,
      {
        resolveCustomTextEditor(document, panel) {
          attach(context, panel, document, projects.locateContent(document.uri.fsPath), log);
        },
      },
      { webviewOptions: { retainContextWhenHidden: true }, supportsMultipleEditorsPerDocument: false },
    ),
  );
}

/** A document's text with `\n` line ends, as the view holds it. @param {vscode.TextDocument} document */
function textOf(document) {
  return document.getText().replace(/\r\n/g, "\n");
}

/**
 * Run the editor of `document` in `panel`; `at`: where it is in a project
 * (null: in none, so there's no character to show).
 * @param {vscode.ExtensionContext} context @param {vscode.WebviewPanel} panel @param {vscode.TextDocument} document
 * @param {{ dir: string, rel: string, file: string } | null} at @param {vscode.OutputChannel} log
 */
function attach(context, panel, document, at, log) {
  const file = at ? at.file : path.basename(document.uri.fsPath);
  const root = at ? path.join(at.dir, ...at.rel.split("/")) : path.dirname(document.uri.fsPath);
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  panel.webview.options = { enableScripts: true, localResourceRoots: [media] };
  const note = (/** @type {string} */ line) => log.appendLine(`animation tree: ${file}: ${line}`);
  let ready = false;
  let disposed = false;
  /** @param {any} message */
  const post = (message) => {
    if (ready && !disposed) panel.webview.postMessage(message);
  };

  // ---- the character: its clips and joints -----------------------------------------
  let told = "";
  const tellModels = (again = false) => {
    const named = modelsNamed(textOf(document));
    if (!again && named.join("\n") === told) return;
    told = named.join("\n");
    /** @type {Record<string, any>} */
    const models = {};
    for (const name of named) {
      const full = content.resolveInside(root, name);
      if (!full) continue;
      try {
        models[name] = gltfInfo(full);
      } catch (err) {
        note(`${name}: ${/** @type {Error} */ (err).message}`);
      }
    }
    post({ type: "models", models });
  };
  const watcher = vscode.workspace.createFileSystemWatcher(new vscode.RelativePattern(vscode.Uri.file(root), "**/*.{glb,gltf}"));
  for (const changed of [watcher.onDidChange, watcher.onDidCreate, watcher.onDidDelete]) changed(() => tellModels(true));

  // ---- the document ----------------------------------------------------------------
  const history = new TextHistory(textOf(document));
  /** The texts the view's own edits make, not yet seen changed to: not sent back. @type {string[]} */
  const echoes = [];
  const write = async (/** @type {string} */ text) => {
    const edit = new vscode.WorkspaceEdit();
    edit.replace(document.uri, new vscode.Range(document.positionAt(0), document.positionAt(document.getText().length)), text);
    if (!(await vscode.workspace.applyEdit(edit))) note("couldn't change the file");
  };
  /** One edit after another: each is made over the last's text. */
  let writing = Promise.resolve();
  const edited = (/** @type {string} */ before, /** @type {string} */ after) => {
    writing = writing.then(async () => {
      if (disposed) return;
      if (textOf(document) !== before) {
        // (Changed elsewhere meanwhile: the view starts over from that.)
        post({ type: "text", text: textOf(document) });
        return;
      }
      if (before === after) return;
      echoes.push(after);
      await write(after);
      const left = echoes.indexOf(after);
      if (left >= 0) echoes.splice(left, 1);
    }).catch((err) => note(String(err)));
  };
  const step = (/** @type {"undo" | "redo"} */ way) => {
    writing = writing.then(async () => {
      const text = disposed ? null : history[way]();
      if (text !== null) await write(text);
    }).catch((err) => note(String(err)));
  };
  const onChange = vscode.workspace.onDidChangeTextDocument((event) => {
    if (event.document !== document || disposed) return;
    tellUnsaved();
    if (event.contentChanges.length === 0) return; // (saved, or not any more)
    const text = textOf(document);
    history.changed(text, Date.now());
    tellModels();
    if (echoes.includes(text)) return;
    post({ type: "text", text });
  });
  const onSave = vscode.workspace.onDidSaveTextDocument((saved) => {
    if (saved === document) tellUnsaved();
  });

  // ---- the Properties tab ----------------------------------------------------------
  const key = `tree-${nextSource++}`;
  /** @type {import("./propertiesView").Source} */
  const source = {
    key,
    state: null,
    handle: (/** @type {any} */ message) => {
      if (message.type === "tree_edit" && message.edit) post({ type: "tree_edit", edit: message.edit });
    },
    undo: () => step("undo"),
    redo: () => step("redo"),
  };
  properties.track(source);
  properties.follow(source);

  // ---- the character's preview -----------------------------------------------------
  /** @type {{ send: (command: any) => void, stop: () => void } | undefined} */
  let previewing;
  const held = new materialPreview.HeldFrames();
  if (!panel.visible) held.hide();
  /** Its `size`, `pose` and `unsaved`, said again to a helper started again. @type {Map<string, any>} */
  const said = new Map();
  const say = (/** @type {any} */ command) => {
    if (["size", "pose", "unsaved"].includes(command.type)) said.set(command.type, command);
    if (previewing) previewing.send(command);
  };
  function tellUnsaved() {
    const command = { type: "unsaved", files: document.isDirty ? { [file]: textOf(document) } : {} };
    if (JSON.stringify(command) !== JSON.stringify(said.get("unsaved"))) say(command);
  }
  const toView = (/** @type {any} */ event) => {
    if (held.pass(event)) post({ type: "preview", event });
  };
  const startPreview = () => {
    if (previewing || disposed || !at) return;
    tellUnsaved();
    toView({ type: "starting" });
    const handle = sharedHelper.attachPreview({
      key: path.resolve(at.dir),
      run: helperRun(at.dir),
      opening: () => [{ type: "open", path: file }, ...said.values()],
      start: materialPreview.startPreview,
      onEvent: (event) => {
        if (previewing !== handle || disposed) return;
        if (event && event.type === "stopped") previewing = undefined;
        toView(event);
      },
      log: (line) => log.appendLine(line),
    });
    previewing = handle;
  };

  const editor = { panel, history: step };
  open.add(editor);
  panel.onDidChangeViewState(() => {
    if (panel.active) properties.follow(source);
    if (!panel.visible) held.hide();
    else if (held.hidden) {
      const { newest, acknowledge } = held.show();
      if (newest) post({ type: "preview", event: newest });
      for (let i = 0; i < acknowledge; i++) if (previewing) previewing.send({ type: "frame" });
    }
  });
  panel.onDidDispose(() => {
    disposed = true;
    open.delete(editor);
    onChange.dispose();
    onSave.dispose();
    watcher.dispose();
    const handle = previewing;
    previewing = undefined;
    if (handle) handle.stop();
    properties.forget(source);
  });
  panel.webview.onDidReceiveMessage((message) => {
    switch (message && message.type) {
      case "ready":
        ready = true;
        post({ type: "tree", file, text: textOf(document) });
        tellModels(true);
        startPreview();
        return;
      case "edit":
        if (typeof message.before === "string" && typeof message.after === "string") edited(message.before, message.after);
        return;
      case "select":
        properties.update(source, { type: "tree", item: message.item, source: key });
        return;
      case "show_properties":
        properties.reveal();
        return;
      case "preview_command":
        if (message.command && typeof message.command.type === "string") say(message.command);
        return;
      case "preview_start":
        startPreview();
        return;
      case "error":
        note(message.message);
        require("./notify").errors().error(`animation tree ${file}`, `the animation tree (${file}): ${message.message}`);
        return;
      case "log":
        note(message.message);
        return;
    }
  });
  panel.webview.html = webviewHtml(panel.webview, media, "animation_tree");
}

module.exports = { register };
