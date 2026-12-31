// @ts-check
// A project's settings in the Properties view (owner, 2026-12-10: "config
// settings that are project globals ... editable via the properties
// window"), a page for each of its files (projects.js's SETTINGS_PAGES):
// Project Settings (config/engine.toml), and those of the modules it has:
// Renderer Settings (config/render.toml), Audio Settings (config/audio.toml).
//
// A page's values are its file's text. An edit in Properties comes back as
// the file's new text (`settings_edit`), written as one edit with its own
// Undo/Redo (fileEdits.js: only while the file is still the text it was made
// from); every change of the file (edited here, typed, undone) goes to the
// project's scene editors (`config { file, text }`), which show it at once.
//
// The renderer's settings that can change while it runs (shadows, ...) are
// described by the project's scene editor helper (its `ready { settings }`,
// kept per project so they show without a scene open). With no scene open,
// nor ever opened, the project's app is asked (describeSettings.js), building
// it first if need be. The rest is read from the text; Project Settings'
// default scene is picked from the content folder, listed while the page is
// shown (assetListing.js).
//
// Shown by the Projects view's items and by selecting the file in the Explorer.
"use strict";

const path = require("path");
const vscode = require("vscode");
const properties = require("./propertiesView");
const { describeSettings } = require("./describeSettings");
const { helperRun } = require("./helperRun");
const assetListing = require("./assetListing");
const content = require("./content");
const projects = require("./projects");
const { FileEdits } = require("./fileEdits");

/** A project's own settings, and where the helper's described ones are. */
const ENGINE = "config/engine.toml";
const RENDER = "config/render.toml";
/**
 * globalState key: each project's last described settings, by folder. The
 * number goes up when a section is taken away, so none kept from before still
 * offers it (2: Visibility), or their shape changes (3: `file`).
 */
const SCHEMAS = "okami.projectSettings.schemas.3";

/** @type {vscode.ExtensionContext} */
let context;
/** @type {vscode.OutputChannel} */
let log;

/**
 * One per page shown or edited: its Properties source, its edits (with
 * their Undo/Redo), and how often it was refreshed.
 * @typedef {{ dir: string, file: string, source: import("./propertiesView").Source, edits: FileEdits, refreshes: number }} Project
 */
/** @type {Map<string, Project>} by the file's path */
const shown = new Map();
/** @type {vscode.EventEmitter<{ dir: string, file: string, text: string }>} */
const configChanged = new vscode.EventEmitter();
/** Projects whose app is being asked for its settings, by folder. @type {Set<string>} */
const describing = new Set();
/** What Properties says while a project has no schema: being read, or why it couldn't be. @type {Map<string, string>} */
const notes = new Map();

/** @param {vscode.ExtensionContext} ctx @param {vscode.OutputChannel} output */
function register(ctx, output) {
  context = ctx;
  log = output;
  context.subscriptions.push(
    configChanged,
    vscode.commands.registerCommand("okami.projectSettings", (/** @type {any} */ arg) => {
      const dir = projectOf(arg);
      if (dir) show(dir, (arg && arg.settings) || ENGINE);
      else vscode.window.showInformationMessage("Pick a project in the okami Projects view, or open one of its scenes.");
    }),
    vscode.workspace.onDidChangeTextDocument((e) => changed(e.document)),
    // One of the files selected in the Explorer (or its tab made active).
    vscode.window.onDidChangeActiveTextEditor((editor) => {
      const at = editor && settingsAt(editor.document.uri.fsPath);
      if (at) show(at.dir, at.file, { reveal: false });
    }),
  );
}

/** The project folder an argument names (a Projects view item, a folder). @param {any} arg */
function projectOf(arg) {
  if (typeof arg === "string") return arg;
  if (arg && arg.project && typeof arg.project.path === "string") return arg.project.path;
  return null;
}

/** The settings pages project `dir` has: its own, and those of its modules. @param {string} dir */
function pagesOf(dir) {
  // As typed, if it's open: a module just listed has its page.
  const open = openConfig(dir, ENGINE);
  return projects.settingsPages(open ? projects.moduleKinds(open.getText()) : projects.describe(dir).kinds);
}

/**
 * The project the file at `at` is a settings page of, and which.
 * @param {string} at @returns {{ dir: string, file: string } | null}
 */
function settingsAt(at) {
  const dir = path.dirname(path.dirname(at));
  const file = `${path.basename(path.dirname(at))}/${path.basename(at)}`;
  if (!file.startsWith("config/") || !file.endsWith(".toml") || !projects.isProject(dir)) return null;
  return pagesOf(dir).some((page) => page.file === file) ? { dir, file } : null;
}

/** @param {string} dir @param {string} file */
const configUri = (dir, file) => vscode.Uri.file(path.join(dir, ...file.split("/")));

/** @param {string} text */
const plain = (text) => text.replace(/\r\n/g, "\n");

/** The config as VS Code has it open, if it does (a tab or not). @param {string} dir @param {string} file */
const openConfig = (dir, file) => vscode.workspace.textDocuments.find((d) => d.uri.fsPath === configUri(dir, file).fsPath);

/**
 * The file's text: as typed and not saved yet, else on disk (an open one may
 * not have read the newest change yet); "" if there's none.
 * @param {string} dir @param {string} file
 */
async function configText(dir, file) {
  const open = openConfig(dir, file);
  return open && open.isDirty ? plain(open.getText()) : diskText(dir, file);
}

/** @param {string} dir @param {string} file */
async function diskText(dir, file) {
  try {
    return plain(Buffer.from(await vscode.workspace.fs.readFile(configUri(dir, file))).toString("utf8"));
  } catch {
    return "";
  }
}

/** The project's settings as last described (`[]`: no helper has yet). @param {string} dir @returns {any[]} */
function schemaOf(dir) {
  const all = context.globalState.get(SCHEMAS) || {};
  return Array.isArray(all[dir]) ? all[dir] : [];
}

/**
 * The helper of project `dir` described its settings (its `ready`): kept,
 * and what Properties shows of it updated.
 * @param {string} dir @param {any} sections
 */
async function described(dir, sections) {
  if (!Array.isArray(sections)) return;
  const all = { ...(context.globalState.get(SCHEMAS) || {}) };
  if (JSON.stringify(all[dir]) !== JSON.stringify(sections)) {
    all[dir] = sections;
    await context.globalState.update(SCHEMAS, all);
  }
  await refreshAll(dir);
}

/**
 * Ask project `dir`'s app for its settings (unless it's being asked):
 * what it says kept as a scene editor's would be.
 * @param {string} dir
 */
function describe(dir) {
  if (describing.has(dir)) return;
  describing.add(dir);
  notes.set(dir, "Reading this project's settings (building it first if needed: this can take a while)…");
  log.appendLine(`project settings: asking ${path.basename(dir)}'s app for its settings`);
  describeSettings(helperRun(dir), { log: (line) => log.appendLine(`project settings: ${line}`) })
    .then(async (sections) => {
      notes.delete(dir);
      await described(dir, sections);
    })
    .catch((err) => {
      log.appendLine(`project settings: ${err.message}`);
      notes.set(dir, `This project's settings couldn't be read: ${err.message}\n\nShow Renderer Settings again to retry (the okami output has the details).`);
    })
    .finally(() => {
      describing.delete(dir);
      refreshAll(dir).catch(failed);
    });
}

/** @param {any} err */
const failed = (err) => log.appendLine(`project settings: ${err}`);

/** @param {string} dir @param {string} file @returns {Project} */
function projectFor(dir, file) {
  const at = configUri(dir, file).fsPath;
  let project = shown.get(at);
  if (project) return project;
  const key = `settings:${dir}:${file}`;
  const root = content.contentDir(dir);
  const out = projects.outputFolder(dir, content.CONTENT);
  const list = () => properties.setContext(made.source, assetListing.assets(root, out));
  /** @type {{ dispose: () => void } | null} */
  let watching = null;
  /** @type {Project} */
  const made = {
    dir,
    file,
    edits: new FileEdits({
      read: () => settledText(dir, file),
      write: (text) => write(dir, file, text),
      refused: (why) => refused(made, why).catch(failed),
    }),
    refreshes: 0,
    source: {
      key,
      state: null,
      handle: (message) => {
        if (message && message.type === "settings_edit" && typeof message.text === "string" && typeof message.base === "string") {
          made.edits.edit(message.base, message.text).catch(failed);
        } else if (message && message.type === "read") {
          // The default scene's picture, and those in its picker.
          properties.send(content.readAsset(root, out, message.path));
        } else if (message && message.type === "open") {
          require("./contentPanel")
            .openAsset(dir, content.CONTENT, message.path, message.column)
            .catch((/** @type {any} */ err) => log.appendLine(`open ${message.path}: ${err}`));
        }
      },
      // The content folder's listed and watched only while it can be seen.
      shown: (on) => {
        if (watching) watching.dispose();
        watching = on && file === ENGINE ? assetListing.watch(root, out, list) : null;
        if (watching) list();
      },
      undo: () => void made.edits.undo().catch(failed),
      redo: () => void made.edits.redo().catch(failed),
    },
  };
  properties.track(made.source);
  // Changed on disk while it isn't open here (another branch, another editor).
  const watcher = vscode.workspace.createFileSystemWatcher(new vscode.RelativePattern(vscode.Uri.file(dir), file));
  const again = () => void refresh(made).catch(failed);
  context.subscriptions.push(watcher, watcher.onDidChange(again), watcher.onDidCreate(again), watcher.onDidDelete(again));
  shown.set(at, made);
  return made;
}

/** Every page shown of project `dir`. @param {string} dir */
async function refreshAll(dir) {
  await Promise.all([...shown.values()].filter((page) => page.dir === dir).map(refresh));
}

/** The Properties message for `project`, made again. @param {Project} project */
async function refresh(project) {
  const count = ++project.refreshes;
  const text = await configText(project.dir, project.file);
  if (count !== project.refreshes) return; // a newer one is on its way
  properties.update(project.source, {
    type: "settings",
    title: path.basename(project.dir),
    file: project.file,
    sections: schemaOf(project.dir),
    text,
    source: project.source.key,
    note: notes.get(project.dir),
  });
}

/**
 * Show project `dir`'s settings in `file` in Properties.
 * @param {string} dir @param {string} file @param {{ reveal?: boolean }} [options]
 */
async function show(dir, file, options = {}) {
  const project = projectFor(dir, file);
  if (file === RENDER && schemaOf(dir).length === 0) describe(dir);
  await refresh(project);
  properties.follow(project.source);
  if (options.reveal !== false) await properties.reveal();
}

/**
 * The config's text, for an edit to be made from: null while the editor has
 * another than the disk (it hasn't read a change yet), or none can be read.
 * What's typed in an editor and not saved counts: the edit saves it.
 * @param {string} dir @param {string} file @returns {Promise<string | null>}
 */
async function settledText(dir, file) {
  const open = openConfig(dir, file);
  if (open && open.isDirty) return plain(open.getText());
  const disk = await diskText(dir, file);
  return open && plain(open.getText()) !== disk ? null : disk;
}

/** Make `text` the project's `file`, and save it: whether it could. @param {string} dir @param {string} file @param {string} text */
async function write(dir, file, text) {
  const uri = configUri(dir, file);
  const document = await vscode.workspace.openTextDocument(uri).then(
    (d) => d,
    () => null,
  );
  const change = new vscode.WorkspaceEdit();
  if (document) {
    const end = document.lineAt(document.lineCount - 1).range.end;
    change.replace(uri, new vscode.Range(new vscode.Position(0, 0), end), text);
  } else {
    change.createFile(uri, { overwrite: false, ignoreIfExists: true });
    change.insert(uri, new vscode.Position(0, 0), text);
  }
  if (!(await vscode.workspace.applyEdit(change))) return false;
  // Saved: a game run from the Projects page reads it from disk.
  const saved = openConfig(dir, file);
  return !saved || saved.save();
}

/** Properties says `message`, then shows the file as it is (told first, it takes the text whatever it is). @param {Project} project @param {string} message */
async function refused(project, message) {
  properties.send({ type: "error", message: `${project.file}: ${message}` });
  await refresh(project);
}

/** A document changed: if it's one of a project's settings, its editors and Properties told. @param {vscode.TextDocument} document */
function changed(document) {
  const at = settingsAt(document.uri.fsPath);
  if (!at) return;
  configChanged.fire({ ...at, text: plain(document.getText()) });
  const page = shown.get(document.uri.fsPath);
  if (page) refresh(page).catch(failed);
}

module.exports = { register, described, configText, pagesOf, show, onConfig: configChanged.event };
