// @ts-check
// A project's **live settings** in the Properties view (owner, 2026-12-10:
// "config settings that are project globals ... editable via the
// properties window"): the module settings that can change while it runs
// (render's shadows, ...). Their schema comes from the project's scene
// editor helper (its `ready { settings }`, kept per project so they show
// without a scene open); their values are `config/engine.toml`'s text. An
// edit in Properties comes back as the file's new text (`settings_edit`),
// written as one edit with its own Undo/Redo; every change of the file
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
 * One per project shown or edited: its Properties source, and its
 * Undo/Redo (texts of the file before and after each edit made here).
 * @typedef {{ dir: string, source: import("./propertiesView").Source, undo: string[], redo: string[] }} Project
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

/** The file's text, as edited (open) or on disk; "" if there's none. @param {string} dir */
async function configText(dir) {
  const uri = configUri(dir);
  const open = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === uri.fsPath);
  if (open) return open.getText().replace(/\r\n/g, "\n");
  try {
    return Buffer.from(await vscode.workspace.fs.readFile(uri)).toString("utf8").replace(/\r\n/g, "\n");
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
    undo: [],
    redo: [],
    source: {
      key,
      state: null,
      handle: (message) => {
        if (message && message.type === "settings_edit" && typeof message.text === "string") {
          edit(made, message.text, "undo", true).catch((err) => log.appendLine(`project settings: ${err}`));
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
      undo: () => step(made, "undo"),
      redo: () => step(made, "redo"),
    },
  };
  properties.track(made.source);
  shown.set(dir, made);
  return made;
}

/** The Properties message for `project`, made again. @param {Project} project */
async function refresh(project) {
  const text = await configText(project.dir);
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
 * Write `text` as the project's config (one edit); the old text onto
 * `history` (Undo's, or Redo's when undoing). A `fresh` edit (not an
 * Undo or Redo) clears what Redo had.
 * @param {Project} project @param {string} text @param {"undo" | "redo"} history @param {boolean} [fresh]
 */
async function edit(project, text, history, fresh = false) {
  const before = await configText(project.dir);
  if (before === text) return;
  const uri = configUri(project.dir);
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
  if (!(await vscode.workspace.applyEdit(change))) {
    properties.send({ type: "error", message: "config/engine.toml couldn't be changed." });
    return;
  }
  project[history].push(before);
  if (fresh) project.redo.length = 0;
  // Saved: a game run from the Projects page reads it from disk.
  const saved = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === uri.fsPath);
  if (saved) await saved.save();
}

/** Undo or Redo the last edit made here. @param {Project} project @param {"undo" | "redo"} which */
function step(project, which) {
  const text = project[which].pop();
  if (text === undefined) return;
  edit(project, text, which === "undo" ? "redo" : "undo").catch((err) => log.appendLine(`project settings: ${err}`));
}

/** A document changed: if it's a project's config, its editors and Properties told. @param {vscode.TextDocument} document */
function changed(document) {
  const dir = configProject(document.uri.fsPath);
  if (!dir) return;
  const text = document.getText().replace(/\r\n/g, "\n");
  configChanged.fire({ dir, text });
  const project = shown.get(dir);
  if (project) refresh(project);
}

module.exports = { register, described, configText, show, onConfig: configChanged.event, configProject, CONFIG };
