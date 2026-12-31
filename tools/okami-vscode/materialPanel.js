// @ts-check
// The inspector (docs/design/materials.md §9, docs/design/scene-generators.md):
// the default editor of `*.gen.toml` (a library of generators: one output
// at a time, a material, texture or mesh, picked in its header) and
// `*.function.toml` (a custom editor, `okami.inspector`:
// clicking one in the Explorer opens it; *Reopen Editor With… → Text Editor*
// shows the TOML), and an editor a scene may be opened with (its
// generators: `okami.sceneInspector`; the scene editor is a scene's default), running okami-webview's MaterialInspector
// (crates/okami-webview/src/material.rs). This side asks the project's okami
// to describe the file's output (`okami-content-builder --inspect
// file#output`, content.js) and sends the result over, and asks again
// whenever it, a function file or another generator file of its content
// folder changes. The output's live preview is a tab of the project's
// helper, the process its scene tabs share (sharedHelper.js), open while the
// inspector is, told when another output is picked. The
// selected block (a node's, or one picked in Blocks) is shown in the
// Properties tab (propertiesView.js): the inspector is one of its sources.
// A particle effect's tracks are shown and edited in the Timeline while its
// inspector is the one in front (effectTracks.js).
// The live preview is in the inspector's own view, over its top-right corner.
// Message formats: the doc comment at the top of material.rs.
"use strict";

const vscode = require("vscode");
const { isScene } = require("./sceneFiles");
const path = require("path");
const content = require("./content");
const effectTracks = require("./effectTracks");
const materialPreview = require("./materialPreview");
const projects = require("./projects");
const properties = require("./propertiesView");
const sharedHelper = require("./sharedHelper");
const { webviewHtml } = require("./webviewHtml");
const brushTypes = require("./brushTypes");
const { helperRun } = require("./helperRun");

/** The custom editor's view type (package.json `customEditors`). */
const VIEW_TYPE = "okami.inspector";
/** The same, for a scene's generators (an option: a scene opens in the scene editor). */
const SCENE_VIEW_TYPE = "okami.sceneInspector";
/** Wait this long after a change before inspecting again (saves come in bursts). */
const SETTLE_MS = 300;

/**
 * The open inspectors: each one's panel, what Ctrl+S does in it, and how
 * to tell its view something (Ctrl+Z: `undo`).
 * @type {Set<{ panel: vscode.WebviewPanel, save: () => Promise<void>, post: (message: any) => void }>}
 */
const open = new Set();
/**
 * The output to show first in a file's inspector about to open, by the
 * file's `projects.pathKey` (`inspect` of `file#gen.out`).
 * @type {Map<string, string>}
 */
const wanted = new Map();
/**
 * The tile to go to in a file's inspector about to open (`goToTile`), by
 * the file's `projects.pathKey`: told once its view is ready.
 * @type {Map<string, { tile: number, output: string | null }>}
 */
const wantedTiles = new Map();

/**
 * Register `okami.inspectMaterial` and `okami.inspectFunction` (at
 * activation; the same thing, two menu titles). The argument names the
 * file: `{ project: { path }, content, file, column? }` (a Projects view item,
 * or the content browser's request; `column`: where to open it).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  /** @param {any} item */
  const run = (item) => {
    if (item && item.project && typeof item.content === "string" && typeof item.file === "string") {
      inspect(context, item.project.path, item.content, item.file, log, item.column);
    }
  };
  context.subscriptions.push(
    // The game's code changed: its brush types may have (asked again when
    // a tileset is shown next).
    vscode.workspace.onDidSaveTextDocument((doc) => {
      if (doc.fileName.endsWith(".rs")) brushTypes.forget();
    }),
    vscode.commands.registerCommand("okami.inspectMaterial", run),
    vscode.commands.registerCommand("okami.inspectFunction", run),
    // Ctrl+S in an inspector (package.json `keybindings`): its file and
    // the function files it changed.
    vscode.commands.registerCommand("okami.saveInspector", async () => {
      for (const inspector of open) {
        if (inspector.panel.active) await inspector.save();
      }
    }),
    // Ctrl+Z, Ctrl+Shift+Z / Ctrl+Y in an inspector: its own history of
    // the changes made in it (the view keeps it; the document's undo
    // would miss the function files it changed).
    vscode.commands.registerCommand("okami.undoInspector", () => tell("undo")),
    vscode.commands.registerCommand("okami.redoInspector", () => tell("redo")),
    ...[VIEW_TYPE, SCENE_VIEW_TYPE].map((viewType) =>
      vscode.window.registerCustomEditorProvider(
        viewType,
        {
          // The inspector reads the file from disk (the builder does); the
          // document names it, and takes the inspector's edits (where the
          // nodes are, `[layout]`; comments), unsaved until Ctrl+S.
          resolveCustomTextEditor(document, panel) {
            const at = projects.locateContent(document.uri.fsPath);
            if (!at) {
              panel.webview.html = notInContent(document.uri.fsPath);
              return;
            }
            attach(context, panel, document, at.dir, at.rel, at.file, log);
          },
        },
        // One inspector per file; keep its state while the tab is hidden.
        { webviewOptions: { retainContextWhenHidden: true }, supportsMultipleEditorsPerDocument: false },
      ),
    ),
  );
}

/**
 * A document's text with `\n` line ends, as the view holds files (an
 * edit's `\n`s become the document's own line ends, CRLF on Windows: so
 * texts are compared, and sent, this way).
 * @param {vscode.TextDocument} document
 */
function textOf(document) {
  return document.getText().replace(/\r\n/g, "\n");
}

/**
 * Tell the active inspector's view `type` (`undo`, `redo`).
 * @param {string} type
 */
function tell(type) {
  for (const inspector of open) {
    if (inspector.panel.active) inspector.post({ type });
  }
}

/**
 * The page shown for a material or function outside every content folder.
 * @param {string} file
 */
function notInContent(file) {
  const escape = (/** @type {string} */ s) => s.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
  return `<!doctype html><html><body style="font-family: var(--vscode-font-family); color: var(--vscode-foreground); padding: 1em">
<p>${escape(path.basename(file))} isn't in a content folder of an okami project, so it can't be inspected.</p>
<p>To see its TOML: <b>Reopen Editor With… → Text Editor</b> (the editor's <b>⋯</b> menu).</p></body></html>`;
}

/**
 * Show the inspector of `file` (a path in project `dir`'s content folder
 * `rel`): its custom editor, which VS Code reveals if it's open.
 * @param {vscode.ExtensionContext} _context @param {string} dir @param {string} rel @param {string} file
 * @param {vscode.OutputChannel} _log
 */
async function inspect(_context, dir, rel, file, _log, column) {
  // `file#gen.out`: that output first (or now, if it's open).
  const [name, part] = file.split("#");
  const full = content.resolveInside(path.join(dir, ...rel.split("/")), name);
  if (!full) return;
  if (part) {
    const key = projects.pathKey(full);
    const showing = [...open].find((i) => i.key === key);
    if (showing) showing.show(part);
    else wanted.set(key, part);
  }
  const viewType = isScene(name) ? SCENE_VIEW_TYPE : VIEW_TYPE;
  // Asked for a column (from Properties): a tab of its own, see `openAsset` (contentPanel.js).
  const options = column === undefined ? undefined : { viewColumn: column, preview: false };
  await vscode.commands.executeCommand("vscode.openWith", vscode.Uri.file(full), viewType, options);
}

/**
 * Show output `file` (`platformer.gen.toml#tiles.brushes`, in project
 * `dir`'s content folder `rel`) in its inspector, and go to tile `tile`
 * of its `tileset` node (null: just the output): the node selected, the
 * tile selected in its tile grid in Properties (the Brush Palette's
 * double-click).
 * @param {string} dir @param {string} rel @param {string} file @param {number | null} tile
 */
async function goToTile(dir, rel, file, tile) {
  const full = content.resolveInside(path.join(dir, ...rel.split("/")), file.split("#")[0]);
  if (!full) throw new Error(`${file} isn't in the content folder`);
  if (tile !== null) {
    const key = projects.pathKey(full);
    const showing = [...open].find((i) => i.key === key);
    const output = file.split("#")[1] || null;
    if (showing) showing.post({ type: "select_tile", tile, output });
    else wantedTiles.set(key, { tile, output });
  }
  await inspect(undefined, dir, rel, file, undefined, undefined);
}

/**
 * Run the inspector in `panel` (a custom editor's, of `document`) for
 * `file` (a path in project `dir`'s content folder `rel`).
 * @param {vscode.ExtensionContext} context @param {vscode.WebviewPanel} panel
 * @param {vscode.TextDocument} document @param {string} dir @param {string} rel @param {string} file @param {vscode.OutputChannel} log
 */
function attach(context, panel, document, dir, rel, file, log) {
  const root = path.join(dir, ...rel.split("/"));
  const full = path.join(root, ...file.split("/"));
  const key = projects.pathKey(full);
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  panel.webview.options = { enableScripts: true, localResourceRoots: [media] };
  /** @param {any} message */
  const post = (message) => panel.webview.postMessage(message);
  // Where Build puts this content folder (which other materials share
  // the shader, as of then).
  const out = projects.outputFolder(dir, rel);

  // The Properties tab follows this inspector while it's the active tab:
  // the selected block's details, on the latest inspection's blocks. A
  // link's other end clicked there is selected here (the Blocks tab).
  /** @type {any} */
  let blocks = null;
  /** @type {string | null} */
  let block = null;
  /** The selected node when it's a `tileset`: its tile grid (in Properties), or null. @type {any} */
  let tileset = null;
  /** @type {import("./propertiesView").Source} */
  const source = {
    state: null,
    handle: (/** @type {any} */ message) => {
      if (message.type === "select" && typeof message.block === "string") post({ type: "select_block", block: message.block });
      // A tile changed in the tile grid: written by the inspector (its
      // text, as an edit of the file, with its undo).
      else if (message.type === "tile_edit" && message.edit) post({ type: "tile_edit", edit: message.edit });
      // The tileset's picture, for the tile grid.
      else if (message.type === "read" && typeof message.path === "string") properties.stream(source, content.readPreview(root, message.path));
    },
  };
  const live = materialPreview.hasPreview(file);
  const showBlock = () => {
    // (No blocks, but a tileset selected: its tile grid still.)
    const engine = blocks || (tileset ? { revision: 0, workstreams: [], mail_links: [] } : null);
    // A tileset: the game's brush types with it (asked once per project;
    // shown again when they come).
    const tiles = tileset
      ? (() => {
          const known = brushTypes.brushTypes(dir, helperRun(dir), () => !disposed && showBlock(), {
            log: (line) => log.appendLine(`inspector: ${line}`),
          });
          return {
            ...tileset,
            types: known.types,
            collision_layers: known.layers,
            ...(known.note ? { types_note: known.note } : {}),
          };
        })()
      : null;
    properties.update(
      source,
      engine
        ? { type: "block", engine, block, ...(tiles ? { tileset: tiles } : {}) }
        : { type: "clear" },
    );
  };

  // The live preview, shown in this view (owner, 2026-12-28: "pinned to
  // the top right" of the graph viewer): a generator file's output (a
  // function has none), run while the inspector is open. While its tab is
  // hidden its frames are held (`HeldFrames`: not acknowledged, so it
  // waits). The view says what to show (the selected node), turns the
  // camera and sets Bindings' values, kept to give a restarted process.
  /** @type {{ send: (command: any) => void, stop: () => void } | undefined} */
  let previewing;
  const held = new materialPreview.HeldFrames();
  if (!panel.visible) held.hide();
  /** Bindings' values, by name. @type {Map<string, any>} */
  const values = new Map();
  /** The view's last `size` and `show` (its node), said again to a helper started again. @type {Map<string, any>} */
  const told = new Map();
  const toView = (/** @type {any} */ event) => {
    if (held.pass(event)) post({ type: "preview", event });
  };
  const startPreview = () => {
    if (previewing || disposed || !live) return;
    toView({ type: "starting" });
    // The project's helper, shared with its scene tabs (sharedHelper.js).
    const handle = sharedHelper.attachPreview({
      key: path.resolve(dir),
      run: helperRun(dir),
      // (Asked again when the helper starts again.)
      opening: () => [
        { type: "open", path: output ? `${file}#${output}` : file },
        ...[...values].map(([name, value]) => ({ type: "set", name, value })),
        ...told.values(),
      ],
      start: materialPreview.startPreview,
      // Only the running one's (a stopped one's last words come late).
      onEvent: (event) => {
        if (previewing !== handle || disposed) return;
        if (event && event.type === "stopped") previewing = undefined;
        toView(event);
      },
      log: (line) => log.appendLine(line),
    });
    previewing = handle;
  };
  const stopPreview = () => {
    const handle = previewing;
    previewing = undefined;
    held.show();
    if (handle) handle.stop();
  };
  properties.follow(source);
  // The output shown, when it's a particle effect: its tracks are in the
  // Timeline while this is the inspector in front (and after, until a
  // scene editor is). The view makes the Timeline's changes, its own kind
  // of change (its undo); hidden it's asleep, so the document gets them.
  /** @type {any[] | null} what its functions take; null: not an effect */
  let tracks = null;
  const effect = () => ({
    file,
    output: output || "",
    text: textOf(document),
    tracks: tracks || [],
    edit: (/** @type {string} */ before, /** @type {string} */ after) => {
      if (panel.visible) post({ type: "put_text", before, after });
      else change(document, before, after, false).then((made) => made || effectTracks.update(inspector, effect()));
    },
    // (Active, it has had the keys: package.json's `okami.undoInspector`.)
    history: (/** @type {string} */ which) => {
      if (!panel.active) post({ type: which });
    },
  });
  const showTracks = () => {
    if (tracks) effectTracks.show(inspector, effect());
    else effectTracks.leave(inspector);
  };
  panel.onDidChangeViewState((e) => {
    if (e.webviewPanel.active) properties.follow(source);
    if (e.webviewPanel.active && tracks) showTracks();
    if (!e.webviewPanel.visible) held.hide();
    else if (held.hidden) {
      // Shown again: the newest frame, the others acknowledged.
      const { newest, acknowledge } = held.show();
      if (newest) post({ type: "preview", event: newest });
      for (let i = 0; i < acknowledge; i++) if (previewing) previewing.send({ type: "frame" });
    }
  });

  // The generator file's output inspected and previewed (`rock.albedo`;
  // none yet: the file's first, as the inspection says).
  /** @type {string | null} */
  let output = wanted.get(key) || null;
  wanted.delete(key);
  /** Show output `next` (picked in the header, or asked from outside): inspected, and previewed. @param {string} next */
  const show = (next) => {
    if (next === output) return;
    output = next;
    told.delete("show"); // the other output's node
    run();
    if (previewing) previewing.send({ type: "show", output });
  };

  // One inspection at a time; a change during one runs another after it.
  let ready = false;
  let running = false;
  let again = false;
  let disposed = false;
  const run = async () => {
    if (!ready || disposed) return;
    if (running) {
      again = true;
      return;
    }
    running = true;
    post({ type: "busy" });
    try {
      const inspection = await content.inspectMaterial(dir, output ? `${file}#${output}` : file, root, out);
      if (inspection && typeof inspection.output === "string" && inspection.output) output = inspection.output;
      if (!disposed) {
        post({ type: "inspection", inspection, text: textOf(document) });
        blocks = inspection.blocks || null;
        showBlock();
        const was = tracks;
        tracks = inspection.kind === "particles" ? inspection.tracks || [] : null;
        // Opened, or another output picked: shown; inspected again (a
        // save): only if it still is the one shown.
        if (panel.active && (!was || !tracks)) showTracks();
        else if (tracks) effectTracks.update(inspector, effect());
        else effectTracks.leave(inspector);
      }
    } catch (err) {
      const message = String(/** @type {Error} */ (err).message || err);
      log.appendLine(`inspector: ${file}: ${message}`);
      if (!disposed) post({ type: "error", message });
    }
    running = false;
    if (again) {
      again = false;
      run();
    }
  };

  // Again when the file, a function or another generator file changes
  // (any: which ones it reads is the build's to say, and they're small).
  /** @type {NodeJS.Timeout | undefined} */
  let timer;
  const changed = (/** @type {vscode.Uri} */ uri) => {
    const name = uri.fsPath.toLowerCase();
    if (projects.pathKey(uri.fsPath) !== key && !name.endsWith(".function.toml") && !name.endsWith(".wgsl") && !materialPreview.holdsGenerators(name)) return;
    clearTimeout(timer);
    timer = setTimeout(run, SETTLE_MS);
  };
  const watcher = vscode.workspace.createFileSystemWatcher(
    new vscode.RelativePattern(vscode.Uri.file(root), "**/*.{gen.toml,material.toml,mesh.toml,texture.toml,brushes.toml,particles.toml,function.toml,wgsl}"),
  );
  watcher.onDidChange(changed);
  watcher.onDidCreate(changed);
  watcher.onDidDelete(changed);

  // The function files changed here (their documents, unsaved): saved
  // with this one.
  /** @type {Map<string, vscode.TextDocument>} */
  const touched = new Map();
  // Whether anything changed here is unsaved, for the view's note.
  const unsaved = () => post({ type: "unsaved", unsaved: [document, ...touched.values()].some((d) => d.isDirty) });
  const save = async () => {
    const documents = [document, ...touched.values()].filter((d) => d.isDirty);
    let saved = true;
    for (const d of documents) saved = (await d.save()) && saved;
    if (!saved) log.appendLine(`inspector: ${file}: couldn't save every change`);
    if (!disposed) unsaved();
  };
  const inspector = { panel, save, post, key, show };
  open.add(inspector);
  // Saved some other way (Save All, the text editor): the functions too.
  const onSave = vscode.workspace.onDidSaveTextDocument((d) => {
    if (d === document) save();
    else if ([...touched.values()].includes(d)) unsaved();
  });
  // The texts the view's own edits make, per document, not yet seen
  // changed to: those changes aren't sent back (by then the view may have
  // made another, and an old text sent back would undo it in the view).
  /** @type {Map<vscode.TextDocument, string[]>} */
  const echoes = new Map();
  /**
   * Make `target`'s text `after`, if it's still `before` (else false).
   * `own`: the view made the change, and has it already.
   * @param {vscode.TextDocument} target @param {string} before @param {string} after @param {boolean} own
   */
  const change = async (target, before, after, own) => {
    if (textOf(target) !== before) {
      log.appendLine(`inspector: ${path.basename(target.fileName)}: changed elsewhere since`);
      return false;
    }
    const edit = new vscode.WorkspaceEdit();
    edit.replace(target.uri, new vscode.Range(target.positionAt(0), target.positionAt(target.getText().length)), after);
    const expected = echoes.get(target) || [];
    if (own) {
      expected.push(after);
      echoes.set(target, expected);
    }
    if (await vscode.workspace.applyEdit(edit)) return true;
    if (own) expected.splice(expected.indexOf(after), 1);
    log.appendLine(`inspector: ${path.basename(target.fileName)}: couldn't change the file`);
    return false;
  };
  // Its text changed (an edit here, an undo, the text editor): the view
  // draws places and comments from the text, saved or not.
  const onChange = vscode.workspace.onDidChangeTextDocument((event) => {
    if (disposed) return;
    const d = event.document;
    const rel = d === document ? undefined : [...touched].find(([, t]) => t === d)?.[0];
    if (d !== document && rel === undefined) return;
    unsaved();
    if (d === document && tracks) effectTracks.update(inspector, effect());
    const text = textOf(d);
    const expected = echoes.get(d) || [];
    if (expected[0] === text) {
      expected.shift();
      return;
    }
    // From elsewhere: the view's edits in flight no longer apply.
    echoes.delete(d);
    post(rel === undefined ? { type: "text", text } : { type: "text", path: rel, text });
  });

  panel.onDidDispose(() => {
    disposed = true;
    open.delete(inspector);
    effectTracks.leave(inspector);
    onSave.dispose();
    onChange.dispose();
    clearTimeout(timer);
    watcher.dispose();
    stopPreview();
    properties.forget(source);
  });
  panel.webview.onDidReceiveMessage(async (message) => {
    switch (message && message.type) {
      case "ready":
        ready = true;
        run();
        if (wantedTiles.has(key)) {
          post({ type: "select_tile", ...wantedTiles.get(key) });
          wantedTiles.delete(key);
        }
        showBlock();
        startPreview();
        return;
      case "refresh":
        run();
        return;
      case "output":
        // Another output picked in the header: inspected, and previewed.
        if (typeof message.output === "string") show(message.output);
        return;
      case "block":
        // The selected block: its details in the Properties tab (opened by
        // a double-click: `show_properties`).
        block = typeof message.block === "string" ? message.block : null;
        tileset = message.tileset && typeof message.tileset === "object" ? message.tileset : null;
        showBlock();
        return;
      case "timeline":
        // Its tracks, asked for: the Timeline brought forward.
        showTracks();
        await vscode.commands.executeCommand("okami.timeline.focus");
        return;
      case "timeline_stale":
        if (tracks) effectTracks.update(inspector, effect());
        return;
      case "show_properties":
        // A node or block double-clicked: Properties opened on it (beside,
        // without focus).
        properties.reveal();
        return;
      case "preview":
        // For the preview process: a frame shown, its size, the camera, what
        // to show, and Bindings' values (kept, for a restart).
        if (!message.command || typeof message.command.type !== "string") return;
        if (message.command.type === "set" && typeof message.command.name === "string") {
          values.set(message.command.name, message.command.value);
        } else if (message.command.type === "reset") {
          if (typeof message.command.name === "string") values.delete(message.command.name);
          else values.clear();
        } else if (message.command.type === "size" || message.command.type === "show") {
          told.set(message.command.type, message.command);
        }
        if (previewing) previewing.send(message.command);
        return;
      case "preview_start":
        startPreview();
        return;
      case "error":
        log.appendLine(`inspector: ${file}: ${message.message}`);
        require("./notify").errors().error(`inspector ${file}`, `the inspector (${file}): ${message.message}`);
        return;
      case "log":
        log.appendLine(`inspector: ${file}: ${message.message}`);
        return;
      case "open":
        // A material that shares the shader, or a function the graph
        // calls: its own inspector.
        if (typeof message.path === "string") inspect(context, dir, rel, message.path, log);
        return;
      case "read":
        if (typeof message.path !== "string") return;
        if (message.path.endsWith(".function.toml")) {
          // A function file, to change: as the editor has it (an unsaved
          // change of ours included).
          const full = content.resolveInside(root, message.path);
          if (!full) return;
          const target = await vscode.workspace.openTextDocument(vscode.Uri.file(full));
          touched.set(message.path, target);
          post({ type: "bytes", path: message.path, mtime: 0, data: Buffer.from(textOf(target)).toString("base64") });
          return;
        }
        // A parameter's texture, for its node's picture.
        post(content.readPreview(root, message.path));
        return;
      case "edit": {
        // Nodes were moved (or a comment changed): the file with its
        // `[layout]` changed, this one or (`path`) a function's in the
        // content folder. Only over the text the view had (else it gets
        // the file again, and the user moves again). Not saved: the
        // document shows it changed, and Ctrl+S saves it (`save`).
        if (typeof message.before !== "string" || typeof message.after !== "string") return;
        let target = document;
        if (typeof message.path === "string") {
          const full = content.resolveInside(root, message.path);
          if (!full) return;
          target = await vscode.workspace.openTextDocument(vscode.Uri.file(full));
          touched.set(message.path, target);
        }
        if (await change(target, message.before, message.after, true)) return;
        post(message.path ? { type: "text", path: message.path, text: textOf(target) } : { type: "text", text: textOf(target) });
        if (target === document && tracks) effectTracks.update(inspector, effect());
        run();
        return;
      }
      case "open_file": {
        const target = content.resolveInside(root, message.path);
        // As text: "default" is the text editor, not this inspector.
        if (target) await vscode.commands.executeCommand("vscode.openWith", vscode.Uri.file(target), "default", vscode.ViewColumn.Beside);
        return;
      }
    }
  });
  panel.webview.html = webviewHtml(panel.webview, media, "material");
}

module.exports = { register, inspect, goToTile };
