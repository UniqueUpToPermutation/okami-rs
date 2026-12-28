// @ts-check
// A project's **live settings** in the Properties view (owner, 2026-12-10:
// "config settings that are project globals ... editable via the
// properties window"): the module settings that can change while it runs
// (render's shadows, ...). Their schema comes from the project's scene
// editor helper (its `ready { settings }`, kept per project so they show
// without a scene open); their values are `config/engine.toml`'s text. An
// edit in Properties comes back as the file's new text (`settings_edit`),
// written as one edit with its own Undo/Redo (fileEdits.js: only while the
// file is still the text it was made from); every change of the file
// (edited here, typed, undone) goes to the project's scene editors
// (`config { text }`), which show it at once.
//
// Its Simulation section (the default scene, the server tick rate) is read from the
// text, like the collision layers; the scene is picked from the project's
// content folder, listed while the settings are shown (assetListing.js).
//
// Shown by the Projects view's "Project Settings" item and by selecting
// its config/engine.toml in the Explorer.
// With no scene open, nor ever opened, the project's app is asked for the
// schema (describeSettings.js), building it first if need be.
"use strict";

const path = require("path");
const vscode = require("vscode");
const properties = require("./propertiesView");
const { describeSettings } = require("./describeSettings");
const { helperRun } = require("./sceneText");
const assetListing = require("./assetListing");
const content = require("./content");
const projects = require("./projects");
const { FileEdits } = require("./fileEdits");

/** Where a project's live settings are. */
const CONFIG = path.join("config", "engine.toml");
/**
 * globalState key: each project's last described settings, by folder. The
 * number goes up when a section is taken away, so none kept from before still
 * offers it (2: Visibility).
 */
const SCHEMAS = "okami.projectSettings.schemas.2";

/** @type {vscode.ExtensionContext} */
let context;
/** @type {vscode.OutputChannel} */
let log;

/**
 * One per project shown or edited: its Properties source, its edits (with
 * their Undo/Redo), and how often it was refreshed.
 * @typedef {{ dir: string, source: import("./propertiesView").Source, edits: FileEdits, refreshes: number }} Project
 */
/** @type {Map<string, Project>} by folder */
const shown = new Map();
/** @type {vscode.EventEmitter<{ dir: string, text: string }>} */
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
      if (dir) show(dir);
      else vscode.window.showInformationMessage("Pick a project in the okami Projects view, or open one of its scenes.");
    }),
    vscode.workspace.onDidChangeTextDocument((e) => changed(e.document)),
    // config/engine.toml selected in the Explorer (or its tab made active).
    vscode.window.onDidChangeActiveTextEditor((editor) => {
      const dir = editor && configProject(editor.document.uri.fsPath);
      if (dir) show(dir, { reveal: false });
    }),
  );
}

/** The project folder an argument names (a Projects view item, a folder). @param {any} arg */
function projectOf(arg) {
  if (typeof arg === "string") return arg;
  if (arg && arg.project && typeof arg.project.path === "string") return arg.project.path;
  return null;
}

/** The project `file` is the config of, if it's one's `config/engine.toml`. @param {string} file */
function configProject(file) {
  if (path.basename(file) !== "engine.toml" || path.basename(path.dirname(file)) !== "config") return null;
  const dir = path.dirname(path.dirname(file));
  return require("fs").existsSync(path.join(dir, "okami.toml")) ? dir : null;
}

/** @param {string} dir */
const configUri = (dir) => vscode.Uri.file(path.join(dir, CONFIG));

/** @param {string} text */
const plain = (text) => text.replace(/\r\n/g, "\n");

/** The config as VS Code has it open, if it does (a tab or not). @param {string} dir */
const openConfig = (dir) => vscode.workspace.textDocuments.find((d) => d.uri.fsPath === configUri(dir).fsPath);

/**
 * The file's text: as typed and not saved yet, else on disk (an open one may
 * not have read the newest change yet); "" if there's none.
 * @param {string} dir
 */
async function configText(dir) {
  const open = openConfig(dir);
  return open && open.isDirty ? plain(open.getText()) : diskText(dir);
}

/** @param {string} dir */
async function diskText(dir) {
  try {
    return plain(Buffer.from(await vscode.workspace.fs.readFile(configUri(dir))).toString("utf8"));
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
  const project = shown.get(dir);
  if (project) await refresh(project);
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
      notes.set(dir, `This project's settings couldn't be read: ${err.message}\n\nShow Project Settings again to retry (the okami output has the details).`);
    })
    .finally(() => {
      describing.delete(dir);
      const project = shown.get(dir);
      if (project) refresh(project).catch((err) => log.appendLine(`project settings: ${err}`));
    });
}

/** @param {any} err */
const failed = (err) => log.appendLine(`project settings: ${err}`);

/** @param {string} dir @returns {Project} */
function projectFor(dir) {
  let project = shown.get(dir);
  if (project) return project;
  const key = `settings:${dir}`;
  const root = content.contentDir(dir);
  const out = projects.outputFolder(dir, content.CONTENT);
  const list = () => properties.setContext(made.source, assetListing.assets(root, out));
  /** @type {{ dispose: () => void } | null} */
  let watching = null;
  /** @type {Project} */
  const made = {
    dir,
    edits: new FileEdits({
      read: () => settledText(dir),
      write: (text) => write(dir, text),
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
        watching = on ? assetListing.watch(root, out, list) : null;
        if (on) list();
      },
      undo: () => void made.edits.undo().catch(failed),
      redo: () => void made.edits.redo().catch(failed),
    },
  };
  properties.track(made.source);
  // Changed on disk while it isn't open here (another branch, another editor).
  const watcher = vscode.workspace.createFileSystemWatcher(new vscode.RelativePattern(vscode.Uri.file(dir), "config/engine.toml"));
  const again = () => void refresh(made).catch(failed);
  context.subscriptions.push(watcher, watcher.onDidChange(again), watcher.onDidCreate(again), watcher.onDidDelete(again));
  shown.set(dir, made);
  return made;
}

/** The Properties message for `project`, made again. @param {Project} project */
async function refresh(project) {
  const count = ++project.refreshes;
  const text = await configText(project.dir);
  if (count !== project.refreshes) return; // a newer one is on its way
  properties.update(project.source, {
    type: "settings",
    title: path.basename(project.dir),
    sections: schemaOf(project.dir),
    text,
    source: project.source.key,
    note: notes.get(project.dir),
  });
}

/**
 * Show project `dir`'s settings in Properties.
 * @param {string} dir @param {{ reveal?: boolean }} [options]
 */
async function show(dir, options = {}) {
  const project = projectFor(dir);
  if (schemaOf(dir).length === 0) describe(dir);
  await refresh(project);
  properties.follow(project.source);
  if (options.reveal !== false) await properties.reveal();
}

/**
 * The config's text, for an edit to be made from: null while the editor has
 * another than the disk (it hasn't read a change yet), or none can be read.
 * What's typed in an editor and not saved counts: the edit saves it.
 * @param {string} dir @returns {Promise<string | null>}
 */
async function settledText(dir) {
  const open = openConfig(dir);
  if (open && open.isDirty) return plain(open.getText());
  const disk = await diskText(dir);
  return open && plain(open.getText()) !== disk ? null : disk;
}

/** Make `text` the project's config, and save it: whether it could. @param {string} dir @param {string} text */
async function write(dir, text) {
  const uri = configUri(dir);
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
  const saved = openConfig(dir);
  return !saved || saved.save();
}

/** Properties says `message`, then shows the file as it is (told first, it takes the text whatever it is). @param {Project} project @param {string} message */
async function refused(project, message) {
  properties.send({ type: "error", message: `config/engine.toml: ${message}` });
  await refresh(project);
}

/** A document changed: if it's a project's config, its editors and Properties told. @param {vscode.TextDocument} document */
function changed(document) {
  const dir = configProject(document.uri.fsPath);
  if (!dir) return;
  const text = document.getText().replace(/\r\n/g, "\n");
  configChanged.fire({ dir, text });
  const project = shown.get(dir);
  if (project) refresh(project).catch(failed);
}

module.exports = { register, described, configText, show, onConfig: configChanged.event, configProject, CONFIG };
