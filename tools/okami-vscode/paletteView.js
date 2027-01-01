// @ts-check
// The Brush Palette view (in the okami sidebar): the brush types of the scene
// editor last active that have an icon (`BrushIcon`, given at
// registration in Rust), as tiles. A click paints with one (the editor
// turns to painting); hovering one and pressing 1–9 gives it that number
// key, which picks it in the viewport while painting (again, or
// Backspace: no key). The keys are the workspace's, for every scene. A
// double-click opens where the brush is defined: its tile in the generator
// file of a content set, or its registration in the project's Rust.
"use strict";

const vscode = require("vscode");
const crypto = require("crypto");
const path = require("path");
const sceneEditor = require("./sceneEditor");
const palette = require("./palette");
const inspector = require("./materialPanel");

const VIEW = "okami.palette";
const KEYS = "okami.paletteKeys";

/**
 * Register the Brush Palette view (at activation).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  /** @type {Record<string, string>} */
  let keys = context.workspaceState.get(KEYS) || {};
  sceneEditor.setPaletteKeys(keys);
  /** @type {vscode.WebviewView | undefined} */
  let shown;
  let ready = false;

  /** What the page shows, as last sent: the same again isn't sent (it would
   * rebuild every tile, and the scene editor says changes many times a second). */
  let sent = "";
  /** @param {unknown} message */
  const post = (message) => {
    const text = JSON.stringify(message);
    if (!shown || text === sent) return;
    sent = text;
    shown.webview.postMessage(message);
  };
  const send = () => {
    if (!shown || !ready) return;
    const editor = sceneEditor.currentEditor();
    const webview = shown.webview;
    if (!editor) {
      post({ type: "palette", groups: [], empty: "Open a scene." });
      return;
    }
    const toSrc = (/** @type {string} */ file) => webview.asWebviewUri(vscode.Uri.file(file)).toString();
    // A CSG object: its material brushes, and its brush sets' face brushes;
    // a terrain: its material's layers, its plants and what's placed on it; a grid: its brush types.
    const found = !editor.paintBase || editor.paintBase === "mesh"
      ? []
      : editor.paintBase === "terrain"
      ? palette.layerGroups(editor, keys, toSrc)
      : editor.paintBase === "csg"
        ? palette.csgGroups({ faceTypes: editor.faceTypes(), sets: editor.paintSets, brushes: editor.objectBrushes(), iconFile: editor.iconFile }, keys, toSrc)
        : palette.paletteGroups(editor, keys, toSrc);
    const groups = found.map((g) => ({
      set: g.set,
      builtIn: "builtIn" in g && g.builtIn,
      items: g.items.map((item) => ({ ...item, set: g.set, style: palette.partStyle(item.part) })),
    }));
    const empty = palette.paletteEmpty(editor, groups);
    post({ type: "palette", groups, empty });
  };

  context.subscriptions.push(
    vscode.window.registerWebviewViewProvider(VIEW, {
      resolveWebviewView(view) {
        shown = view;
        ready = false;
        sent = ""; // a new page shows nothing yet
        // The project's files (content pictures, built thumbnails) and the page's own.
        const roots = (vscode.workspace.workspaceFolders || []).map((f) => f.uri);
        view.webview.options = { enableScripts: true, localResourceRoots: [media, ...roots] };
        view.webview.html = html(view.webview, media);
        view.onDidChangeVisibility(send);
        view.onDidDispose(() => {
          if (shown === view) shown = undefined;
        });
        view.webview.onDidReceiveMessage(async (message) => {
          const editor = sceneEditor.currentEditor();
          switch (message && message.type) {
            case "ready":
              ready = true;
              sent = ""; // the page (re)loaded: empty
              send();
              return;
            case "pick":
              if (!editor || typeof message.kind !== "string") return;
              if (message.kind === palette.PLACE_MORE) await editor.addPlaced();
              else if (editor.paintBase === "csg") await editor.applyFaceBrush(message.kind, !!message.remove);
              else if (editor.paintBase !== "mesh") editor.pickKind(message.kind);
              return;
            case "open":
              if (typeof message.kind === "string" && palette.isGroundKind(message.kind)) return; // (the terrain's, in Properties)
              if (editor && typeof message.kind === "string" && message.kind.startsWith("brush:")) {
                // A brush of the object's: what it's made of (a plain `material` one: nothing to open).
                const brush = editor.objectBrushes().find((b) => message.kind === `brush:${b.number}`);
                if (!brush || (brush.type === "material" && !brush.material)) return;
                message.kind = brush.material ? `material:${brush.material}` : `type:${brush.type}`;
              }
              if (editor && typeof message.kind === "string" && message.kind.startsWith("material:")) {
                // A CSG palette's material: its generator in the inspector.
                const output = message.kind.slice("material:".length);
                await inspector.goToTile(editor.projectDir, editor.contentRel, output, null).catch((err) => log.appendLine(`palette: ${err}`));
              } else if (editor && typeof message.kind === "string" && message.kind.startsWith("type:")) {
                // A face brush type of the game's: where its Rust registers it.
                await openFaceType(editor, message.kind.slice("type:".length), log);
              } else if (editor && typeof message.kind === "string") {
                await openDefinition(editor, message.kind, typeof message.set === "string" ? message.set : null, log);
              }
              return;
            case "assign": {
              if (typeof message.kind !== "string") return;
              const digit = typeof message.digit === "string" ? message.digit : null;
              keys = palette.assignKey(keys, message.kind, digit);
              await context.workspaceState.update(KEYS, keys);
              sceneEditor.setPaletteKeys(keys);
              send();
              return;
            }
          }
        });
      },
    }),
    sceneEditor.onDidChange(send),
  );
}

/**
 * Open where brush `kind` (of set `set`) is defined: a content set's
 * generator file at its tile, else the Rust that registers it.
 * @param {{ projectDir: string, contentRoot: string }} editor @param {string} kind @param {string | null} set
 * @param {vscode.OutputChannel} log
 */
async function openDefinition(editor, kind, set, log) {
  const at = async (/** @type {vscode.Uri} */ uri, /** @type {number} */ line, /** @type {number} */ column = 0) => {
    const position = new vscode.Position(Math.max(line, 0), column);
    await vscode.window.showTextDocument(uri, { selection: new vscode.Range(position, position), preview: false });
  };
  const source = palette.contentSet(set);
  if (source) {
    // Its generator's graph in the inspector: the set's output, its
    // tileset node and the brush's tile selected (Properties shown).
    const file = path.join(editor.contentRoot, ...source.file.split("/"));
    try {
      const text = (await vscode.workspace.fs.readFile(vscode.Uri.file(file))).toString();
      const tile = palette.brushTile(text, source.generator, kind);
      await inspector.goToTile(editor.projectDir, editor.contentRel, source.output ? `${source.file}#${source.output}` : source.file, tile);
    } catch (err) {
      log.appendLine(`palette: couldn't open ${file}: ${err}`);
      vscode.window.showWarningMessage(`Couldn't open ${source.file}, where brush \`${kind}\` is defined.`);
    }
    return;
  }
  // Registered in Rust: the project's crates (not okami's, nor what's
  // built), each pattern through every file before the next.
  const base = vscode.Uri.file(editor.projectDir);
  const files = await vscode.workspace.findFiles(
    new vscode.RelativePattern(base, "**/*.rs"),
    new vscode.RelativePattern(base, "{.okami,target,**/target,**/node_modules}/**"),
  );
  files.sort((a, b) => a.fsPath.localeCompare(b.fsPath));
  const texts = await Promise.all(files.map(async (uri) => ({ uri, text: (await vscode.workspace.fs.readFile(uri)).toString() })));
  for (const pattern of palette.rustBrushPatterns(kind)) {
    for (const { uri, text } of texts) {
      const match = pattern.exec(text);
      if (!match) continue;
      const quote = match.index + match[0].indexOf(`"${kind}"`);
      const before = text.slice(0, Math.max(quote, match.index)).split("\n");
      await at(uri, before.length - 1, before[before.length - 1].length);
      return;
    }
  }
  vscode.window.showInformationMessage(`Brush \`${kind}\`: no definition found in the project's Rust.`);
}

/**
 * Open where the game registers face brush type `name`
 * (`face_brush_type::<..>("name"`), searching the project's Rust.
 * @param {{ projectDir: string }} editor @param {string} name @param {vscode.OutputChannel} log
 */
async function openFaceType(editor, name, log) {
  const base = vscode.Uri.file(editor.projectDir);
  const files = await vscode.workspace.findFiles(
    new vscode.RelativePattern(base, "**/*.rs"),
    new vscode.RelativePattern(base, "{.okami,target,**/target,**/node_modules}/**"),
  );
  const pattern = palette.rustFaceTypePattern(name);
  for (const uri of files.sort((a, b) => a.fsPath.localeCompare(b.fsPath))) {
    const text = (await vscode.workspace.fs.readFile(uri)).toString();
    const match = pattern.exec(text);
    if (!match) continue;
    const before = text.slice(0, match.index + match[0].indexOf(`"${name}"`)).split("\n");
    const position = new vscode.Position(before.length - 1, before[before.length - 1].length);
    await vscode.window.showTextDocument(uri, { selection: new vscode.Range(position, position), preview: false });
    return;
  }
  log.appendLine(`palette: face brush type ${name}: not found in the project's Rust`);
  vscode.window.showInformationMessage(`Face brush \`${name}\`: no definition found in the project's Rust.`);
}

/** @param {vscode.Webview} webview @param {vscode.Uri} media */
function html(webview, media) {
  const nonce = crypto.randomBytes(16).toString("base64");
  const script = webview.asWebviewUri(vscode.Uri.joinPath(media, "palette.js"));
  const csp = [
    "default-src 'none'",
    `script-src 'nonce-${nonce}' ${webview.cspSource}`,
    "style-src 'unsafe-inline'",
    `img-src ${webview.cspSource} data:`,
  ].join("; ");
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
  body { margin: 0; padding: 6px; font-family: var(--vscode-font-family); font-size: var(--vscode-font-size);
         color: var(--vscode-foreground); }
  #tiles .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(44px, 1fr)); gap: 4px; }
  .tile { position: relative; display: flex; flex-direction: column; align-items: center; gap: 2px; padding: 3px;
          border: 1px solid transparent; border-radius: 3px; background: none; color: inherit; font: inherit; cursor: pointer; }
  .tile:hover, .tile:focus { background: var(--vscode-list-hoverBackground); outline: none; }
  .tile.current { border-color: var(--vscode-focusBorder); background: var(--vscode-list-activeSelectionBackground); }
  .picture { width: 32px; height: 32px; border-radius: 3px; background-repeat: no-repeat;
             background-color: var(--vscode-editorWidget-background); display: flex; align-items: center; justify-content: center;
             font-size: 14px; }
  .key { position: absolute; top: 1px; right: 1px; min-width: 12px; padding: 0 3px; border-radius: 6px; text-align: center;
         background: var(--vscode-badge-background); color: var(--vscode-badge-foreground); font-size: 9px; line-height: 12px; }
  .picture.plain { opacity: 0.75; }
  .name { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 10px; opacity: 0.85; }
  .set { margin: 6px 0 3px; font-size: 11px; opacity: 0.7; }
  .set:first-child { margin-top: 0; }
  #empty { opacity: 0.7; padding: 4px; line-height: 1.4; }
</style>
</head>
<body>
<div id="tiles"></div>
<div id="empty"></div>
<script nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}

module.exports = { register };
