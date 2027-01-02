// @ts-check
// The HTML page of the extension's WebAssembly webviews (the compute graph,
// the content browser, the Properties view, the material inspector and the
// Timeline): one canvas, media/main.js, a strict CSP.
"use strict";

const vscode = require("vscode");
const crypto = require("crypto");
const fs = require("fs");
const path = require("path");

/**
 * The page of a webview running okami-webview (WebAssembly): `app` picks
 * which UI (`"graph"`: the compute graph; `"content"`: the content
 * browser; `"properties"`: the Properties view; `"material"`: the material
 * inspector; `"timeline"`: the Timeline; `"machines"`: the State Machines view; `"behaviours"`: the Behaviours view; `"animation_tree"`: the Animation Tree editor; see crates/okami-webview/src/lib.rs).
 * @param {vscode.Webview} webview @param {vscode.Uri} media @param {"graph" | "content" | "scenes" | "properties" | "material" | "timeline" | "machines" | "behaviours" | "animation_tree"} app
 */
function webviewHtml(webview, media, app) {
  const built = fs.existsSync(path.join(media.fsPath, "webview", "okami_webview_bg.wasm"));
  const nonce = crypto.randomBytes(16).toString("base64");
  const main = webview.asWebviewUri(vscode.Uri.joinPath(media, "main.js"));
  // 'wasm-unsafe-eval' lets the page compile WebAssembly; nothing else is
  // loosened. connect-src lets the generated loader fetch the .wasm file.
  const csp = [
    "default-src 'none'",
    `script-src 'nonce-${nonce}' ${webview.cspSource} 'wasm-unsafe-eval'`,
    `connect-src ${webview.cspSource}`,
    `style-src 'unsafe-inline'`,
    `img-src ${webview.cspSource} data:`,
  ].join("; ");
  const body = built
    ? `<canvas id="canvas"></canvas><div id="error"></div>
       <script type="module" nonce="${nonce}" src="${main}"></script>`
    : `<div id="error" style="display:block">The okami view isn't built yet. In the okami repository, run
       <pre>cargo xtask webview</pre> then close and reopen this tab.</div>`;
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
  html, body { margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; background: #1b1b1b; }
  canvas { position: absolute; inset: 0; width: 100%; height: 100%; outline: none; }
  #error { display: none; position: absolute; inset: 0; padding: 2em; color: var(--vscode-foreground);
           font-family: var(--vscode-font-family); background: var(--vscode-editor-background); }
</style>
</head>
<body data-app="${app}">${body}</body>
</html>`;
}

module.exports = { webviewHtml };
