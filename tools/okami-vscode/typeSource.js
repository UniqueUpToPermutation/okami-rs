// @ts-check
// Opening a Rust type's definition from its full path, as Rust's
// `std::any::type_name` writes it (`okami_visual::scene::RenderSceneGlobals`):
// the Properties view asks for it when a type's name is clicked
// (`open_type { name }`).
//
// First VS Code's workspace symbols (rust-analyzer, if installed), then a
// plain text search of the workspace's `.rs` files. Either way, of the
// definitions with that name, the one whose file best matches the path's
// crate and modules wins (`okami_visual` → `crates/okami-visual/`, `scene`
// → `scene.rs` or `scene/`).
"use strict";

/** @typedef {{ file: string, line: number, column: number }} Place */

/** `a::b::Name` → `Name`. @param {string} path */
function shortName(path) {
  return path.split("::").pop() || path;
}

/**
 * How well `file` fits `path`: one point per segment before the name
 * (crate, modules) that the file's path contains (`okami_visual` also as
 * `okami-visual`; a module as `scene.rs` or `scene/`).
 * @param {string} path @param {string} file
 */
function score(path, file) {
  const parts = file.replace(/\\/g, "/").toLowerCase().split("/");
  const segments = path.split("::").slice(0, -1).map((s) => s.toLowerCase());
  let points = 0;
  for (const segment of segments) {
    const names = [segment, segment.replace(/_/g, "-"), `${segment}.rs`];
    if (parts.some((p) => names.includes(p))) points++;
  }
  return points;
}

/**
 * The places, best match for `path` first (ties keep their order).
 * @template {{ file: string }} T
 * @param {string} path @param {T[]} places @returns {T[]}
 */
function rank(path, places) {
  return places
    .map((place, i) => ({ place, i, points: score(path, place.file) }))
    .sort((a, b) => b.points - a.points || a.i - b.i)
    .map((x) => x.place);
}

/**
 * Where `text` (a Rust file) defines a type, trait or alias called `name`:
 * a line starting (after attributes' indentation and `pub`) with `struct`,
 * `enum`, `union`, `trait` or `type`, then the name.
 * @param {string} text @param {string} name @returns {{ line: number, column: number }[]}
 */
function definitionsIn(text, name) {
  const escaped = name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const pattern = new RegExp(`^(\\s*(?:pub(?:\\([^)]*\\))?\\s+)?(?:struct|enum|union|trait|type)\\s+)${escaped}\\b`);
  const found = [];
  const lines = text.split(/\r?\n/);
  for (let line = 0; line < lines.length; line++) {
    const match = pattern.exec(lines[line]);
    if (match) found.push({ line, column: match[1].length });
  }
  return found;
}

/**
 * Open `path`'s definition in an editor (not over the Properties tab,
 * which is `besides`). Tells the user if it can't be found.
 * @param {typeof import("vscode")} vscode
 * @param {string} path
 * @param {import("vscode").ViewColumn | undefined} besides
 * @param {import("vscode").OutputChannel} [log]
 */
async function openType(vscode, path, besides, log) {
  const name = shortName(path);
  /** @type {(Place & { uri: import("vscode").Uri })[]} */
  let places = [];
  try {
    /** @type {import("vscode").SymbolInformation[] | undefined} */
    const symbols = await vscode.commands.executeCommand("vscode.executeWorkspaceSymbolProvider", name);
    const kinds = [
      vscode.SymbolKind.Struct,
      vscode.SymbolKind.Enum,
      vscode.SymbolKind.Interface, // a trait
      vscode.SymbolKind.TypeParameter, // a type alias
      vscode.SymbolKind.Class,
    ];
    places = (symbols || [])
      .filter((s) => s.name === name && kinds.includes(s.kind))
      .map((s) => ({
        uri: s.location.uri,
        file: s.location.uri.fsPath,
        line: s.location.range.start.line,
        column: s.location.range.start.character,
      }));
  } catch (err) {
    if (log) log.appendLine(`open type: workspace symbols failed: ${err}`);
  }
  if (places.length === 0) {
    // No symbol provider (or it doesn't know it): search the text.
    const files = await vscode.workspace.findFiles("**/*.rs", "**/{target,node_modules,.git}/**", 20000);
    for (const uri of files) {
      const text = Buffer.from(await vscode.workspace.fs.readFile(uri)).toString("utf8");
      if (!text.includes(name)) continue;
      for (const at of definitionsIn(text, name)) places.push({ uri, file: uri.fsPath, ...at });
    }
  }
  const best = rank(path, places)[0];
  if (!best) {
    vscode.window.showInformationMessage(`okami: can't find ${path} in this workspace (a library's type?).`);
    return;
  }
  const column = besides === vscode.ViewColumn.One ? vscode.ViewColumn.Two : vscode.ViewColumn.One;
  const position = new vscode.Position(best.line, best.column);
  await vscode.window.showTextDocument(best.uri, {
    viewColumn: column,
    selection: new vscode.Range(position, position),
    // A tab of its own: a preview one takes the place of its column's preview tab, which
    // may be the scene (or graph) Properties shows: closed, Properties was cleared.
    preview: false,
  });
}

module.exports = { shortName, score, rank, definitionsIn, openType };
