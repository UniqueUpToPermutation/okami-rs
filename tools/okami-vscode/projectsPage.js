// @ts-check
// okami projects in VS Code: the projects page (a webview), the Projects
// sidebar view, and the commands behind them (new, open, run).
//
// One project per window: the window's project is its first folder that
// is an okami project (or okami itself, the engine's own repository, as one
// project). Opening another project opens it in this window. A project
// builds against its `.okami` git submodule; the view shows it as the
// project's engine, or offers to fetch it when it isn't checked out.
"use strict";

const vscode = require("vscode");
const { isScene } = require("./sceneFiles");
const crypto = require("crypto");
const fs = require("fs");
const path = require("path");
const projects = require("./projects");
const content = require("./content");
const projectSettings = require("./projectSettings");
const undoHub = require("./undoHub");

const RECENTS = "okami.recentProjects";
/** Items dragged within the Projects view. */
const DRAG = "application/vnd.code.tree.okami.projects";

/** @type {vscode.WebviewPanel | null} */
let page = null;
/** The Projects view. @type {vscode.TreeView<any>} */
let view;
/** @type {vscode.ExtensionContext} */
let context;
/** @type {vscode.OutputChannel} */
let log;
let busy = false;
const changed = new vscode.EventEmitter();

/** @param {vscode.ExtensionContext} ctx @param {vscode.OutputChannel} output */
function register(ctx, output) {
  context = ctx;
  log = output;
  rememberOpenProject();
  const tree = new ProjectTree();
  ctx.subscriptions.push(
    (view = vscode.window.createTreeView("okami.projects", {
      treeDataProvider: tree,
      canSelectMany: true,
      // Drag files and folders of a content folder to another place in it to
      // move them (into another content folder: copied, as that one may be
      // another repository's). Drop files or folders from the Explorer or the
      // OS on a content folder to copy them in. Unlike the content browser (a webview,
      // where VS Code opens dropped files unless Shift is held), a tree
      // takes drops directly.
      dragAndDropController: {
        dropMimeTypes: [DRAG, "text/uri-list"],
        dragMimeTypes: [DRAG],
        handleDrag(source, dataTransfer) {
          const items = source.filter(isInContent);
          if (items.length) dataTransfer.set(DRAG, new vscode.DataTransferItem(items));
        },
        async handleDrop(target, dataTransfer) {
          if (!target || !["contentFolder", "contentSubfolder", "contentFile"].includes(target.contextValue)) {
            vscode.window.showInformationMessage("okami: drop onto a content folder (or a folder in one) to put things into it.");
            return;
          }
          // Dragged from this view. (VS Code adds the files' URIs to such a
          // drag too, so this comes first.)
          const dragged = dataTransfer.get(DRAG);
          if (dragged) {
            await dropItems(/** @type {any[]} */ (dragged.value), target);
            return;
          }
          const item = dataTransfer.get("text/uri-list");
          const text = item ? await item.asString() : "";
          const sources = text
            .split(/\r?\n/)
            .map((line) => line.trim())
            .filter((line) => line && !line.startsWith("#"))
            .map((line) => vscode.Uri.parse(line))
            .filter((uri) => uri.scheme === "file")
            .map((uri) => uri.fsPath);
          if (sources.length) {
            await contentPanel().importInto(target.project.path, target.content, sources, log, target.folder || "");
            refresh();
          }
        },
      },
    })),
    vscode.commands.registerCommand("okami.showProjects", () => showPage()),
    vscode.commands.registerCommand("okami.newProject", () => newProjectWizard()),
    vscode.commands.registerCommand("okami.openProject", (item) => openProject(item && item.project && item.project.path)),
    vscode.commands.registerCommand("okami.fetchOkami", (item) => fetchOkami(item && item.project && item.project.path)),
    vscode.commands.registerCommand("okami.runProject", (item) => runProject(item && item.project.path)),
    vscode.commands.registerCommand("okami.buildContent", (item) => buildContent(item && item.project.path, item && item.content)),
    // Clicking a content folder in the Projects view (not in the palette).
    vscode.commands.registerCommand("okami.openContent", (item) => {
      if (item) contentPanel().showContent(ctx, item.project.path, log, item.content, item.folder || "", item.file);
    }),
    // Clicking a file there opens it (a scene in the scene editor, a
    // library or function in the inspector), as double-clicking its tile
    // does; the content browser is pointed at it, not brought forward.
    vscode.commands.registerCommand("okami.openContentFile", async (item) => {
      if (!item || !item.file) return;
      // (A scene's editor points the browser itself, inside the scene.)
      if (!isScene(item.file)) {
        await contentPanel().showContent(ctx, item.project.path, log, item.content, item.folder || "", item.file, { show: false });
      }
      await contentPanel().openAsset(item.project.path, item.content, item.file, undefined);
    }),
    vscode.commands.registerCommand("okami.showInContent", (item) => vscode.commands.executeCommand("okami.openContent", item)),
    vscode.commands.registerCommand("okami.contentNewFolder", (item) => newContentFolder(item)),
    vscode.commands.registerCommand("okami.contentRename", (item) => renameContentFolder(item)),
    vscode.commands.registerCommand("okami.contentDelete", (item, items) => deleteContentItems(item, items)),
    contentPanel().onDidChangeFiles(() => refresh()),
    vscode.workspace.onDidChangeWorkspaceFolders(() => {
      rememberOpenProject();
      refresh();
    }),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration("okami.projectsFolder")) refresh();
    }),
    changed.event(() => tree.refresh()),
    projectSettings.onPages(() => refresh()),
    // Content folders and the folders in them come and go: keep the tree
    // current (a little after the last change: they come in bursts). Only
    // sees the workspace's folders; the browsers' own changes are
    // reported by contentPanel.onDidChangeFiles. `.okami` too: a fetch
    // finishing turns the warning into the engine.
    (() => {
      /** @type {NodeJS.Timeout | undefined} */
      let timer;
      const later = () => {
        clearTimeout(timer);
        timer = setTimeout(() => refresh(), 200);
      };
      const watchers = ["**/content", "**/content/**", ".okami/crates/okami-engine/Cargo.toml", ".gitmodules"].map((glob) => {
        const watcher = vscode.workspace.createFileSystemWatcher(glob, false, true, false);
        watcher.onDidCreate(later);
        watcher.onDidDelete(later);
        return watcher;
      });
      // Which settings a project has goes by its modules.
      const config = vscode.workspace.createFileSystemWatcher("**/config/engine.toml");
      config.onDidChange(later);
      // Or its modules' files and profiles (folders of them too).
      const configs = ["**/config/*.toml", "**/config/profiles", "**/config/profiles/**"].map((glob) => vscode.workspace.createFileSystemWatcher(glob, false, true, false));
      for (const watcher of configs) {
        watcher.onDidCreate(later);
        watcher.onDidDelete(later);
      }
      watchers.push(config, ...configs);
      return { dispose: () => watchers.forEach((w) => w.dispose()) };
    })(),
  );
}

function settings() {
  const c = vscode.workspace.getConfiguration("okami");
  return { folder: projects.resolveFolder(c.get("projectsFolder", "")), source: c.get("sourceFolder", "") };
}

function recents() {
  return context.globalState.get(RECENTS, []);
}

async function remember(dir) {
  const key = projects.pathKey(dir);
  const list = [path.resolve(dir), ...recents().filter((p) => projects.pathKey(p) !== key)].slice(0, 30);
  await context.globalState.update(RECENTS, list);
}

async function forget(dir) {
  const key = projects.pathKey(dir);
  await context.globalState.update(RECENTS, recents().filter((p) => projects.pathKey(p) !== key));
  refresh();
}

/**
 * This window's project: its first folder that is an okami project, or
 * okami's own repository (`engine: true`: its content folders are the
 * engine's and the example projects'). Null if there is none.
 * @returns {{ path: string, name: string, modules: string[], okami: string, engine: boolean } | null}
 */
function currentProject() {
  for (const f of vscode.workspace.workspaceFolders || []) {
    const dir = f.uri.fsPath;
    if (projects.isOkamiSource(dir)) return { ...projects.describe(dir), path: path.resolve(dir), engine: true };
    if (projects.isProject(dir)) return { ...projects.describe(dir), path: path.resolve(dir), engine: false };
  }
  return null;
}

/** Whether `dir` is this window's project. @param {string} dir */
function isCurrent(dir) {
  const current = currentProject();
  return Boolean(current && projects.pathKey(current.path) === projects.pathKey(path.resolve(dir)));
}

/** The window's project joins the recents. */
function rememberOpenProject() {
  const current = currentProject();
  if (current && !current.engine) remember(current.path);
}

function allProjects() {
  const recent = new Set(recents().map((p) => projects.pathKey(p)));
  return projects.listProjects(settings().folder, recents()).map((p) => ({
    ...p,
    path: path.resolve(p.path),
    recent: recent.has(projects.pathKey(p.path)),
    current: isCurrent(p.path),
  }));
}

/**
 * An okami source folder to run okami's project tool from (it creates
 * projects): this window's project's okami (its `.okami`, or okami itself),
 * else the `okami.sourceFolder` setting, else ask (and save the answer).
 */
async function okamiSource({ ask = true } = {}) {
  const current = currentProject();
  const own = current && projects.okamiSourceOf(current.path);
  if (own) return own;
  const configured = settings().source;
  if (configured && projects.isOkamiSource(configured)) return configured;
  if (!ask) return null;
  const pick = await vscode.window.showOpenDialog({
    canSelectFolders: true,
    canSelectFiles: false,
    openLabel: "Use this okami source folder",
    title: "Where is an okami source folder (a checkout with crates/okami-engine) to create the project with?",
  });
  if (!pick || !pick.length) return null;
  const dir = pick[0].fsPath;
  if (!projects.isOkamiSource(dir)) {
    vscode.window.showErrorMessage(`${dir} isn't an okami source folder (no crates/okami-engine).`);
    return null;
  }
  await vscode.workspace.getConfiguration("okami").update("sourceFolder", dir, vscode.ConfigurationTarget.Global);
  return dir;
}

/** Create a project; returns its folder, or null (errors are shown). */
async function create(name, location) {
  if (!name) return null;
  const source = await okamiSource();
  if (!source) return null;
  busy = true;
  refresh();
  try {
    return await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Notification, title: `Creating okami project "${name}"…` },
      async (progress) => {
        log.appendLine(`creating ${name} in ${location} (okami's tool from ${source}; its okami from ${projects.OKAMI_REPOSITORY})`);
        progress.report({ message: "cloning okami into it; the first time, this compiles the project tool" });
        const dir = await projects.createProject({ source, dir: location, name, onOutput: (t) => log.append(t) });
        await remember(dir);
        log.appendLine(`created ${dir}`);
        return dir;
      },
    );
  } catch (err) {
    log.appendLine(`couldn't create the project: ${err.message}`);
    vscode.window.showErrorMessage(`okami: couldn't create the project: ${err.message}`);
    return null;
  } finally {
    busy = false;
    refresh();
  }
}

async function afterCreate(dir) {
  const choice = await vscode.window.showInformationMessage(`Created the okami project in ${dir}.`, "Open");
  if (choice) openProject(dir);
}

/** Command-palette flow: name → location → create. */
async function newProjectWizard() {
  const name = await vscode.window.showInputBox({
    title: "New okami project",
    prompt: "Project name",
    value: "My Show",
    validateInput: (v) => (!v.trim() ? "A name, please" : /["\\\n]/.test(v) ? "No quotes or backslashes" : null),
  });
  if (!name) return;
  const location = await vscode.window.showInputBox({
    title: "New okami project",
    prompt: "Folder to create (must not exist yet, or be empty)",
    value: path.join(settings().folder, projects.slug(name)),
  });
  if (!location) return;
  const dir = await create(name.trim(), location.trim());
  if (dir) afterCreate(dir);
}

/**
 * Open a project in this window (VS Code asks to save what's unsaved
 * first); revealed if it's already this window's. Without `dir`, pick one:
 * the projects folder's and the recent ones, or another folder.
 * @param {string} [dir]
 */
async function openProject(dir) {
  if (!dir) {
    const browse = { label: "$(folder-opened) Open Folder…", description: "", path: "" };
    const pick = await vscode.window.showQuickPick(
      [
        ...allProjects()
          .filter((p) => p.exists && !p.current)
          .map((p) => ({ label: p.name, description: p.path, path: p.path })),
        browse,
      ],
      { placeHolder: "Open which okami project in this window?" },
    );
    if (!pick) return;
    if (pick === browse) {
      const chosen = await vscode.window.showOpenDialog({ canSelectFolders: true, canSelectFiles: false, openLabel: "Open okami project" });
      if (!chosen || !chosen.length) return;
      dir = chosen[0].fsPath;
      if (!projects.isProject(dir) && !projects.isOkamiSource(dir)) {
        vscode.window.showWarningMessage(`${dir} isn't an okami project (no ${projects.MANIFEST}).`);
        return;
      }
    } else {
      dir = pick.path;
    }
  }
  if (isCurrent(dir)) {
    await vscode.commands.executeCommand("revealInExplorer", vscode.Uri.file(path.join(dir, projects.MANIFEST)));
    return;
  }
  if (projects.isProject(dir)) await remember(dir);
  await vscode.commands.executeCommand("vscode.openFolder", vscode.Uri.file(dir), { forceNewWindow: false });
}

/**
 * Fetch a project's okami (default this window's), in a terminal: check
 * out its submodule, or add one (from GitHub's okami) if it has none. An
 * old project's `.okami` link to a checkout is removed first (the
 * checkout stays). Sets the git settings that keep the submodule in step.
 * @param {string} [dir]
 */
async function fetchOkami(dir) {
  const current = currentProject();
  dir = dir || (current && !current.engine ? current.path : undefined);
  if (!dir) {
    vscode.window.showInformationMessage("okami: open an okami project first.");
    return;
  }
  const link = path.join(dir, projects.OKAMI_FOLDER);
  if (projects.isLink(link)) {
    try {
      // A link (a junction on Windows): unlinking removes the link, never
      // what it points at.
      fs.unlinkSync(link);
      log.appendLine(`removed the old .okami link in ${dir}`);
    } catch (err) {
      vscode.window.showErrorMessage(`okami: couldn't remove the old .okami link: ${/** @type {Error} */ (err).message}`);
      return;
    }
  }
  const state = projects.okamiState(dir);
  if (state === "ready") {
    refresh();
    return;
  }
  inTerminal(
    dir,
    " (okami)",
    ...(fs.existsSync(path.join(dir, ".git")) ? [] : ["git init --initial-branch=main"]),
    projects.fetchOkamiCommand(state),
    "git config submodule.recurse true",
    "git config push.recurseSubmodules on-demand",
  );
}

/** `dir`, or this window's project (`verb`: "Run"). */
function projectOrCurrent(dir, verb) {
  if (dir) return dir;
  const current = currentProject();
  if (current) return current.path;
  vscode.window.showInformationMessage(`okami: open an okami project to ${verb.toLowerCase()} it.`);
  return undefined;
}

/**
 * Run `commands` in a new terminal in `dir`, one after another (each a
 * line of its own: the shell runs the next when the last is done, in
 * every shell VS Code opens).
 * @param {string} dir @param {string} what @param {...string} commands
 */
function inTerminal(dir, what, ...commands) {
  const terminal = vscode.window.createTerminal({ name: `okami: ${projects.describe(dir).name}${what}`, cwd: dir });
  terminal.show();
  for (const command of commands) terminal.sendText(command);
}

async function runProject(dir) {
  dir = projectOrCurrent(dir, "Run");
  if (dir) inTerminal(dir, "", "cargo run -p app");
}

/**
 * Compile one of the project's content folders (`rel`; default its own
 * content/) into target/<rel> (only what changed). Needs its okami checked
 * out; offers to fetch it if it isn't.
 * @param {string} [dir] @param {string} [rel]
 */
async function buildContent(dir, rel = projects.CONTENT_DIR) {
  dir = projectOrCurrent(dir, "Build content of");
  if (!dir) return;
  if (!projects.okamiSourceOf(dir)) {
    const fetch = "Fetch okami";
    const pick = await vscode.window.showWarningMessage(
      `${projects.describe(dir).name}'s okami (its .okami submodule) isn't checked out, so its content can't be built yet.`,
      fetch,
    );
    if (pick === fetch) await fetchOkami(dir);
    return;
  }
  const what = rel === projects.CONTENT_DIR ? " (content)" : ` (${rel})`;
  // The content browser draws its thumbnails once it's built.
  inTerminal(dir, what, projects.buildContentCommand(rel, dir));
}

// ---- the page -----------------------------------------------------------------------

async function refresh() {
  changed.fire(undefined);
  if (!page) return;
  page.webview.postMessage({
    type: "state",
    projects: allProjects(),
    projectsFolder: settings().folder,
    source: await okamiSource({ ask: false }),
    busy,
  });
}

function showPage() {
  if (page) {
    page.reveal();
    return;
  }
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  page = vscode.window.createWebviewPanel("okami.projects", "okami projects", vscode.ViewColumn.Active, {
    enableScripts: true,
    localResourceRoots: [media],
  });
  page.iconPath = vscode.Uri.joinPath(media, "icon.svg");
  page.onDidDispose(() => (page = null));
  page.webview.onDidReceiveMessage(async (m) => {
    switch (m.type) {
      case "ready":
      case "refresh":
        return refresh();
      case "create": {
        const dir = await create(m.name, m.location);
        if (dir) afterCreate(dir);
        return;
      }
      case "browse": {
        const pick = await vscode.window.showOpenDialog({
          canSelectFolders: true,
          canSelectFiles: false,
          openLabel: "Create the project in here",
          defaultUri: vscode.Uri.file(fs.existsSync(settings().folder) ? settings().folder : require("os").homedir()),
        });
        if (pick && pick.length && page) {
          const name = m.location ? path.basename(m.location) : "new-project";
          page.webview.postMessage({ type: "location", location: path.join(pick[0].fsPath, name) });
        }
        return;
      }
      case "changeFolder": {
        const pick = await vscode.window.showOpenDialog({ canSelectFolders: true, canSelectFiles: false, openLabel: "Keep projects here" });
        if (pick && pick.length) {
          await vscode.workspace.getConfiguration("okami").update("projectsFolder", pick[0].fsPath, vscode.ConfigurationTarget.Global);
        }
        return refresh();
      }
      case "addExisting": {
        const pick = await vscode.window.showOpenDialog({ canSelectFolders: true, canSelectFiles: false, openLabel: "List okami project" });
        if (pick && pick.length) {
          if (projects.isProject(pick[0].fsPath)) await remember(pick[0].fsPath);
          else vscode.window.showWarningMessage(`${pick[0].fsPath} isn't an okami project (no ${projects.MANIFEST}).`);
        }
        return refresh();
      }
      case "open":
        return openProject(m.path);
      case "fetchOkami":
        return fetchOkami(m.path);
      case "run":
        return runProject(m.path);
      case "buildContent":
        return buildContent(m.path);
      case "reveal":
        return vscode.commands.executeCommand("revealFileInOS", vscode.Uri.file(path.join(m.path, projects.MANIFEST)));
      case "forget":
        return forget(m.path);
    }
  });
  page.webview.html = html(page.webview, media);
}

/** @param {vscode.Webview} webview @param {vscode.Uri} media */
function html(webview, media) {
  const nonce = crypto.randomBytes(16).toString("base64");
  const script = webview.asWebviewUri(vscode.Uri.joinPath(media, "projects.js"));
  const csp = `default-src 'none'; script-src 'nonce-${nonce}'; style-src 'unsafe-inline'; img-src ${webview.cspSource}`;
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
  body { font-family: var(--vscode-font-family); color: var(--vscode-foreground); padding: 16px 28px; max-width: 900px; }
  h1 { font-weight: 400; font-size: 1.9em; margin: 0.4em 0 0.2em; }
  h2 { font-weight: 500; font-size: 1.15em; margin: 1.6em 0 0.6em; }
  .muted, .path, .modules, #source { color: var(--vscode-descriptionForeground); }
  form { display: grid; grid-template-columns: 7em 1fr auto; gap: 8px 10px; align-items: center;
         padding: 14px; border: 1px solid var(--vscode-widget-border, transparent);
         background: var(--vscode-editorWidget-background); border-radius: 6px; }
  input { font: inherit; padding: 5px 7px; color: var(--vscode-input-foreground); background: var(--vscode-input-background);
          border: 1px solid var(--vscode-input-border, transparent); border-radius: 3px; }
  input:focus { outline: 1px solid var(--vscode-focusBorder); }
  button { font: inherit; padding: 4px 12px; border: none; border-radius: 3px; cursor: pointer; }
  button.primary, #create { color: var(--vscode-button-foreground); background: var(--vscode-button-background); }
  button.primary:hover, #create:hover { background: var(--vscode-button-hoverBackground); }
  button.secondary { color: var(--vscode-button-secondaryForeground); background: var(--vscode-button-secondaryBackground); }
  button.secondary:hover { background: var(--vscode-button-secondaryHoverBackground); }
  button.link { background: none; color: var(--vscode-textLink-foreground); padding: 0 4px; }
  button[disabled] { opacity: 0.5; cursor: default; }
  .row { grid-column: 2 / 4; display: flex; gap: 12px; align-items: center; }
  .warning { color: var(--vscode-errorForeground); }
  .project { padding: 12px 14px; margin-bottom: 8px; border-radius: 6px;
             border: 1px solid var(--vscode-widget-border, var(--vscode-editorWidget-background));
             background: var(--vscode-editorWidget-background); }
  .project.current { border-color: var(--vscode-focusBorder); }
  .project.missing { opacity: 0.6; }
  .title { font-size: 1.1em; font-weight: 600; display: flex; gap: 8px; align-items: center; }
  .badge { font-size: 0.75em; font-weight: 400; padding: 1px 6px; border-radius: 8px;
           background: var(--vscode-badge-background); color: var(--vscode-badge-foreground); }
  .path { font-family: var(--vscode-editor-font-family); font-size: 0.9em; margin: 2px 0; word-break: break-all; }
  .actions { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 8px; }
  .heading { display: flex; justify-content: space-between; align-items: baseline; }
</style>
</head>
<body>
  <h1>okami projects</h1>
  <p class="muted">A project holds <code>config/</code> (which modules the engine creates),
     <code>content/</code> (textures, sounds) and <code>crates/</code> (its own code).</p>

  <h2>New project</h2>
  <form id="form">
    <label for="name">Name</label>
    <input id="name" placeholder="My Show" autofocus>
    <span></span>
    <label for="location">Folder</label>
    <input id="location">
    <button type="button" id="browse" class="secondary">Browse…</button>
    <div class="row">
      <button type="submit" id="create">Create project</button>
      <span id="busy" class="muted" style="display:none">creating…</span>
    </div>
    <div class="row"><span id="source"></span></div>
  </form>

  <div class="heading">
    <h2>Projects</h2>
    <span>
      <button class="link" id="add">Add existing…</button>
      <button class="link" id="refresh">Refresh</button>
    </span>
  </div>
  <p class="muted">In <span id="folder"></span> <button class="link" id="changeFolder">change…</button>, and recently opened.</p>
  <div id="projects"></div>
  <script nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}

// ---- the sidebar view ----------------------------------------------------------------

class ProjectTree {
  constructor() {
    this.emitter = new vscode.EventEmitter();
    this.onDidChangeTreeData = this.emitter.event;
  }

  refresh() {
    this.emitter.fire(undefined);
  }

  getTreeItem(item) {
    return item;
  }

  /** @param {any} [parent] */
  getChildren(parent) {
    if (parent && parent.content !== undefined) {
      // In a content folder (or a folder in it): its folders, then its
      // files. Click a folder to browse it, a file to open it.
      const dir = itemDir(parent);
      const folders = content.subfolders(dir).map((name) => {
        const folder = parent.folder ? `${parent.folder}/${name}` : name;
        const item = new vscode.TreeItem(name, collapsibleIf(path.join(dir, name)));
        item.iconPath = vscode.ThemeIcon.Folder;
        item.resourceUri = vscode.Uri.file(path.join(dir, name));
        item.tooltip = `${parent.content}/${folder}\nClick to browse it; drop files here to copy them in, or drag things here to move them.`;
        item.contextValue = "contentSubfolder";
        item.id = `${parent.project.path}::${parent.content}::${folder}`;
        const arg = { project: parent.project, content: parent.content, folder };
        item.command = { command: "okami.openContent", title: "Browse Content", arguments: [arg] };
        return Object.assign(item, arg);
      });
      const files = content.contentFiles(dir).map((name) => {
        const file = parent.folder ? `${parent.folder}/${name}` : name;
        // Shown without its extensions (its icon tells the kind).
        const item = new vscode.TreeItem(content.displayName(name), vscode.TreeItemCollapsibleState.None);
        // The file icon theme's icon for it (png, ttf, ...).
        item.iconPath = vscode.ThemeIcon.File;
        item.resourceUri = vscode.Uri.file(path.join(dir, name));
        item.tooltip = `${parent.content}/${file}\nClick to open it.`;
        item.contextValue = "contentFile";
        item.id = `${parent.project.path}::${parent.content}::${file}`;
        // `folder` is where it is: drops on a file go next to it.
        const arg = { project: parent.project, content: parent.content, folder: parent.folder, file };
        item.command = { command: "okami.openContentFile", title: "Open", arguments: [arg] };
        // Generators, functions, scenes and prefabs: their own icons.
        const icon = content.fileIcon(name);
        if (icon) {
          item.iconPath = vscode.Uri.joinPath(context.extensionUri, "media", "icons", `${icon}.svg`);
        }
        return Object.assign(item, arg);
      });
      return [...folders, ...files];
    }
    if (parent && parent.profilesOf) return profileItems(parent.project, parent.profilesOf);
    if (parent && parent.settings) return parent.kind ? [profilesItem(parent.project, parent.kind)] : [];
    if (parent) {
      // A project's settings (in Properties: its own, then those of the
      // modules it has, their profiles in them), then its
      // content folders: click to browse, inline Build and New Folder;
      // their folders below (collapsed to start with).
      /** @type {vscode.TreeItem[]} */
      const settings = [];
      if (!parent.project.engine) {
        for (const page of projectSettings.pagesOf(parent.project.path)) {
          const state = page.kind === null ? vscode.TreeItemCollapsibleState.None : vscode.TreeItemCollapsibleState.Collapsed;
          const item = new vscode.TreeItem(page.title, state);
          item.iconPath = new vscode.ThemeIcon(page.icon);
          item.tooltip = `${parent.project.path}/${page.file}\n${page.about}, in Properties.`;
          item.contextValue = "projectSettings";
          item.id = `${parent.project.path}::settings::${page.file}`;
          const arg = { project: parent.project, settings: page.file, kind: page.kind };
          item.command = { command: "okami.projectSettings", title: page.title, arguments: [arg] };
          settings.push(Object.assign(item, arg));
        }
      }
      const folders = projects.contentFolders(parent.project.path).map((rel) => {
        const item = new vscode.TreeItem(rel, collapsibleIf(path.join(parent.project.path, ...rel.split("/"))));
        item.iconPath = new vscode.ThemeIcon("file-media");
        item.tooltip = `${parent.project.path}/${rel}\nClick to browse it; drop files here to copy them in. Build compiles it into target/${rel}.`;
        item.contextValue = "contentFolder";
        item.id = `${parent.project.path}::${rel}`;
        const arg = { project: parent.project, content: rel, folder: "" };
        item.command = { command: "okami.openContent", title: "Browse Content", arguments: [arg] };
        return Object.assign(item, arg);
      });
      return [...settings, ...folders, ...(parent.project.engine ? [] : [okamiItem(parent.project)])];
    }
    return this.topLevel();
  }

  /**
   * This window's project, expanded: its settings' pages, its content
   * folders, and last the okami it builds against (its `.okami`
   * submodule). okami's own repository is one project: its content
   * folders, nothing else.
   */
  topLevel() {
    const current = currentProject();
    if (!current) return [];
    const item = new vscode.TreeItem(current.name, vscode.TreeItemCollapsibleState.Expanded);
    item.id = `project::${current.path}`;
    item.description = current.engine ? "engine" : current.modules.join(" · ");
    item.tooltip = `${current.path}\n${current.engine ? "okami itself: the engine's content and the example projects'." : `modules: ${current.modules.join(", ") || "none"}`}`;
    item.iconPath = new vscode.ThemeIcon(current.engine ? "library" : "folder-active");
    item.contextValue = current.engine ? "engine" : "project";
    return [Object.assign(item, { project: current })];
  }
}

/** The folder of a module's profiles, in its settings. @param {any} project @param {string} kind */
function profilesItem(project, kind) {
  const any = projects.profilesOf(project.path, kind).length > 0;
  const item = new vscode.TreeItem("Profiles", any ? vscode.TreeItemCollapsibleState.Expanded : vscode.TreeItemCollapsibleState.None);
  // (A new one when the first comes: VS Code keeps whether an item it knows is open.)
  item.id = `${project.path}::profiles::${kind}::${any}`;
  item.iconPath = vscode.ThemeIcon.Folder;
  item.tooltip = `${project.path}/${projects.profilesFolder(kind)}\nEach changes some of these settings. Right-click to add one.`;
  item.contextValue = "settingsProfiles";
  return Object.assign(item, { project, profilesOf: kind });
}

/** A module's profiles: click one for its page in Properties. @param {any} project @param {string} kind */
function profileItems(project, kind) {
  let engine = "";
  try {
    engine = fs.readFileSync(path.join(project.path, "config", "engine.toml"), "utf8");
  } catch {}
  const start = projects.startProfile(engine, kind);
  return projects.profilesOf(project.path, kind).map((name) => {
    const file = `${projects.profilesFolder(kind)}/${name}.toml`;
    const item = new vscode.TreeItem(name, vscode.TreeItemCollapsibleState.None);
    item.id = `${project.path}::settings::${file}`;
    item.iconPath = new vscode.ThemeIcon("settings");
    if (name === start) item.description = "used at start";
    item.tooltip = `${project.path}/${file}\nWhat it changes, in Properties.`;
    item.contextValue = "settingsProfile";
    const arg = { project, settings: file };
    item.command = { command: "okami.projectSettings", title: name, arguments: [arg] };
    return Object.assign(item, arg);
  });
}

/**
 * A project's okami, shown inside it: its `.okami` submodule (the
 * engine's content folders), or a warning to fetch it.
 * @param {any} owner the project
 */
function okamiItem(owner) {
  const source = projects.okamiSourceOf(owner.path);
  if (source) {
    const project = { ...projects.describe(source), path: path.resolve(source), engine: true };
    const engine = new vscode.TreeItem("okami", vscode.TreeItemCollapsibleState.Collapsed);
    engine.id = `engine::${project.path}`;
    engine.description = ".okami";
    engine.tooltip = `${project.path}\nThe project's okami (its .okami submodule): the engine's content (\`engine:\` functions) and the example projects'. Edit okami here; commit in .okami, then the project.`;
    engine.iconPath = new vscode.ThemeIcon("library");
    engine.contextValue = "engine";
    return Object.assign(engine, { project });
  }
  const state = projects.okamiState(owner.path);
  const warning = new vscode.TreeItem(state === "notCheckedOut" ? "okami isn't checked out" : "No okami submodule", vscode.TreeItemCollapsibleState.None);
  warning.id = `fetch::${owner.path}`;
  warning.description = "click to fetch";
  warning.tooltip = `The project builds against okami in its .okami git submodule. Click to run:\n${projects.fetchOkamiCommand(state)}`;
  warning.iconPath = new vscode.ThemeIcon("warning");
  warning.contextValue = "fetchOkami";
  warning.command = { command: "okami.fetchOkami", title: "Fetch okami", arguments: [{ project: owner }] };
  return Object.assign(warning, { project: owner });
}

/** Collapsed if `dir` has folders or content files in it, else a leaf. @param {string} dir */
function collapsibleIf(dir) {
  return content.subfolders(dir).length || content.contentFiles(dir).length
    ? vscode.TreeItemCollapsibleState.Collapsed
    : vscode.TreeItemCollapsibleState.None;
}

// ---- content folders in the Projects view: new, rename, delete -----------------------
//
// Done in the folder's content browser when it's open (it shows them at
// once), else here directly; undoable either way (the shared history). Items carry { project, content, folder,
// file? }: `content` is the content folder (relative to the project),
// `folder` the folder in it ("" for the content folder itself; a file's
// own folder for a file), `file` a file's path in the content folder.
// Moving (by dragging) and deleting take any number, one undo step for each
// content folder they're in.

/** The folder an item is, or (a file) is in. @param {any} item */
function itemDir(item) {
  return path.join(item.project.path, ...item.content.split("/"), ...(item.folder ? item.folder.split("/") : []));
}

/** A folder's or file's path in its content folder. @param {any} item */
function itemRel(item) {
  return item.file || item.folder;
}

/** Its absolute path. @param {any} item */
function itemPath(item) {
  return path.join(item.project.path, ...item.content.split("/"), ...itemRel(item).split("/"));
}

/** A content folder's absolute path. @param {any} item */
function itemRoot(item) {
  return path.join(item.project.path, ...item.content.split("/"));
}

/** Whether an item is a folder or file in a content folder (not the content folder itself). @param {any} item */
function isInContent(item) {
  return Boolean(item) && ["contentSubfolder", "contentFile"].includes(item.contextValue);
}

/** As content.js's functions take it. @param {any} item @returns {import("./content").Item} */
function contentItem(item) {
  return { rel: itemRel(item), file: Boolean(item.file) };
}

/** `items` by the content folder they're in. @param {any[]} items @returns {any[][]} */
function byRoot(items) {
  /** @type {Map<string, any[]>} */
  const roots = new Map();
  for (const item of items) {
    const key = projects.pathKey(itemRoot(item));
    roots.set(key, [...(roots.get(key) || []), item]);
  }
  return [...roots.values()];
}

/**
 * Items of this view dropped on `target`: moved there (what names them
 * changed to match: references.js), or copied if it's in
 * another content folder.
 * @param {any[]} items @param {any} target
 */
async function dropItems(items, target) {
  const folder = target.folder || "";
  for (const group of byRoot(items)) {
    const root = itemRoot(group[0]);
    const tops = content.topItems(group.map(contentItem));
    if (projects.pathKey(root) !== projects.pathKey(itemRoot(target))) {
      const sources = tops.map((item) => path.join(root, ...item.rel.split("/")));
      await contentPanel().importInto(target.project.path, target.content, sources, log, folder);
      continue;
    }
    await undoHub.flush();
    await direct(group[0], "move", async (steps) => {
      const pairs = content.movePairs(root, tops, folder);
      const moved = tops.filter((item) => pairs.some(([from]) => from === item.rel));
      return pairs.length ? steps.move(pairs, moved.length) : null;
    });
  }
  refresh();
}

/** @param {any} item */
async function newContentFolder(item) {
  if (!item) return;
  const dir = itemDir(item);
  const name = await vscode.window.showInputBox({
    title: `New folder in ${item.content}${item.folder ? `/${item.folder}` : ""}`,
    placeHolder: "Folder name",
    validateInput: (n) => content.nameProblem(dir, n),
  });
  if (!name) return;
  if (!contentPanel().tellBrowser(item.project.path, item.content, { type: "tree_new_folder", parent: item.folder, name: name.trim() })) {
    const folder = item.folder ? `${item.folder}/${name.trim()}` : name.trim();
    await direct(item, "make the folder", (steps) => steps.newFolder(folder));
  }
  refresh();
}

/** @param {any} item */
async function renameContentFolder(item) {
  if (!item || !itemRel(item)) return;
  const rel = itemRel(item);
  const full = itemPath(item);
  const old = path.basename(full);
  const parentDir = path.dirname(full);
  const stem = item.file && old.lastIndexOf(".") > 0 ? old.lastIndexOf(".") : old.length;
  const name = await vscode.window.showInputBox({
    title: `Rename ${item.content}/${rel}`,
    value: old,
    // Select the name without its extension, as file managers do.
    valueSelection: [0, stem],
    validateInput: (n) =>
      content.nameProblem(parentDir, n, old) ||
      (item.file && fs.existsSync(`${full}.toml`) ? content.nameProblem(parentDir, `${n.trim()}.toml`, `${old}.toml`) : null),
  });
  if (!name || name.trim() === old) return;
  const message = { type: "tree_rename", path: rel, name: name.trim() };
  if (!contentPanel().tellBrowser(item.project.path, item.content, message)) {
    // A file's settings file is renamed with it.
    const to = rel.includes("/") ? `${rel.slice(0, rel.lastIndexOf("/"))}/${name.trim()}` : name.trim();
    /** @type {[string, string][]} */
    const pairs = content.withSettings(itemRoot(item), contentItem(item)).map((from) => {
      const suffix = from.slice(rel.length);
      return [rel + suffix, to + suffix];
    });
    await direct(item, "rename", (steps) => steps.rename(pairs));
  }
  refresh();
}

/**
 * Delete files and folders: to the trash, with the files' settings files;
 * undoable (okami: Undo). From the menu, the item it's on and, if that's
 * selected, the rest of the selection; from the keyboard, the selection.
 * @param {any} [item] @param {any[]} [items]
 */
async function deleteContentItems(item, items) {
  const chosen = (items && items.length ? items : item ? [item] : [...view.selection]).filter(isInContent);
  if (!chosen.length) return;
  await undoHub.flush();
  for (const group of byRoot(chosen)) {
    const root = itemRoot(group[0]);
    const tops = content.topItems(group.map(contentItem));
    await direct(group[0], "delete", (steps) => steps.trash(tops.flatMap((top) => content.withSettings(root, top))));
  }
  refresh();
}

/**
 * Do a change in an item's content folder here (its browser isn't open)
 * and record it in the shared undo history.
 * @param {any} item @param {string} what
 * @param {(steps: ReturnType<typeof undoHub.stepsFor>) => Promise<import("./undo").Step | null>} make (null: nothing to do)
 */
async function direct(item, what, make) {
  try {
    const step = await make(undoHub.stepsFor(itemRoot(item)));
    if (step) undoHub.push(step);
  } catch (err) {
    vscode.window.showErrorMessage(`okami: couldn't ${what}: ${/** @type {Error} */ (err).message}`);
  }
}

/** Loaded when first needed (it pulls in the webview code). */
function contentPanel() {
  return require("./contentPanel");
}

module.exports = { register };
