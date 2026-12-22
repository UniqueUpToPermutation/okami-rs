// @ts-check
// The Brush Palette view (in the okami sidebar): the brush types of the scene
// editor last active that have an icon (`BrushIcon`, given at
// registration in Rust), as tiles. A click paints with one (the editor
// turns to painting); hovering one and pressing 1–9 gives it that number
// key, which picks it in the viewport while painting (again, or
// Backspace: no key). The keys are the workspace's, for every scene.
"use strict";

const vscode = require("vscode");
const crypto = require("crypto");
const sceneEditor = require("./sceneEditor");
const palette = require("./palette");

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

  const send = () => {
    if (!shown || !ready) return;
    const editor = sceneEditor.currentEditor();
    const webview = shown.webview;
    if (!editor) {
      webview.postMessage({ type: "palette", items: [], empty: "Open a scene to see its brushes." });
      return;
    }
    const items = palette.paletteItems(editor, keys, (file) => webview.asWebviewUri(vscode.Uri.file(file)).toString());
    const tiles = items.map((item) => ({ ...item, style: palette.partStyle(item.part) }));
    const empty = tiles.length
      ? null
      : "None of the game's brush types has an icon. Give one when registering it: game.voxel_brush(…).icon(BrushIcon::image(\"icons.png\")).";
    webview.postMessage({ type: "palette", items: tiles, empty });
  };

  context.subscriptions.push(
    vscode.window.registerWebviewViewProvider(VIEW, {
      resolveWebviewView(view) {
        shown = view;
        ready = false;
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
              send();
              return;
            case "pick":
              if (editor && typeof message.kind === "string") editor.pickKind(message.kind);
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
  void log;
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
  #tiles { display: grid; grid-template-columns: repeat(auto-fill, minmax(44px, 1fr)); gap: 4px; }
  .tile { position: relative; display: flex; flex-direction: column; align-items: center; gap: 2px; padding: 3px;
          border: 1px solid transparent; border-radius: 3px; background: none; color: inherit; font: inherit; cursor: pointer; }
  .tile:hover, .tile:focus { background: var(--vscode-list-hoverBackground); outline: none; }
  .tile.current { border-color: var(--vscode-focusBorder); background: var(--vscode-list-activeSelectionBackground); }
  .picture { width: 32px; height: 32px; border-radius: 3px; background-repeat: no-repeat;
             background-color: var(--vscode-editorWidget-background); display: flex; align-items: center; justify-content: center;
             font-size: 14px; }
  .name { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 10px; opacity: 0.85; }
  .key { position: absolute; top: 1px; right: 1px; min-width: 12px; padding: 0 3px; border-radius: 6px; text-align: center;
         background: var(--vscode-badge-background); color: var(--vscode-badge-foreground); font-size: 9px; line-height: 12px; }
  #empty { opacity: 0.7; padding: 4px; line-height: 1.4; }
  #hint { opacity: 0.6; margin-top: 8px; line-height: 1.4; font-size: 11px; }
</style>
</head>
<body>
<div id="tiles"></div>
<div id="empty"></div>
<div id="hint">Click a brush to paint with it. Then, with the pointer over a brush, press 1–9 to give it that key (in the scene's viewport the key picks it); the same digit or Backspace takes it away.</div>
<script nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}

module.exports = { register };
