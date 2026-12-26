// @ts-check
// Run or debug the scene the Scene panel shows (its title bar's ▶ and bug
// buttons): the project's app started with `OKAMI_SCENE` naming the scene
// (okami-engine: it starts that scene instead of `[modules.sim] scene`).
// Run: `cargo run -p app` in a terminal. Debug: CodeLLDB
// (vadimcn.vscode-lldb), as the project's launch.json "okami: debug current
// scene" does. The scene is saved first: the app loads it from disk.
// Run in a web browser (the globe): okami's `cargo xtask web` in a terminal,
// which builds the page, serves it to this machine and opens it
// (docs/design/web.md, step 5).
"use strict";

const fs = require("fs");
const { isScene } = require("./sceneFiles");
const path = require("path");
const projects = require("./projects");

/** The debugger extension the debug button uses. */
const CODELLDB = "vadimcn.vscode-lldb";
/** What the app reads the scene from (okami-engine `SCENE_VAR`). */
const SCENE_VAR = "OKAMI_SCENE";

/**
 * How to start the scene in file `full`: its project, the terminal's and
 * the debugger's settings. A string (why not) when it can't be: not in a
 * project's own `content/`, or the project has no app crate.
 * @param {string} full an absolute path to a `.scene.toml` (or `.prefab.toml`)
 * @returns {{ dir: string, name: string, env: Record<string, string>, command: string, web: string, debug: object } | string}
 */
function launchFor(full) {
  if (!isScene(full)) return `${path.basename(full)} isn't a scene (a .scene.toml or .prefab.toml file).`;
  const where = projects.locateContent(full);
  if (!where || where.rel !== projects.CONTENT_DIR || !projects.isProject(where.dir)) {
    return `${path.basename(full)} isn't in a project's content folder: only a project's own scenes can be started.`;
  }
  if (!fs.existsSync(path.join(where.dir, "crates", "app"))) {
    return `${projects.describe(where.dir).name} has no app crate (crates/app) to start the scene with.`;
  }
  const env = { [SCENE_VAR]: path.resolve(full) };
  const name = `okami: ${where.file}`;
  return {
    dir: where.dir,
    name,
    env,
    command: "cargo run -p app",
    // The scene in the environment here too: a file's name in a shell's
    // command could be read as more than a name.
    web: `cargo run --quiet --manifest-path ${projects.cargoManifest(where.dir)} -p xtask -- web --dev --open`,
    debug: {
      name,
      type: "lldb",
      request: "launch",
      cargo: { args: ["build", "-p", "app"], filter: { name: "app", kind: "bin" } },
      cwd: where.dir,
      env: { ...env, RUST_BACKTRACE: "1" },
    },
  };
}

/**
 * Register the Scene panel's run and debug commands (at activation).
 * @param {import("vscode").ExtensionContext} context
 */
function register(context) {
  const vscode = require("vscode");
  const sceneEditor = require("./sceneEditor");

  /** @type {import("vscode").Terminal | undefined} serving the last scene run in a browser */
  let webTerminal;

  /** The scene shown, saved, and how to start it; undefined (said why) if it can't be. */
  async function prepare() {
    const editor = sceneEditor.currentEditor();
    if (!editor) {
      vscode.window.showInformationMessage("okami: open a scene to run it.");
      return undefined;
    }
    const launch = launchFor(editor.document.uri.fsPath);
    if (typeof launch === "string") {
      vscode.window.showWarningMessage(`okami: ${launch}`);
      return undefined;
    }
    if (editor.document.isDirty && !(await editor.document.save())) {
      vscode.window.showWarningMessage("okami: the scene couldn't be saved, so it wasn't started.");
      return undefined;
    }
    return launch;
  }

  context.subscriptions.push(
    vscode.commands.registerCommand("okami.sceneRun", async () => {
      const launch = await prepare();
      if (!launch) return;
      const terminal = vscode.window.createTerminal({ name: launch.name, cwd: launch.dir, env: launch.env });
      terminal.show();
      terminal.sendText(launch.command);
    }),
    vscode.commands.registerCommand("okami.sceneRunWeb", async () => {
      const launch = await prepare();
      if (!launch) return;
      // The terminal serves the page until it's closed: one at a time.
      webTerminal?.dispose();
      webTerminal = vscode.window.createTerminal({ name: `${launch.name} (web)`, cwd: launch.dir, env: launch.env });
      webTerminal.show();
      webTerminal.sendText(launch.web);
    }),
    vscode.commands.registerCommand("okami.sceneDebug", async () => {
      const launch = await prepare();
      if (!launch) return;
      if (!vscode.extensions.getExtension(CODELLDB)) {
        const install = "Install CodeLLDB";
        const run = "Run Without Debugging";
        const pick = await vscode.window.showWarningMessage(
          "okami: debugging a scene needs the CodeLLDB extension.",
          install,
          run,
        );
        if (pick === install) vscode.commands.executeCommand("workbench.extensions.search", CODELLDB);
        if (pick === run) vscode.commands.executeCommand("okami.sceneRun");
        return;
      }
      const folder = vscode.workspace.getWorkspaceFolder(vscode.Uri.file(launch.dir));
      await vscode.debug.startDebugging(folder, /** @type {any} */ (launch.debug));
    }),
  );
}

module.exports = { register, launchFor, CODELLDB, SCENE_VAR };
