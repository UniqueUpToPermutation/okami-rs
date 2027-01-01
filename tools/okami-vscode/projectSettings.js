// @ts-check
// A project's settings in the Properties view (owner, 2026-12-10: "config
// settings that are project globals ... editable via the properties
// window"), a page for each of its files (projects.js's settingsPages):
// Project Settings (config/engine.toml), and those of the modules it has:
// Renderer Settings (config/render.toml), Audio Settings (config/audio.toml),
// and any other module's that described one (config/<kind>.toml).
//
// A module's profiles (config/profiles/<kind>/<name>.toml,
// docs/design/profiles.md) are pages too, each over its module's settings: made
// and deleted from the Projects view.
//
// A page's values are its file's text. An edit in Properties comes back as
// the file's new text (`settings_edit`), written as one edit with its own
// Undo/Redo (fileEdits.js: only while the file is still the text it was made
// from); every change of the file (edited here, typed, undone) goes to the
// project's scene editors (`config { file, text }`), which show it at once.
//
// What's in a module's file (the renderer's shadows, ...), and which modules have
// a page, is described by the project's scene editor helper (its `ready { settings, configs }`,
// kept per project so they show without a scene open). With no scene open,
// nor ever opened, the project's app is asked (describeSettings.js), building
// it first if need be. The rest is read from the text; Project Settings'
// default scene is picked from the content folder, listed while the page is
// shown (assetListing.js).
//
// Shown by the Projects view's items and by selecting the file in the Explorer.
"use strict";

const fs = require("fs");
const path = require("path");
const vscode = require("vscode");
const properties = require("./propertiesView");
const { describeSettings } = require("./describeSettings");
const { helperRun } = require("./helperRun");
const assetListing = require("./assetListing");
const content = require("./content");
const projects = require("./projects");
const { FileEdits } = require("./fileEdits");

/** A project's own settings; and the audio's, whose page knows what's in them. */
const ENGINE = "config/engine.toml";
const AUDIO = "config/audio.toml";
/**
 * globalState key: each project's last described settings, by folder. The
 * number goes up when a section is taken away, so none kept from before still
 * offers it (2: Visibility), or their shape changes (3: `file`; 4: `{ sections, configs }`).
 */
const SCHEMAS = "okami.projectSettings.schemas.4";

/** @type {vscode.ExtensionContext} */
let context;
/** @type {vscode.OutputChannel} */
let log;

/**
 * One per page shown or edited: its Properties source, its edits (with
 * their Undo/Redo), and how often it was refreshed.
 * @typedef {{ dir: string, file: string, source: import("./propertiesView").Source, edits: FileEdits, refreshes: number, watcher: vscode.Disposable }} Project
 */
/** @type {Map<string, Project>} by the file's path */
const shown = new Map();
/** (`text: null`: there's no such file any more.) @type {vscode.EventEmitter<{ dir: string, file: string, text: string | null }>} */
const configChanged = new vscode.EventEmitter();
/** Which pages and profiles a project has may have changed. @type {vscode.EventEmitter<void>} */
const pagesChanged = new vscode.EventEmitter();
/** Modules whose app was asked what's in their settings since VS Code started: `dir:kind`. @type {Set<string>} */
const asked = new Set();
/** Projects whose app is being asked for its settings, by folder. @type {Set<string>} */
const describing = new Set();
/** What Properties says while a project has no schema: being read, or why it couldn't be. @type {Map<string, string>} */
const notes = new Map();

/** @param {vscode.ExtensionContext} ctx @param {vscode.OutputChannel} output */
function register(ctx, output) {
  context = ctx;
  log = output;
  const profiles = vscode.workspace.createFileSystemWatcher("**/config/profiles/*/*.toml");
  const onDisk = (/** @type {vscode.Uri} */ uri) => void changedOnDisk(uri.fsPath).catch(failed);
  context.subscriptions.push(
    configChanged,
    pagesChanged,
    profiles,
    profiles.onDidChange(onDisk),
    profiles.onDidCreate(onDisk),
    profiles.onDidDelete(onDisk),
    vscode.commands.registerCommand("okami.profileNew", (/** @type {any} */ item) => newProfile(item).catch(failed)),
    vscode.commands.registerCommand("okami.profileDelete", (/** @type {any} */ item) => deleteProfile(item).catch(failed)),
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
  const kinds = open ? projects.moduleKinds(open.getText()) : projects.describe(dir).kinds;
  return projects.settingsPages(kinds, schemaOf(dir).configs, (kind) => projects.hasConfig(dir, kind));
}

/** The page whose settings `file` of project `dir` holds, or is a profile of. @param {string} dir @param {string} file */
function pageOf(dir, file) {
  const config = projects.configAt(path.join(dir, ...file.split("/")));
  return config ? pagesOf(dir).find((page) => page.file === `config/${config.kind}.toml`) : undefined;
}

/**
 * The project the file at `at` is a settings page of (or a profile's), and which.
 * @param {string} at @returns {{ dir: string, file: string } | null}
 */
function settingsAt(at) {
  const config = projects.configAt(at);
  if (!config || !projects.isProject(config.dir)) return null;
  const page = pageOf(config.dir, config.file);
  // (`config/profiles/engine/x.toml` is nothing: the project's own has none.)
  return page && (page.kind !== null || config.profile === null) ? { dir: config.dir, file: config.file } : null;
}

/**
 * The files of the settings project `dir` has, its profiles' too.
 * @param {string} dir @returns {string[]}
 */
function filesOf(dir) {
  return pagesOf(dir).flatMap(({ file, kind }) => [file, ...(kind === null ? [] : projects.profilesOf(dir, kind).map((name) => profileFile(kind, name)))]);
}

/** @param {string} kind @param {string} name */
const profileFile = (kind, name) => `${projects.profilesFolder(kind)}/${name}.toml`;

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

/** The project's settings as last described (`known: false`: no helper has yet). @param {string} dir @returns {{ sections: any[], configs: any[], known: boolean }} */
function schemaOf(dir) {
  const all = context.globalState.get(SCHEMAS) || {};
  return all[dir] ? { ...all[dir], known: true } : { sections: [], configs: [], known: false };
}

/**
 * The helper of project `dir` described its settings (its `ready`): kept,
 * and what Properties shows of it updated.
 * @param {string} dir @param {any} sections @param {any} [configs] the modules with a page
 */
async function described(dir, sections, configs) {
  if (!Array.isArray(sections)) return;
  const now = { sections, configs: Array.isArray(configs) ? configs : [] };
  const all = { ...(context.globalState.get(SCHEMAS) || {}) };
  if (JSON.stringify(all[dir]) !== JSON.stringify(now)) {
    all[dir] = now;
    await context.globalState.update(SCHEMAS, all);
    pagesChanged.fire();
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
    .then(async ({ sections, configs }) => {
      notes.delete(dir);
      await described(dir, sections, configs);
    })
    .catch((err) => {
      log.appendLine(`project settings: ${err.message}`);
      notes.set(dir, `This project's settings couldn't be read: ${err.message}\n\nShow this page again to retry (the okami output has the details).`);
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
    watcher: new vscode.Disposable(() => {}),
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
  const again = () => void refreshFile(dir, file).catch(failed);
  made.watcher = vscode.Disposable.from(watcher, watcher.onDidChange(again), watcher.onDidCreate(again), watcher.onDidDelete(again));
  context.subscriptions.push(made.watcher);
  shown.set(at, made);
  return made;
}

/** Every page shown of project `dir`. @param {string} dir */
async function refreshAll(dir) {
  await Promise.all([...shown.values()].filter((page) => page.dir === dir).map(refresh));
}

/** The pages that show `file`: its own, and its profiles'. @param {string} dir @param {string} file */
async function refreshFile(dir, file) {
  const shows = (/** @type {Project} */ page) => page.dir === dir && (page.file === file || pageOf(dir, page.file)?.file === file);
  await Promise.all([...shown.values()].filter(shows).map(refresh));
}

/** The Properties message for `project`, made again. @param {Project} project */
async function refresh(project) {
  const count = ++project.refreshes;
  const { dir, file } = project;
  const page = pageOf(dir, file);
  const text = await configText(dir, file);
  // A profile: with the settings it goes over.
  const name = projects.configAt(configUri(dir, file).fsPath)?.profile;
  const profile = name && page ? { name, file: page.file, text: await configText(dir, page.file) } : undefined;
  if (count !== project.refreshes) return; // a newer one is on its way
  properties.update(project.source, {
    type: "settings",
    title: path.basename(dir),
    page: page ? page.title : "",
    file,
    profile,
    sections: schemaOf(dir).sections,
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
  const page = pageOf(dir, file);
  if (page && page.kind !== null && page.file !== AUDIO) {
    const schema = schemaOf(dir);
    // (A module it didn't speak of may be newer than what's kept: asked once.)
    const key = `${dir}:${page.kind}`;
    const unheard = !schema.configs.some((c) => c && c.kind === page.kind) && !asked.has(key);
    if (!schema.known || unheard) {
      asked.add(key);
      describe(dir);
    }
  }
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
  refreshFile(at.dir, at.file).catch(failed);
}

/** A profile's file came, changed or went, here or elsewhere. @param {string} at */
async function changedOnDisk(at) {
  const found = settingsAt(at);
  if (!found) return;
  const there = fs.existsSync(at);
  const text = there ? await configText(found.dir, found.file) : null;
  configChanged.fire({ ...found, text });
  if (!there) close(at);
  pagesChanged.fire();
}

/** The page of the file at `at` is no more. @param {string} at */
function close(at) {
  const page = shown.get(at);
  if (!page) return;
  shown.delete(at);
  page.watcher.dispose();
  properties.forget(page.source);
}

/** "Add New..." on a module's Profiles: named, made (changing nothing yet) and shown. @param {any} item */
async function newProfile(item) {
  const dir = projectOf(item);
  const kind = item && item.profilesOf;
  if (!dir || typeof kind !== "string") return;
  const names = projects.profilesOf(dir, kind);
  const name = await vscode.window.showInputBox({
    title: `New ${kind} profile`,
    prompt: `What it changes of config/${kind}.toml goes in ${projects.profilesFolder(kind)}/<name>.toml`,
    placeHolder: "Profile name",
    validateInput: (typed) => projects.profileNameProblem(typed, names),
  });
  if (!name) return;
  const file = profileFile(kind, name.trim());
  const uri = configUri(dir, file);
  // (Made meanwhile: that one's shown, not emptied.)
  if (!fs.existsSync(uri.fsPath)) await vscode.workspace.fs.writeFile(uri, new Uint8Array());
  await changedOnDisk(uri.fsPath);
  await show(dir, file);
}

/** A profile deleted, once it's been confirmed: its file goes to the trash. @param {any} item */
async function deleteProfile(item) {
  const dir = projectOf(item);
  const config = dir && item.settings && projects.configAt(configUri(dir, item.settings).fsPath);
  if (!dir || !config || !config.profile) return;
  const { kind, profile } = config;
  const start = projects.startProfile(await configText(dir, ENGINE), kind) === profile;
  const detail = start
    ? `The project starts with it: it won't run until [profiles] in ${ENGINE} names another, or none.`
    : "Scenes asking for it get the project's own settings.";
  const sure = await vscode.window.showWarningMessage(`Delete the ${kind} profile "${profile}"?`, { modal: true, detail: `${detail}\n\nIts file goes to the trash.` }, "Delete");
  if (sure !== "Delete") return;
  const uri = configUri(dir, item.settings);
  try {
    await vscode.workspace.fs.delete(uri, { useTrash: true });
  } catch (/** @type {any} */ err) {
    vscode.window.showErrorMessage(`Couldn't delete ${item.settings}: ${err.message}`);
    return;
  }
  await changedOnDisk(uri.fsPath);
}

module.exports = { register, described, configText, pagesOf, filesOf, show, onConfig: configChanged.event, onPages: pagesChanged.event };
