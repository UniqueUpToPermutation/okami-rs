// @ts-check
// The content browser: the "Content" view in VS Code's bottom panel,
// running okami-webview's ContentBrowser (crates/okami-webview/src/content.rs)
// for one content folder at a time (clicking a content folder in the
// Projects view points it there; switching writes what's pending and
// reloads the view). This side owns the files: it lists the folder (and again whenever it changes), sends
// previews when asked, writes and deletes the TOML settings the browser
// edits, makes folders, trashes and renames, copies in what's dropped
// (each change one step in the shared undo history: undoHub.js), and gets
// the importers' settings from `okami-content-builder --describe`. Inspect
// Material opens materialPanel.js.
// Message formats: the doc comment at the top of content.rs.
"use strict";

const vscode = require("vscode");
const fs = require("fs");
const path = require("path");
const content = require("./content");
const sceneParts = require("./sceneParts");
const sceneText = require("./sceneText");
const projects = require("./projects");
const { webviewHtml } = require("./webviewHtml");
const properties = require("./propertiesView");
const undoHub = require("./undoHub");
const assetDrag = require("./assetDrag");

/**
 * One view running the browser: the Content view (app `content`), or the
 * Scenes view (app `scenes`: the same browser listing only the scene files
 * of the folder, wherever they are; it shows the content folder the Content
 * view last did, else the workspace project's own).
 * @typedef {{
 *   id: string, app: "content" | "scenes",
 *   hostView: vscode.WebviewView | null,
 *   target: Target | null,
 *   attached: { key: string, flush: () => Promise<void>, dispose: () => void } | null,
 * }} Panel
 */
/** @type {Panel} */
const contentView = { id: "okami.content", app: "content", hostView: null, target: null, attached: null };
/** @type {Panel} */
const scenesView = { id: "okami.scenes", app: "scenes", hostView: null, target: null, attached: null };
/** @type {vscode.ExtensionContext} */
let extContext;
/** @type {vscode.OutputChannel} */
let extLog;
/**
 * What the view shows: a content folder (`rel` in project `dir`), and the
 * folder/file to show in it once loaded.
 * @typedef {{ dir: string, rel: string, folder: string, select?: string, inside?: string }} Target
 */
/**
 * content folder → copies absolute `sources` into it (folder `target`)
 * through its open browser, so the browser can undo it.
 * @type {Map<string, (target: string, sources: string[]) => Promise<void>>}
 */
const importers = new Map();
/** content folder → posts a message to its (loaded) browser. @type {Map<string, (message: any) => void>} */
const posters = new Map();
/** Fires when a browser changed files (so the Projects view's folders can refresh). */
const changed = new vscode.EventEmitter();
/** @type {Map<string, Promise<any>>} project folder → its schema (asked once per session) */
const schemas = new Map();
/** Output folders whose thumbnails are being drawn (`okami-thumbnails` running). @type {Set<string>} */
const drawing = new Set();

/**
 * Register the Content view (at activation).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  extContext = context;
  extLog = log;
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  for (const panel of [contentView, scenesView]) {
    context.subscriptions.push(
      vscode.window.registerWebviewViewProvider(
        panel.id,
        {
          resolveWebviewView(view) {
            panel.hostView = view;
            view.webview.options = { enableScripts: true, localResourceRoots: [media] };
            view.onDidDispose(() => {
              if (panel.attached) panel.attached.dispose();
              panel.attached = null;
              panel.hostView = null;
            });
            if (!panel.target && panel === scenesView) panel.target = workspaceContent();
            if (panel.target) attach(panel, view, panel.target);
            else view.webview.html = placeholder();
          },
        },
        // Keep the WebAssembly app (and what's selected) while it's hidden.
        { webviewOptions: { retainContextWhenHidden: true } },
      ),
    );
  }
}

/**
 * The Scenes view's folder before the Content view has shown one: the
 * first workspace folder that is a project, its own content folder.
 * @returns {Target | null}
 */
function workspaceContent() {
  for (const folder of vscode.workspace.workspaceFolders || []) {
    const dir = folder.uri.fsPath;
    if (projects.isProject(dir) && projects.contentFolders(dir).includes(projects.CONTENT_DIR)) {
      return { dir, rel: projects.CONTENT_DIR, folder: "" };
    }
  }
  return null;
}

/**
 * Point `panel` at `next` (a no-op if it shows that folder already),
 * writing what's pending in the folder it showed first.
 * @param {Panel} panel @param {Target} next
 */
async function retarget(panel, next) {
  const key = projects.pathKey(path.join(next.dir, ...next.rel.split("/")));
  if (panel.attached && panel.attached.key === key) return false;
  panel.target = next;
  if (panel.hostView) {
    if (panel.attached) await panel.attached.flush();
    attach(panel, panel.hostView, next);
  }
  return true;
}

/** What the view shows before any content folder is opened. */
function placeholder() {
  return `<!doctype html><html><body style="font-family: var(--vscode-font-family); color: var(--vscode-descriptionForeground); padding: 1em">
    Click a content folder under a project in the okami <b>Projects</b> view to browse it here.</body></html>`;
}

/**
 * Show one of a project's content folders in the Content view: `rel`,
 * relative to the project (`content`, or `crates/foo/content`; see
 * projects.contentFolders), at `folder` in it, with `select` selected.
 * @param {vscode.ExtensionContext} _context @param {string} dir the project
 * @param {vscode.OutputChannel} _log @param {string} [rel]
 * @param {string} [folder] the folder in it to show
 * @param {string} [select] a file in it to select (its settings in Properties)
 * @param {{ inside?: string, show?: boolean }} [options] `inside`: a scene
 *   or library to go inside instead; `show` (default true): bring the view
 *   forward (false: only point it there, so the bottom panel stays on
 *   whatever tab it shows, the Timeline say).
 */
async function showContent(_context, dir, _log, rel = projects.CONTENT_DIR, folder = "", select = undefined, options = {}) {
  const { inside, show = true } = options;
  const next = { dir, rel, folder, select, inside };
  const key = projects.pathKey(path.join(dir, ...rel.split("/")));
  if (contentView.hostView && contentView.attached && contentView.attached.key === key) {
    // Already shown: just go there.
    const post = posters.get(key);
    if (post) post({ type: "navigate", folder, select, inside });
  } else {
    contentView.target = next;
    if (contentView.hostView) {
      // Write what's pending in the folder shown before leaving it.
      if (contentView.attached) await contentView.attached.flush();
      attach(contentView, contentView.hostView, next);
    }
  }
  // The Scenes view follows to the same content folder.
  await retarget(scenesView, { dir, rel, folder: "" });
  if (!show) return;
  // Show the view (VS Code makes it on first show, which then attaches).
  if (contentView.hostView) contentView.hostView.show(true);
  else await vscode.commands.executeCommand("okami.content.focus");
}

/**
 * Point `panel`'s view at `t`'s content folder: reload the app, list the folder,
 * and wire its messages, watcher, undo and Properties link (all undone by
 * the returned attachment's `dispose`, when the view switches folders).
 * @param {Panel} panel @param {vscode.WebviewView} view @param {Target} t
 */
function attach(panel, view, t) {
  if (panel.attached) panel.attached.dispose();
  // Posters, importers and drags name the Content view's browser; the
  // Scenes view is a second browser of the same folder.
  const main = panel === contentView;
  const { dir, rel, folder, select, inside } = t;
  const log = extLog;
  const root = path.join(dir, ...rel.split("/"));
  // Where it's built: the thumbnails are there.
  const out = projects.outputFolder(dir, rel);
  const key = projects.pathKey(root);
  const projectKey = projects.pathKey(dir);
  const project = projects.describe(dir).name;
  // The project's own content is just "the content"; a crate's says whose.
  const name = rel === projects.CONTENT_DIR ? project : `${project} · ${rel}`;
  /** This attachment, current while `panel.attached` is it. */
  const current = () => panel.attached !== null && panel.attached.flush === flush;
  const media = vscode.Uri.joinPath(extContext.extensionUri, "media");
  view.description = name;
  /** @type {vscode.Disposable[]} */
  const disposables = [];

  let ready = false;
  /** @param {any} message */
  const post = (message) => {
    if (ready) view.webview.postMessage(message);
  };
  const sendListing = () => {
    if (!fs.existsSync(root)) fs.mkdirSync(root, { recursive: true });
    post({ type: "content", project: name, ...content.scanContent(root) });
  };
  const sendSchema = (fresh = false) => {
    if (!projects.okamiSourceOf(dir)) {
      post({
        type: "schema_error",
        message: `${project}'s okami (its .okami submodule) isn't checked out, so its importers can't be asked. Use "Fetch okami" in the Projects view.`,
      });
      return;
    }
    if (fresh || !schemas.has(projectKey)) schemas.set(projectKey, content.describe(dir));
    post({ type: "status", message: "Asking okami for its importers (the first time compiles the builder)…" });
    /** @type {Promise<any>} */ (schemas.get(projectKey)).then(
      (schema) => post({ type: "schema", schema }),
      (err) => {
        schemas.delete(projectKey);
        log.appendLine(`content browser: okami-content-builder --describe failed:\n${err.message}`);
        post({ type: "schema_error", message: err.message });
      },
    );
  };

  // Rescan on changes, a little after the last one (saves come in bursts).
  /** @type {NodeJS.Timeout | undefined} */
  let timer;
  const watcher = vscode.workspace.createFileSystemWatcher(new vscode.RelativePattern(vscode.Uri.file(root), "**/*"));
  const changedSoon = () => {
    clearTimeout(timer);
    timer = setTimeout(sendListing, 150);
  };
  watcher.onDidChange(changedSoon);
  watcher.onDidCreate(changedSoon);
  watcher.onDidDelete(changedSoon);
  // The thumbnails, again whenever they're drawn (after each build).
  const sendThumbnails = () => post(content.readThumbnails(out));
  // okami's index and the app's (`@thumbnails/game/index.json`).
  const index = `${projects.outputRel(dir, rel)}/${content.THUMBNAILS}/**/index.json`;
  const thumbnailWatcher = vscode.workspace.createFileSystemWatcher(new vscode.RelativePattern(vscode.Uri.file(dir), index));
  thumbnailWatcher.onDidChange(sendThumbnails);
  thumbnailWatcher.onDidCreate(sendThumbnails);
  thumbnailWatcher.onDidDelete(sendThumbnails);
  // Drawn here, whenever the content is built (however it was: the build
  // command, the app starting, the tests) and they're older than the build.
  // One run per output folder at a time; another after it if the content
  // was built again meanwhile.
  // The project's own content's scenes are drawn again by its app after
  // (content.drawGameThumbnails: with the game's code, brushes and all).
  const gameToo = rel === projects.CONTENT_DIR;
  /** A run failed: not again until the next build (else it'd go round). */
  let gaveUp = false;
  const drawIfStale = () => {
    if (gaveUp) return;
    const okamiStale = content.thumbnailsStale(out);
    const gameStale = gameToo && content.gameThumbnailsStale(out);
    if (!projects.okamiSourceOf(dir) || drawing.has(out) || (!okamiStale && !gameStale)) return;
    drawing.add(out);
    const okami = () => {
      if (!okamiStale) return Promise.resolve();
      log.appendLine(`content browser: drawing the thumbnails of ${name} (the first time compiles okami-thumbnails)…`);
      return content.drawThumbnails(dir, rel).then(
        (summary) => {
          log.appendLine(`content browser: thumbnails of ${name}: ${summary}`);
          // Not left to the index's watcher alone.
          if (current()) sendThumbnails();
        },
        (err) => {
          gaveUp = true;
          log.appendLine(`content browser: okami-thumbnails failed for ${name}:\n${err.message}`);
        },
      );
    };
    const game = () => {
      if (!gameToo || !content.gameThumbnailsStale(out)) return Promise.resolve();
      log.appendLine(`content browser: drawing ${name}'s scenes with its app (the first time compiles it)…`);
      return content.drawGameThumbnails(sceneText.helperRun(dir)).then(
        (summary) => {
          log.appendLine(`content browser: ${name}'s scenes: ${summary}`);
          if (current()) sendThumbnails();
        },
        (err) => {
          gaveUp = true;
          log.appendLine(`content browser: the app didn't draw ${name}'s scenes:\n${err.message}`);
        },
      );
    };
    okami().then(game).finally(() => {
      drawing.delete(out);
      if (current()) drawIfStale();
    });
  };
  /** @type {NodeJS.Timeout | undefined} */
  let builtTimer;
  const builtSoon = () => {
    gaveUp = false; // built again: worth another try
    clearTimeout(builtTimer);
    builtTimer = setTimeout(drawIfStale, 500);
  };
  const manifestWatcher = vscode.workspace.createFileSystemWatcher(new vscode.RelativePattern(vscode.Uri.file(dir), `${projects.outputRel(dir, rel)}/${content.MANIFEST}`));
  manifestWatcher.onDidChange(builtSoon);
  manifestWatcher.onDidCreate(builtSoon);

  // Changes are made and recorded in the shared undo history (undoHub).
  const steps = undoHub.stepsFor(root);
  const ops = steps.ops;
  /** Make a change and record it as an undo step (see run). @param {string} what @param {() => Promise<import("./undo").Step>} make */
  const record = (what, make) => run(what, async () => undoHub.push(await make()));
  // Undo shows in this browser too: relist whenever the shared history
  // changes.
  const unsubscribe = undoHub.subscribe(() => {
    if (ready) changedSoon();
  });
  // Before anything is undone, write what's waiting here (`flush` →
  // `flushed`), so the undo doesn't race it.
  /** @type {(() => void)[]} */
  let flushWaiters = [];
  const removeFlusher = undoHub.addFlusher(
    () =>
      new Promise((resolve) => {
        if (!ready) return resolve();
        flushWaiters.push(resolve);
        post({ type: "flush" });
        setTimeout(resolve, 500); // a busy or broken view mustn't block undo
      }),
  );
  /** Run a file operation; failures are shown in the browser and logged. Always relists. */
  const run = async (/** @type {string} */ what, /** @type {() => Promise<any>} */ op) => {
    try {
      return await op();
    } catch (err) {
      const text = `${what}: ${/** @type {Error} */ (err).message}`;
      log.appendLine(`content browser: ${text}`);
      post({ type: "op_error", message: text });
      return undefined;
    } finally {
      sendListing();
      changed.fire(undefined);
    }
  };

  /** Copy things in (`copy` does it, returning the new top-level paths), as one undo step. */
  const copyIn = async (/** @type {() => Promise<string[]>} */ copy) => {
    await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Notification, title: "okami: copying into content…" },
      () =>
        record("Couldn't copy in", async () => {
          const created = await copy();
          post({ type: "imported", paths: created });
          return steps.created(created);
        }),
    );
  };
  /** Copy `sources` (absolute paths) into `target`. */
  const importPaths = async (/** @type {string} */ target, /** @type {string[]} */ sources) => {
    if (sources.length) await copyIn(() => ops.importPaths(target, sources));
  };
  if (main) importers.set(key, importPaths);

  // The Properties view follows this browser while it's the active tab:
  // it shows the browser's inspector, and its edits come back here.
  /** @type {import("./propertiesView").Source} */
  const source = {
    // Names this browser in the Properties view's undo history, so an
    // undo reaches it even when another tab is followed.
    key: main ? key : `scenes:${key}`,
    state: null,
    handle: (message) => {
      switch (message.type) {
        case "inspect_change":
          post(message);
          return;
        case "read":
          properties.send(content.readAsset(root, out, message.path));
          return;
        case "open":
          openAsset(dir, rel, message.path, message.column).catch((err) => log.appendLine(`open ${message.path}: ${err}`));
          return;
        case "describe":
          sendSchema(true);
          return;
      }
    },
  };
  properties.track(source);
  if (main) properties.follow(source);
  disposables.push(
    view.onDidChangeVisibility(() => {
      if (!view.visible) return;
      properties.follow(source);
      // Built while hidden, or by something the watcher missed.
      if (ready) drawIfStale();
    }),
  );

  const dispose = () => {
    properties.forget(source);
    if (main) {
      importers.delete(key);
      posters.delete(key);
    }
    unsubscribe();
    removeFlusher();
    flushWaiters.forEach((resolve) => resolve());
    clearTimeout(timer);
    watcher.dispose();
    thumbnailWatcher.dispose();
    clearTimeout(builtTimer);
    manifestWatcher.dispose();
    disposables.forEach((d) => d.dispose());
  };
  /** Write what's pending (before switching folders). */
  const flush = () =>
    new Promise((resolve) => {
      if (!ready) return resolve(undefined);
      flushWaiters.push(() => resolve(undefined));
      post({ type: "flush" });
      setTimeout(() => resolve(undefined), 500);
    });
  panel.attached = { key, flush, dispose };

  disposables.push(view.webview.onDidReceiveMessage(async (message) => {
    switch (message && message.type) {
      case "asset_drag":
        // A tile dragged out: to the scene editors and Properties (assetDrag.js).
        assetDrag.relay(message);
        return;
      case "ready":
        ready = true;
        if (main) posters.set(key, post);
        // Carried by drags out of it (media/main.js), so an asset field
        // can tell another project's file apart.
        post({ type: "drag_root", root: key });
        sendListing();
        sendThumbnails();
        drawIfStale();
        if (folder || select || inside) post({ type: "navigate", folder, select, inside });
        sendSchema();
        return;
      case "flushed":
        flushWaiters.forEach((resolve) => resolve());
        flushWaiters = [];
        return;
      case "undo":
        await undoHub.undo();
        return;
      case "redo":
        await undoHub.redo();
        return;
      case "error":
        log.appendLine(`content browser: ${message.message}`);
        require("./notify").errors().error("content browser", `the content browser: ${message.message}`);
        return;
      case "inspect":
        // The settings of what's selected, for the Properties view.
        properties.update(source, { ...message, source: key });
        return;
      case "picked":
        // A tile (or the background) was clicked: the Properties view
        // follows this browser, but isn't opened (only *Properties…* does).
        properties.follow(source);
        return;
      case "show_properties":
        // *Properties…* in a tile's or the background's menu: open the view
        // on this browser's selection (without taking focus).
        properties.follow(source);
        properties.reveal();
        return;
      case "read":
        post(content.readAsset(root, out, message.path));
        return;
      // Changes, each one undo step in the shared history.
      case "settings": {
        const text = (/** @type {unknown} */ t) => (typeof t === "string" ? t : null);
        await record("Couldn't save", () => steps.settings(message.path, text(message.before), text(message.after)));
        return;
      }
      case "trash":
        await record("Couldn't delete", () => steps.trash(message.paths));
        return;
      case "rename":
        await record("Couldn't rename", () => steps.rename(message.pairs));
        return;
      case "import": {
        // Dropped onto the browser (media/main.js): paths from VS Code's
        // Explorer, or files the page read from the OS.
        const target = typeof message.target === "string" ? message.target : "";
        if (Array.isArray(message.uris)) {
          const sources = message.uris
            .map((/** @type {string} */ u) => vscode.Uri.parse(u))
            .filter((/** @type {vscode.Uri} */ u) => u.scheme === "file")
            .map((/** @type {vscode.Uri} */ u) => u.fsPath);
          await importPaths(target, sources);
          return;
        }
        await copyIn(() => ops.importFiles(target, message.files));
        return;
      }
      case "import_dialog": {
        // The Import… button: VS Code's own picker. Windows and Linux
        // pickers can't take files and folders at once, so the browser asks
        // for one or the other.
        const target = typeof message.target === "string" ? message.target : "";
        const folders = message.folders === true;
        const picked = await vscode.window.showOpenDialog({
          canSelectMany: true,
          canSelectFiles: !folders,
          canSelectFolders: folders,
          openLabel: "Copy into content",
          title: `Copy ${folders ? "folders" : "files"} into ${target ? `${rel}/${target}` : rel}`,
        });
        if (picked) await importPaths(target, picked.map((u) => u.fsPath));
        return;
      }
      case "create_folder":
        await record("Couldn't make the folder", () => steps.newFolder(message.path));
        return;
      case "open": {
        const file = content.resolveInside(root, message.path);
        if (file) await vscode.commands.executeCommand("vscode.open", vscode.Uri.file(file), vscode.ViewColumn.Beside);
        return;
      }
      case "reveal": {
        const file = content.resolveInside(root, message.path);
        if (!file) return;
        // The Explorer view if the file is in the workspace, else the OS's.
        const inWorkspace = vscode.workspace.getWorkspaceFolder(vscode.Uri.file(file));
        await vscode.commands.executeCommand(inWorkspace ? "revealInExplorer" : "revealFileInOS", vscode.Uri.file(file));
        return;
      }
      case "open_part": {
        // Open the scene (its editor), then its tab on the part.
        const file = content.resolveInside(root, message.file);
        if (!file || typeof message.name !== "string") return;
        if (!sceneParts.ask(file, message.kind, message.name)) return;
        await vscode.commands.executeCommand("vscode.open", vscode.Uri.file(file));
        await sceneParts.focus(message.kind);
        return;
      }
      case "inspect_material":
        await vscode.commands.executeCommand("okami.inspectMaterial", { project: { path: dir }, content: rel, file: message.path });
        return;
      case "build":
        await vscode.commands.executeCommand("okami.buildContent", { project: { path: dir }, content: rel });
        return;
      case "describe":
        sendSchema(true);
        return;
    }
  }));
  view.webview.html = webviewHtml(view.webview, media, panel.app);
}

/**
 * Open an asset of project `dir`'s content folder `rel`, from Properties
 * (its open buttons), as double-clicking its tile does: a file in its
 * editor (a scene: the scene editor), a generator's output
 * (`file#gen.out`) in the inspector, showing it. In a tab of its own (not a preview one,
 * which would close the scene Properties shows if that's its column's preview tab).
 * @param {string} dir @param {string} rel @param {unknown} asset
 * @param {vscode.ViewColumn | undefined} column where, if it isn't open yet
 */
async function openAsset(dir, rel, asset, column) {
  if (typeof asset !== "string") return;
  const [name, output] = asset.split("#");
  const file = content.resolveInside(path.join(dir, ...rel.split("/")), name);
  if (!file) return;
  if (output) await vscode.commands.executeCommand("okami.inspectMaterial", { project: { path: dir }, content: rel, file: asset, column });
  else await vscode.commands.executeCommand("vscode.open", vscode.Uri.file(file), { viewColumn: column, preview: false });
}

/**
 * Send `message` to the open (loaded) browser of a project's content
 * folder `rel`; false if there isn't one. The Projects view's folder menu
 * does its work there when it can, so it's undoable.
 * @param {string} dir @param {string} rel @param {any} message
 */
function tellBrowser(dir, rel, message) {
  const post = posters.get(projects.pathKey(path.join(dir, ...rel.split("/"))));
  if (!post) return false;
  post(message);
  return true;
}

/**
 * Copy `sources` (absolute paths) into folder `target` of a project's
 * content folder `rel`: dropped onto it in the Projects view. Through its
 * browser when that's open (it shows the copy at once), else directly;
 * undoable either way (the shared history).
 * @param {string} dir the project @param {string} rel @param {string[]} sources
 * @param {vscode.OutputChannel} log
 */
async function importInto(dir, rel, sources, log, target = "") {
  const root = path.join(dir, ...rel.split("/"));
  const viaPanel = importers.get(projects.pathKey(root));
  if (viaPanel) return viaPanel(target, sources);
  try {
    const steps = undoHub.stepsFor(root);
    const created = await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Notification, title: "okami: copying into content…" },
      () => steps.ops.importPaths(target, sources),
    );
    undoHub.push(steps.created(created));
    changed.fire(undefined);
    vscode.window.showInformationMessage(`okami: copied ${created.join(", ")} into ${rel}${target ? `/${target}` : ""}.`);
  } catch (err) {
    log.appendLine(`content: couldn't copy into ${rel}: ${/** @type {Error} */ (err).message}`);
    vscode.window.showErrorMessage(`okami: couldn't copy into ${rel}: ${/** @type {Error} */ (err).message}`);
  }
}

module.exports = { register, showContent, importInto, openAsset, tellBrowser, onDidChangeFiles: changed.event };
