// @ts-check
// How to run a project's helper: its own program in editor mode
// (crates/okami-editor), which draws and holds the scenes being edited. No
// `vscode` here.
"use strict";

const path = require("path");
const projects = require("./projects");

/**
 * How to run the scene editor's helper for project `dir`: its app (`cargo
 * run -p app`), or for an example project inside the okami source
 * (`crates/okami-examples/projects/<name>`) that example. Run in `dir`, with
 * `OKAMI_EDITOR` set (sceneEditor.js).
 * @param {string} dir
 * @returns {{ command: string, args: string[], cwd: string }}
 */
function helperRun(dir) {
  const okami = projects.enclosingOkami(dir);
  if (okami) {
    const rel = path.relative(okami, path.resolve(dir)).split(path.sep);
    if (rel.length === 4 && rel[0] === "crates" && rel[1] === "okami-examples" && rel[2] === "projects") {
      const manifest = path.relative(dir, path.join(okami, "Cargo.toml")).split(path.sep).join("/");
      return {
        command: "cargo",
        args: ["run", "--quiet", "--manifest-path", manifest, "-p", "okami-examples", "--", rel[3]],
        cwd: dir,
      };
    }
  }
  return { command: "cargo", args: ["run", "--quiet", "-p", "app"], cwd: dir };
}

module.exports = { helperRun };
