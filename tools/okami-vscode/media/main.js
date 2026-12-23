// @ts-check
// Runs in the webview: loads the WebAssembly app (crates/okami-webview:
// the graph viewer, the content browser, the Properties view or the
// material inspector, as <body data-app> says) and
// relays messages between it and the extension.
// Messages travel as JSON strings into Rust, and as objects to VS Code.

import init, { OkamiView } from "./webview/okami_webview.js";
import { ScreenPoints } from "./screenPoints.js";

// @ts-ignore: provided by VS Code inside webviews.
const vscode = acquireVsCodeApi();
/** @type {string[]} messages that arrive before the viewer is up */
const queue = [];
/** @type {OkamiView | null} */
let view = null;

/** The content folder this content browser shows (the extension's key for it): carried by drags out of it. */
let dragRoot = "";

window.addEventListener("message", (event) => {
  if (event.data && event.data.type === "drag_root") dragRoot = String(event.data.root || "");
  if (event.data && event.data.type === "asset_drag") return; // acceptAssetDrops' own
  const json = JSON.stringify(event.data);
  if (view) {
    view.receive(json);
  } else {
    queue.push(json);
  }
});

function fail(message) {
  const box = document.getElementById("error");
  if (box) {
    box.style.display = "block";
    box.textContent = `The okami view failed: ${message}`;
  }
  vscode.postMessage({ type: "error", message: String(message) });
}

try {
  await init();
  const viewer = new OkamiView();
  const canvas = /** @type {HTMLCanvasElement} */ (document.getElementById("canvas"));
  const app = document.body.dataset.app || "graph";
  await viewer.start(canvas, (json) => vscode.postMessage(JSON.parse(json)), app);
  view = viewer;
  for (const json of queue.splice(0)) {
    viewer.receive(json);
  }
  vscode.postMessage({ type: "ready" });
  if (app === "content") acceptDrops(viewer, canvas);
  // The Scenes view (the content browser, scenes only) doesn't import, but
  // its tiles drag onto the scene editor as any content tile does.
  if (app === "content" || app === "scenes") offerDrags(viewer, canvas);
  if (app === "properties") acceptAssetDrops(viewer, canvas);
  // eframe catches panics in the app; surface them.
  setInterval(() => {
    const panic = viewer.panic_message();
    if (panic) fail(panic);
  }, 2000);
} catch (err) {
  fail(err);
}

// ---- drag and drop into the content browser ----------------------------------------
//
// Handled here rather than by eframe, whose drop support reads single files
// only: folders need the browser's FileSystemEntry API. The Rust side says
// where a drop lands (`drop_target`: the folder tile under the pointer, or
// the folder shown) and highlights it while dragging (`drag_hover`). Drags
// from VS Code's Explorer carry file URIs, which the extension copies;
// drags from the OS are read here and sent as base64. VS Code only lets
// drops into a webview through while Shift is held.

/** A content browser's file, dragged out: JSON `{ root, path, kind }`. */
const ASSET_MIME = "application/x-okami-asset";

/** @param {HTMLCanvasElement} canvas @param {MouseEvent} e @returns {[number, number]} */
function canvasPoint(canvas, e) {
  const r = canvas.getBoundingClientRect();
  return [e.clientX - r.left, e.clientY - r.top];
}

/** Whether a drag carries a content browser's file. @param {DragEvent} e */
const isAssetDrag = (e) => !!e.dataTransfer && [...e.dataTransfer.types].includes(ASSET_MIME);

// ---- drags out of the content browser -------------------------------------------------
//
// A tile (the app's `drag_source`) can be dragged onto the scene editor's
// viewport or an asset field in the Properties view. Those are other
// webviews, and Chromium won't deliver a drag between cross-site frames
// (every webview is its own site), so this isn't a native drag: the press
// keeps the pointer (capture), and its screen position goes, through the
// extension (assetDrag.js), to the webviews that take drops; each turns it
// into its own coordinates (`ScreenPoints`).

/** @param {OkamiView} viewer @param {HTMLCanvasElement} canvas */
function offerDrags(viewer, canvas) {
  /** @type {{ path: string, kind: string, id: number, x: number, y: number } | undefined} */
  let press;
  let dragging = false;
  /** Set while egui is told the press ended (those events must reach it). */
  let releasing = false;
  /** @type {HTMLDivElement | undefined} */
  let label;
  /** @type {PointerEvent | undefined} the newest move, sent once a frame */
  let pending;
  /** @param {string} phase @param {{screenX: number, screenY: number}} at */
  const send = (phase, at) => {
    if (!press) return;
    vscode.postMessage({ type: "asset_drag", phase, x: at.screenX, y: at.screenY, root: dragRoot, path: press.path, kind: press.kind });
  };
  const finish = () => {
    if (press) {
      try {
        canvas.releasePointerCapture(press.id);
      } catch {}
    }
    press = undefined;
    dragging = false;
    pending = undefined;
    if (label) label.remove();
    label = undefined;
    document.body.style.cursor = "";
  };
  canvas.addEventListener(
    "pointerdown",
    (e) => {
      if (releasing) return;
      const at = canvasPoint(canvas, e);
      const path = e.button === 0 ? viewer.drag_source(...at) : undefined;
      press = path === undefined ? undefined : { path, kind: viewer.drag_kind(...at) || "", id: e.pointerId, x: e.clientX, y: e.clientY };
      dragging = false;
    },
    true,
  );
  window.addEventListener(
    "pointermove",
    (e) => {
      if (!press || releasing) return;
      if (!dragging) {
        if (Math.hypot(e.clientX - press.x, e.clientY - press.y) < 6) return;
        dragging = true;
        try {
          canvas.setPointerCapture(press.id);
        } catch {}
        // The press is the drag's now: let egui go, off the canvas (no click).
        releasing = true;
        const away = { bubbles: true, clientX: -10000, clientY: -10000, button: 0, buttons: 0 };
        canvas.dispatchEvent(new PointerEvent("pointerup", { ...away, pointerType: "mouse", isPrimary: true }));
        canvas.dispatchEvent(new MouseEvent("mouseleave", away));
        releasing = false;
        label = document.createElement("div");
        label.textContent = press.path.split(/[/#]/).pop() || press.path;
        label.style.cssText =
          "position:fixed;pointer-events:none;z-index:10;padding:3px 8px;border-radius:3px;font:12px sans-serif;" +
          "background:var(--vscode-editorWidget-background,#333);color:var(--vscode-foreground,#eee);" +
          "border:1px solid var(--vscode-focusBorder,#07f)";
        document.body.appendChild(label);
        document.body.style.cursor = "copy";
      }
      e.stopImmediatePropagation();
      if (label) label.style.transform = `translate(${e.clientX + 12}px, ${e.clientY + 12}px)`;
      if (!pending) requestAnimationFrame(() => pending && (send("move", pending), (pending = undefined)));
      pending = e;
    },
    true,
  );
  window.addEventListener(
    "pointerup",
    (e) => {
      if (!press || releasing) return;
      if (dragging) {
        e.stopImmediatePropagation();
        send("drop", e);
      }
      finish();
    },
    true,
  );
  const cancel = () => {
    if (dragging) send("end", { screenX: 0, screenY: 0 });
    finish();
  };
  window.addEventListener("pointercancel", () => !releasing && cancel(), true);
  window.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && dragging) cancel();
  });
  window.addEventListener("blur", () => dragging && cancel());
}

// ---- drops on the Properties view's asset fields --------------------------------------

/** @param {OkamiView} viewer @param {HTMLCanvasElement} canvas */
function acceptAssetDrops(viewer, canvas) {
  const screen = new ScreenPoints();
  window.addEventListener("message", (event) => {
    const m = event.data;
    if (!m || m.type !== "asset_drag") return;
    const client = m.phase === "end" ? undefined : screen.toClient(Number(m.x), Number(m.y));
    const inside = !!client && client[0] >= 0 && client[1] >= 0 && client[0] < window.innerWidth && client[1] < window.innerHeight;
    if (!client || !inside) {
      viewer.drag_end();
      return;
    }
    const r = canvas.getBoundingClientRect();
    const at = /** @type {[number, number]} */ ([client[0] - r.left, client[1] - r.top]);
    if (m.phase === "move") {
      viewer.drag_hover(...at);
      return;
    }
    const zone = viewer.drop_target(...at);
    viewer.drag_end();
    if (zone !== undefined) {
      viewer.receive(JSON.stringify({ type: "asset_drop", zone, path: String(m.path), root: String(m.root) }));
    }
  });
}

/** Dropped files from the OS are sent through postMessage: keep it sane. */
const MAX_DROP_BYTES = 512 * 1024 * 1024;

/** @param {OkamiView} viewer @param {HTMLCanvasElement} canvas */
function acceptDrops(viewer, canvas) {
  /** @param {DragEvent} e @returns {[number, number]} */
  const at = (e) => {
    const r = canvas.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  };
  // Capture: before eframe's own canvas handlers.
  window.addEventListener(
    "dragover",
    (e) => {
      e.preventDefault();
      e.stopPropagation();
      // Its own files dragged (to an asset field elsewhere) don't import here.
      if (isAssetDrag(e)) {
        if (e.dataTransfer) e.dataTransfer.dropEffect = "none";
        return;
      }
      if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
      viewer.drag_hover(...at(e));
    },
    true,
  );
  window.addEventListener(
    "dragleave",
    (e) => {
      // Leaving the page (not just moving between elements in it).
      if (!e.relatedTarget) viewer.drag_end();
    },
    true,
  );
  window.addEventListener(
    "drop",
    (e) => {
      e.preventDefault();
      e.stopPropagation();
      const target = viewer.drop_target(...at(e));
      viewer.drag_end();
      if (target === undefined || !e.dataTransfer || isAssetDrag(e)) return;
      // From VS Code's Explorer (or anything else that gives file URIs).
      const uriList = e.dataTransfer.getData("application/vnd.code.uri-list") || e.dataTransfer.getData("text/uri-list");
      const uris = uriList
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter((line) => line && !line.startsWith("#") && line.startsWith("file:"));
      if (uris.length) {
        vscode.postMessage({ type: "import", target, uris });
        return;
      }
      // From the OS: the entries must be taken now, while the event lasts.
      const entries = [...e.dataTransfer.items]
        .map((item) => (item.webkitGetAsEntry ? item.webkitGetAsEntry() : null))
        .filter((entry) => entry !== null);
      readEntries(/** @type {FileSystemEntry[]} */ (entries)).then(
        (files) => files.length && vscode.postMessage({ type: "import", target, files }),
        (err) => vscode.postMessage({ type: "error", message: `drop: ${err.message || err}` }),
      );
    },
    true,
  );
}

/**
 * Every file and folder under `entries`, as `{ path, data (base64) }` or
 * `{ path, dir: true }`, paths starting with the dropped item's name.
 * Hidden files are skipped.
 * @param {FileSystemEntry[]} entries
 */
async function readEntries(entries) {
  /** @type {{ path: string, data?: string, dir?: boolean }[]} */
  const out = [];
  let total = 0;
  /** @param {FileSystemEntry} entry @param {string} prefix */
  const visit = async (entry, prefix) => {
    if (entry.name.startsWith(".")) return;
    const path = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isFile) {
      const file = await new Promise((resolve, reject) => /** @type {FileSystemFileEntry} */ (entry).file(resolve, reject));
      total += file.size;
      if (total > MAX_DROP_BYTES) throw new Error(`too much at once (over ${MAX_DROP_BYTES / 1024 / 1024} MB): copy it in a part at a time, or drag it from VS Code's Explorer`);
      out.push({ path, data: toBase64(new Uint8Array(await file.arrayBuffer())) });
    } else if (entry.isDirectory) {
      out.push({ path, dir: true });
      const reader = /** @type {FileSystemDirectoryEntry} */ (entry).createReader();
      // readEntries returns a batch at a time, until an empty one.
      for (;;) {
        const batch = await new Promise((resolve, reject) => reader.readEntries(resolve, reject));
        if (!batch.length) break;
        for (const child of batch) await visit(child, path);
      }
    }
  };
  for (const entry of entries) await visit(entry, "");
  return out;
}

/** @param {Uint8Array} bytes */
function toBase64(bytes) {
  let binary = "";
  // In chunks: String.fromCharCode takes only so many arguments.
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}
