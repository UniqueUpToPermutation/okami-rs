// @ts-check
// The scene editor's page (sceneEditor.js makes it): the helper's frames in
// an image filling the tab; the tab's size, and what the pointer does over
// it, sent back as the helper's commands (crates/okami-protocol/src/scene.rs).
// Plain script, no WebAssembly: the tree and the properties are VS Code's
// own views.
"use strict";
import { ICONS } from "./menuIcons.js";
import { ScreenPoints } from "./screenPoints.js";
import { shortcutsHtml } from "./shortcuts.js";

// @ts-ignore: given by VS Code to webviews
const vscode = acquireVsCodeApi();
const view = /** @type {HTMLImageElement} */ (document.getElementById("view"));
const viewport = /** @type {HTMLElement} */ (document.getElementById("viewport"));
const status = /** @type {HTMLElement} */ (document.getElementById("status"));
const restart = /** @type {HTMLButtonElement} */ (document.getElementById("restart"));
const home = /** @type {HTMLButtonElement} */ (document.getElementById("home"));
const through = /** @type {HTMLButtonElement} */ (document.getElementById("through"));
const play = /** @type {HTMLButtonElement} */ (document.getElementById("play"));
const modes = /** @type {HTMLElement} */ (document.getElementById("modes"));
const snapBar = /** @type {HTMLElement} */ (document.getElementById("snap"));
const sidesBar = /** @type {HTMLElement} */ (document.getElementById("sides"));

/** Show the Play button as playing (a stop square) or not (a triangle); editing tools off while it plays. */
function showPlaying(/** @type {boolean} */ on) {
  play.classList.toggle("on", on);
  play.innerHTML = decodeURIComponent((on ? play.dataset.stop : play.dataset.play) || "");
  play.title = on ? "Stop: the scene as the file has it again, to edit" : "Play the scene as the game would (its behaviours, animations and the game's blocks); edits wait until it stops";
  play.setAttribute("aria-label", on ? "Stop" : "Play");
  for (const bar of [modes, snapBar, sidesBar]) bar.classList.toggle("locked", on);
  showBrushTools();
  showLook();
}

/** @param {any} command */
const send = (command) => vscode.postMessage({ type: "command", command });

/** The last frame's size, in its pixels. */
let frame = { width: 0, height: 0 };

const spinner = /** @type {HTMLElement} */ (document.getElementById("spinner"));
/**
 * The status over the viewport: none (`text` empty: frames are coming), on
 * its way (a spinner and `text`), or the helper `stopped` (why, and Restart).
 * @param {string} text @param {boolean} [stopped]
 */
function showStatus(text, stopped = false) {
  status.textContent = text;
  status.style.display = text ? "block" : "none";
  spinner.style.display = text && !stopped ? "block" : "none";
  restart.style.display = stopped ? "inline-block" : "none";
}

window.addEventListener("message", (e) => {
  const message = e.data;
  if (!message || message.type !== "event" || !message.event) return;
  const event = message.event;
  switch (event.type) {
    case "starting":
      // The helper starting (the first time, cargo builds it).
      showStatus("Starting…");
      return;
    case "brush_sets":
      // Content brushes (the painted grid's sets, loaded): painted as the
      // game's types are.
      if (Array.isArray(event.sets)) {
        setKinds([...new Set([...kinds, ...event.sets.flatMap((/** @type {any} */ s) => (s && Array.isArray(s.kinds) ? s.kinds : []))])]);
        setMode(mode);
      }
      return;
    case "ready":
      showStatus("Loading the scene…");
      sendSize(true);
      setKinds(event.voxel_kinds);
      setMode(mode);
      setSnap(snap);
      setController(flying.controller, false);
      setLook(look);
      return;
    case "frame":
      frame = { width: event.width, height: event.height };
      view.src = `data:image/jpeg;base64,${event.jpeg}`;
      if (status.textContent && restart.style.display === "none") showStatus("");
      // Taken: the next may come (at most two are on their way).
      send({ type: "frame" });
      return;
    case "capture":
      setCapture(!!event.on);
      return;
    // "loaded" and "error": the extension's (errors are notifications).
    case "playing":
      if (!event.on) setCapture(false);
      endFlight();
      showPlaying(!!event.on);
      return;
    case "camera":
      // The helper's view: through the scene's camera, or not; and
      // whether the scene has one (else the button can't be pressed).
      // (`entity`: the camera the Timeline put it through, moved with the view.)
      through.classList.toggle("on", !!event.through || Number.isInteger(event.entity));
      through.disabled = !event.available;
      flatView = !!event.flat;
      if (flatView) endFlight();
      showController();
      through.title = Number.isInteger(event.entity)
        ? "The view is through a camera, from the Timeline: moving the view moves it, a key where the playhead is. Click to go back to the editor's own view"
        : event.available
        ? "Look through the scene's camera, at the playhead (turning the view leaves it; while playing, the mouse is then the game's)"
        : "The scene has no camera to look through";
      return;
    case "fly_speed":
      if (!takesSpeed || !(event.speed > 0)) return;
      takesSpeed = false;
      setFlying({ speed: event.speed }, false);
      if (inFlight) sendFlight();
      return;
    case "tool_refused":
      showToolNote(typeof event.message === "string" ? event.message : "");
      return;
    case "transforming":
      // It's over, or there was nothing to transform (the helper told too: it may be over only here).
      if (!event.on && keyed) endKeyed("cancel");
      return;
    case "stopped":
      keyed = null;
      endFlight();
      showKeyed();
      setCapture(false);
      showPlaying(false);
      through.classList.remove("on");
      through.disabled = true;
      showStatus(event.message ? `The helper stopped:\n${event.message}` : "The helper stopped.", true);
      return;
  }
});

// ---- size -----------------------------------------------------------------------------

/** @type {number | undefined} */
let resizeTimer;
/** @type {string} */
let lastSize = "";
/** The viewport's size in device pixels, to the helper (`force`: even if unchanged). */
function sendSize(force = false) {
  const scale = window.devicePixelRatio || 1;
  const width = Math.max(1, Math.round(viewport.clientWidth * scale));
  const height = Math.max(1, Math.round(viewport.clientHeight * scale));
  const size = `${width}x${height}`;
  if (!force && size === lastSize) return;
  lastSize = size;
  send({ type: "resize", width, height });
}
new ResizeObserver(() => {
  clearTimeout(resizeTimer);
  resizeTimer = setTimeout(() => sendSize(), 80);
}).observe(viewport);

// ---- the pointer ----------------------------------------------------------------------

/** @param {MouseEvent} e: where, in the frame's pixels. */
function at(e) {
  const rect = view.getBoundingClientRect();
  const width = rect.width || 1;
  const height = rect.height || 1;
  return { x: ((e.clientX - rect.left) / width) * frame.width, y: ((e.clientY - rect.top) / height) * frame.height };
}

const BUTTONS = ["left", "middle", "right"];
/** Space held over the viewport: a drag pans (a 2D scene's view: with the left button). */
let spaceHeld = false;
/** @param {string} kind @param {PointerEvent | MouseEvent} e @param {object} [more] */
function pointer(kind, e, more = {}) {
  const { x, y } = at(e);
  const ctrl = e.ctrlKey || e.metaKey;
  if (ctrl !== erasing) showPaintMode(ctrl);
  send({ type: "pointer", kind, x, y, button: BUTTONS[e.button] || "left", shift: e.shiftKey, ctrl, space: spaceHeld, alt: e.altKey, ...more });
}

// ---- the cursor, the played game's --------------------------------------------------
//
// A game that asks for it (a first person camera: the helper's `capture`)
// gets the cursor at a click in the viewport: hidden and held (the page's
// Pointer Lock, which wants a click), the mouse sent as how far it moved.
// Escape gives it back (the browser's own doing: no key comes); a click
// captures it again.

/** The played game wants the cursor. */
let wantsCursor = false;
const captureHint = document.createElement("div");
captureHint.className = "capture-hint";
document.body.appendChild(captureHint);
const captured = () => document.pointerLockElement === viewport;
function showCaptureHint() {
  captureHint.style.display = wantsCursor && !captured() ? "block" : "none";
  captureHint.textContent = "Click to play with the mouse (Esc gives it back)";
}
/** @param {boolean} on */
function setCapture(on) {
  wantsCursor = on;
  if (!on && captured()) document.exitPointerLock();
  showCaptureHint();
}
document.addEventListener("pointerlockchange", showCaptureHint);
/**
 * Take the cursor (the browser's Pointer Lock). The mouse's own movement,
 * not the pointer's sped up by the system; or that, where there's no other.
 * Refused, just after Escape: the next time may not be.
 */
function takeCursor() {
  Promise.resolve(viewport.requestPointerLock({ unadjustedMovement: true }))
    .catch((err) => (err && err.name === "NotSupportedError" ? viewport.requestPointerLock() : undefined))
    .catch(() => {});
}
/** How far the mouse moved since it was last sent. */
let motion = { dx: 0, dy: 0 };
let motionDue = false;
/** @param {PointerEvent} e */
function moveCaptured(e) {
  motion = { dx: motion.dx + e.movementX, dy: motion.dy + e.movementY };
  if (motionDue) return;
  motionDue = true;
  requestAnimationFrame(() => {
    motionDue = false;
    if (motion.dx || motion.dy) send({ type: "motion", ...motion });
    motion = { dx: 0, dy: 0 };
  });
}

// ---- flying the view ------------------------------------------------------------------
//
// With the fly camera (the button, or C), the right button held flies the
// free view: the mouse looks around, W A S D go, E and Q up and down, Shift
// faster, the wheel sets the speed. Only while it's held: the keys are the
// editor's shortcuts otherwise. It begins at a drag or one of its keys, so a
// right click still opens the menu. The helper moves the view (`fly`: which
// way, until the next one; `motion`).

const flyButton = /** @type {HTMLButtonElement} */ (document.getElementById("fly"));
/** What moves the free view (`orbit` or `fly`: the tab's, else the last one used), and how fast it flies. */
let flying = {
  controller: flyButton.dataset.controller === "fly" ? "fly" : "orbit",
  speed: 8,
  ...((vscode.getState() || {}).flying || {}),
};
/**
 * The helper's `fly_speed` (by how far what's looked at is) is taken: as it's
 * switched to, or in a new tab. Not by a page or a helper started again, which
 * keeps the speed the wheel set.
 */
let takesSpeed = !(vscode.getState() || {}).flying;
/** The view is flat (a 2D scene's): no flying. */
let flatView = false;
/** The right button is held to fly: where it went down. @type {{ x: number, y: number } | null} */
let flyPress = null;
/** It flies (moved or a key pressed since). */
let inFlight = false;
/** The cursor was captured for this flight. */
let flightCaptured = false;
/** Its keys held, by their place on the keyboard. @type {Set<string>} */
const flyHeld = new Set();
const FLY_KEYS = /** @type {Record<string, [string, number]>} */ ({
  KeyW: ["forward", 1], KeyS: ["forward", -1], KeyD: ["right", 1], KeyA: ["right", -1], KeyE: ["up", 1], KeyQ: ["up", -1],
});
const FLY_FASTER = 4;
const flyBadge = /** @type {HTMLElement} */ (document.getElementById("transform-mode"));

function sendFlight() {
  const way = /** @type {Record<string, number>} */ ({ right: 0, up: 0, forward: 0 });
  for (const key of flyHeld) if (FLY_KEYS[key]) way[FLY_KEYS[key][0]] += FLY_KEYS[key][1];
  const faster = flyHeld.has("ShiftLeft") || flyHeld.has("ShiftRight") ? FLY_FASTER : 1;
  send({ type: "fly", on: true, ...way, speed: flying.speed * faster });
  flyBadge.textContent = `Fly: ${Number((flying.speed * faster).toPrecision(2))} units/s  ·  wheel: speed  ·  ⇧ faster`;
}
/** @param {{ controller?: string, speed?: number }} next @param {boolean} [chosen] by hand: new tabs start with it */
function setFlying(next, chosen = true) {
  flying = { ...flying, ...next };
  vscode.setState({ ...(vscode.getState() || {}), flying });
  if (chosen) vscode.postMessage({ type: "camera-controller", controller: flying.controller });
}
function showController() {
  flyButton.classList.toggle("on", flying.controller === "fly" && !flatView);
  flyButton.disabled = flatView;
}
/** @param {string} controller @param {boolean} [chosen] */
function setController(controller, chosen = true) {
  endFlight();
  takesSpeed ||= chosen;
  setFlying({ controller }, chosen);
  showController();
  send({ type: "controller", controller });
}
const toggleController = () => setController(flying.controller === "fly" ? "orbit" : "fly");
/** Whether the right button pressed at `e` is for flying: over the free view. @param {PointerEvent} e */
function canFly(e) {
  if (flying.controller !== "fly" || flatView || play.classList.contains("on")) return false;
  if (!look.split) return look.side === "free";
  const { x, y } = at(e);
  return x < frame.width / 2 && y < frame.height / 2;
}
function beginFlight() {
  if (inFlight) return;
  inFlight = true;
  flightCaptured = false;
  rightPress = undefined; // not a click: no menu
  takeCursor();
  flyBadge.classList.toggle("on", true);
  sendFlight();
}
function endFlight() {
  flyPress = null;
  flyHeld.clear();
  if (!inFlight) return;
  inFlight = false;
  // (What the mouse last did, first.)
  if (motion.dx || motion.dy) send({ type: "motion", ...motion });
  motion = { dx: 0, dy: 0 };
  send({ type: "fly", on: false });
  flyBadge.classList.toggle("on", false);
  if (captured()) document.exitPointerLock();
}
/** The mouse moved with the right button held to fly. @param {PointerEvent} e */
function flyMove(e) {
  // (Another button held too: no release comes for the right one alone.)
  if (!(e.buttons & 2)) return endFlight();
  if (!inFlight) {
    if (!flyPress || Math.hypot(e.clientX - flyPress.x, e.clientY - flyPress.y) <= CLICK_SLOP) return;
    beginFlight();
  }
  moveCaptured(e);
}
document.addEventListener("pointerlockchange", () => {
  if (captured()) {
    // (Given after it was let go: given back.)
    if (inFlight) flightCaptured = true;
    else if (!wantsCursor) document.exitPointerLock();
  } else if (inFlight && flightCaptured) endFlight(); // Escape
});
document.addEventListener("visibilitychange", endFlight);
window.addEventListener("blur", endFlight);
// First of the page's keys: while the button is held, none is a shortcut.
/** @param {KeyboardEvent} e */
function flyKey(e) {
  if (!flyPress) return;
  const pressed = e.type === "keydown";
  if (pressed && (e.metaKey || e.ctrlKey || e.altKey) && !["Control", "Alt", "Meta"].includes(e.key)) return endFlight(); // VS Code's
  e.preventDefault();
  e.stopImmediatePropagation();
  if (pressed && e.key === "Escape") return endFlight();
  if (!FLY_KEYS[e.code] && !e.code.startsWith("Shift")) return;
  // (A repeat of one held since before the button was: it counts now.)
  if (flyHeld.has(e.code) === pressed) return;
  if (pressed) flyHeld.add(e.code);
  else flyHeld.delete(e.code);
  if (inFlight) sendFlight();
  else if (pressed && FLY_KEYS[e.code]) beginFlight();
}
window.addEventListener("keydown", flyKey, true);
window.addEventListener("keyup", flyKey, true);
// C: the other controller.
window.addEventListener("keydown", (e) => {
  if (e.key.toLowerCase() !== "c" || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey || e.repeat) return;
  if (e.target instanceof HTMLInputElement || flatView || play.classList.contains("on")) return;
  e.preventDefault();
  toggleController();
});
flyButton.addEventListener("click", toggleController);
setController(flying.controller, false);

/** A move waiting for the next animation frame (moves come faster than frames). */
/** @type {PointerEvent | undefined} */
let pendingMove;
/**
 * Painting, a left press that brings the page focus (from elsewhere in VS
 * Code) only focuses it: not sent, nor its drag; on release the pointer is
 * said where it is (the preview back). Its focus event can come just before
 * the press or after it: either counts.
 */
let focusPress = false;
let focusedAt = -Infinity;
const FOCUS_CLICK_MS = 150;
viewport.addEventListener("pointerdown", (e) => {
  if (wantsCursor && !captured() && e.button === 0) {
    // This click only takes the cursor: it's not the game's.
    takeCursor();
    return;
  }
  // (Held, the pointer has no place to capture.)
  if (!captured()) viewport.setPointerCapture(e.pointerId);
  const gettingFocus = !document.hasFocus() || performance.now() - focusedAt < FOCUS_CLICK_MS;
  if (brushingNow() && e.button === 0 && gettingFocus) {
    focusPress = true;
    return;
  }
  if (e.button === 2 && canFly(e)) {
    // (Where it is, first: the pane's the view's.)
    pendingMove = undefined;
    pointer("move", e);
    flyPress = { x: e.clientX, y: e.clientY };
    return;
  }
  pointer("down", e);
});
// A double-click opens the Properties view on what's selected (the first
// click picked it); a click alone doesn't. Not while playing (the game's),
// nor painting (clicks paint).
viewport.addEventListener("dblclick", (e) => {
  if (e.button !== 0 || brushingNow() || play.classList.contains("on")) return;
  vscode.postMessage({ type: "show_properties" });
});
/**
 * Painting, the page without focus (another part of VS Code has it): no
 * preview, as the keys that change it (Ctrl/Cmd) don't reach the page. The
 * pointer said to have left, once; it comes back with focus.
 */
const unfocused = () => brushingNow() && !document.hasFocus();
let leftUnfocused = false;
viewport.addEventListener("pointermove", (e) => {
  if (flyPress) return flyMove(e);
  if (captured()) return moveCaptured(e);
  if (focusPress) return;
  if (unfocused()) {
    if (!leftUnfocused) pointer("leave", e);
    leftUnfocused = true;
    return;
  }
  leftUnfocused = false;
  if (!pendingMove) {
    requestAnimationFrame(() => {
      if (pendingMove) pointer("move", pendingMove);
      pendingMove = undefined;
    });
  }
  pendingMove = e;
});
viewport.addEventListener("pointerup", (e) => {
  if (flyPress) return endFlight();
  if (focusPress && e.button === 0) {
    focusPress = false;
    pointer("move", e);
    return;
  }
  if (pendingMove) pointer("move", pendingMove);
  pendingMove = undefined;
  pointer("up", e);
});
viewport.addEventListener("pointerleave", (e) => {
  if (!flyPress && !viewport.hasPointerCapture(e.pointerId)) pointer("leave", e);
  over = undefined;
});

// Ctrl/Cmd pressed or let go with the pointer still: the pointer said again
// where it is, with the keys as they are now (the painting tool's preview
// turns to erasing and back without a move). Not while playing: the game's.
/** Where the pointer last was over the viewport. */
/** @type {{ clientX: number, clientY: number } | undefined} */
let over;
viewport.addEventListener("pointermove", (e) => (over = { clientX: e.clientX, clientY: e.clientY }));
viewport.addEventListener("pointerdown", (e) => (over = { clientX: e.clientX, clientY: e.clientY }));
/** @param {{ ctrlKey: boolean, metaKey: boolean, shiftKey: boolean }} keys */
function modifiers(keys) {
  showPaintMode(keys.ctrlKey || keys.metaKey);
  if (!over || play.classList.contains("on")) return;
  const { ctrlKey, metaKey, shiftKey } = keys;
  pointer("move", /** @type {any} */ ({ ...over, button: 0, ctrlKey, metaKey, shiftKey }));
}
for (const type of ["keydown", "keyup"]) {
  window.addEventListener(type, (e) => {
    const key = /** @type {KeyboardEvent} */ (e);
    if (["Control", "Meta", "Shift"].includes(key.key) && !key.repeat) modifiers(key);
  });
}
// Let go elsewhere (the window lost focus): none held; painting, the
// preview goes until focus comes back (then the pointer said where it is).
// Space: held while editing (not playing: then it's the game's, nor in a step box).
for (const type of ["keydown", "keyup"]) {
  window.addEventListener(type, (e) => {
    const key = /** @type {KeyboardEvent} */ (e);
    if (key.code !== "Space" || key.target instanceof HTMLInputElement || play.classList.contains("on")) return;
    key.preventDefault(); // no scrolling, no pressing a focused button
    spaceHeld = type === "keydown";
  });
}
window.addEventListener("blur", () => {
  spaceHeld = false;
  if (brushingNow() && over) {
    showPaintMode(false);
    pointer("leave", /** @type {any} */ ({ ...over, button: 0, ctrlKey: false, metaKey: false, shiftKey: false }));
    leftUnfocused = true;
    return;
  }
  modifiers({ ctrlKey: false, metaKey: false, shiftKey: false });
});
window.addEventListener("focus", () => {
  focusedAt = performance.now();
  leftUnfocused = false;
  modifiers({ ctrlKey: false, metaKey: false, shiftKey: false });
});
viewport.addEventListener(
  "wheel",
  (e) => {
    e.preventDefault();
    // In lines: pixels (most mice and trackpads) as about 100 a line.
    const lines = e.deltaMode === 1 ? e.deltaY : e.deltaY / 100;
    if (flyPress) {
      takesSpeed = false; // the hand's, from now on
      setFlying({ speed: Math.min(1000, Math.max(0.1, flying.speed * 1.15 ** -lines)) }, false);
      if (inFlight) sendFlight();
      return;
    }
    pointer("wheel", e, { delta: lines });
  },
  { passive: false },
);
viewport.addEventListener("contextmenu", (e) => e.preventDefault());

// ---- assets dropped from the content browser ------------------------------------------
//
// A content browser's tile dragged here (media/main.js: `{ root, path,
// kind }`): a scene or mesh is placed where it's dropped, a material put on
// what's under the pointer. The extension asks the helper where that is.

// Not a native drag: Chromium won't deliver one between webviews (cross-site
// frames). The content browser keeps the pointer and its screen position
// comes through the extension (`asset_drag`: move, drop, end).
const screen = new ScreenPoints();
const dropLabel = document.createElement("div");
dropLabel.className = "drop-label";
document.body.appendChild(dropLabel);
const endDrop = () => {
  viewport.classList.remove("dropping");
  dropLabel.style.display = "none";
};
window.addEventListener("message", (e) => {
  const m = e.data;
  if (!m || m.type !== "asset_drag") return;
  const client = m.phase === "end" ? undefined : screen.toClient(Number(m.x), Number(m.y));
  const rect = viewport.getBoundingClientRect();
  const inside = !!client && client[0] >= rect.left && client[0] < rect.right && client[1] >= rect.top && client[1] < rect.bottom;
  if (!client || !inside) return endDrop();
  if (m.phase === "move") {
    viewport.classList.add("dropping");
    dropLabel.textContent = String(m.path).split(/[/#]/).pop() || "";
    dropLabel.style.display = "block";
    dropLabel.style.transform = `translate(${client[0] + 12}px, ${client[1] + 12}px)`;
    return;
  }
  endDrop();
  vscode.postMessage({ type: "asset_drop", root: String(m.root), path: String(m.path), kind: String(m.kind || ""), ...at({ clientX: client[0], clientY: client[1] }) });
});
view.addEventListener("dragstart", (e) => e.preventDefault());

// ---- the gizmo's mode -----------------------------------------------------------------

const MODES = ["translate", "rotate", "scale"];
/** What the gizmo does: kept across the page's reloads. */
let mode = (vscode.getState() || {}).mode || "translate";
if (!MODES.includes(mode)) mode = "translate"; // `paint`, from before brush mode
/** @param {string} next */
function setMode(next) {
  if (!MODES.includes(next)) return;
  mode = next;
  vscode.setState({ ...(vscode.getState() || {}), mode });
  for (const button of document.querySelectorAll("#modes button")) {
    const m = /** @type {HTMLElement} */ (button).dataset.mode;
    if (m !== "paint") button.classList.toggle("on", m === mode);
  }
  send({ type: "gizmo", mode });
}

// ---- brush mode -------------------------------------------------------------------------
//
// B, or the brush button: on or off, apart from the gizmo's mode. It works on
// the selected brush base (the helper's `paint_sets`' `base`, through
// `paint-allowed`): a grid selected, the painting tool; nothing, clicks select.

/** Brush mode on: kept across the page's reloads. */
let brush = !!(vscode.getState() || {}).brush || (vscode.getState() || {}).mode === "paint";
/** What brush mode works on (`voxels`, `pixels`, `csg`, `mesh`, `terrain`; null: nothing selected for it). @type {string | null} */
let brushBase = null;
/** Whether clicks paint now: brush mode on, a grid selected, not playing (a CSG object: the gizmo edits it, clicks select). */
const paintingNow = () => brush && (brushBase === "voxels" || brushBase === "pixels") && !play.classList.contains("on");
/** Whether a left drag sculpts now: brush mode on, a terrain selected, not playing. */
const sculptingNow = () => brush && brushBase === "terrain" && !play.classList.contains("on");
/** Whether a left press is a brush's. */
const brushingNow = () => paintingNow() || sculptingNow();
/** @param {boolean} on */
function setBrush(on) {
  brush = on;
  vscode.setState({ ...(vscode.getState() || {}), brush });
  const button = document.querySelector('#modes button[data-mode="paint"]');
  if (button) button.classList.toggle("on", brush);
  send({ type: "brush", on: brush });
  if (brush) sendPaint();
  showBrushTools();
}
/** Whether brush mode has anything to work on: the game's brush types, or a CSG object, a mesh or a terrain selected. */
const canBrush = () => kinds.length > 0 || brushBase === "csg" || brushBase === "mesh" || brushBase === "terrain";
/** B or the brush button: brush mode on or off. */
function toggleBrush() {
  setBrush(!brush && canBrush());
}
/** The brush button: there only when brush mode can be turned on, or off. */
function showBrushButton() {
  document.querySelector('#modes button[data-mode="paint"]')?.classList.toggle("none", !brush && !canBrush());
}
/** The painting tools and the badge: only while clicks paint; a CSG object's or a mesh's modes while brush mode is on it. */
function showBrushTools() {
  paintTools.classList.toggle("on", paintingNow());
  csgTools.classList.toggle("on", csgNow() && brushBase === "csg");
  meshTools.classList.toggle("on", csgNow() && brushBase === "mesh");
  sculptTools.classList.toggle("on", sculptingNow());
  showBrushButton();
  showPaintMode();
  showElementTools();
}

// ---- geometry editing's modes -----------------------------------------------------------
//
// Brush mode on a CSG object: object mode (clicks select primitives, the
// gizmo moves them), face mode (a press picks a face, its drag pushes it;
// 1–9 finish it with the palette's brush of that number) or vertex mode
// (a click picks a vertex, else an edge; a left drag a box of vertices;
// X-ray, X: every vertex, seen or not). On a mesh of its own (points,
// edges, faces; in no CSG object): object mode, or its points, its edges or
// its faces, each alone; a mode it has nothing for can't be chosen. The
// toolbar's buttons, or Tab, cycle.

const csgTools = /** @type {HTMLElement} */ (document.getElementById("csg-tools"));
const meshTools = /** @type {HTMLElement} */ (document.getElementById("mesh-tools"));
const CSG_MODES = ["object", "face", "vertex"];
const MESH_MODES = ["object", "point", "edge", "face"];
/** The modes in which X-ray matters. */
const XRAY_MODES = ["vertex", "point", "edge"];
/** The mode chosen for CSG objects, and the one for meshes; X-ray (on unless turned off): kept across the page's reloads. */
let csgMode = CSG_MODES.includes((vscode.getState() || {}).csgMode) ? (vscode.getState() || {}).csgMode : "object";
let meshMode = MESH_MODES.includes((vscode.getState() || {}).meshMode) ? (vscode.getState() || {}).meshMode : "object";
let csgXray = (vscode.getState() || {}).csgXray !== false;
/** The modes the selected mesh has elements for (the helper's `paint_sets`' `modes`). */
let meshModes = MESH_MODES;
/** Whether brush mode is on a CSG object, or a mesh of its own, now (not playing). */
const csgNow = () => brush && (brushBase === "csg" || brushBase === "mesh") && !play.classList.contains("on");
/** The modes that can be chosen now. */
const editModes = () => (brushBase === "mesh" ? MESH_MODES.filter((m) => meshModes.includes(m)) : CSG_MODES);
/** The mode now: the one chosen; a mesh without such elements: its points. */
function editMode() {
  if (brushBase !== "mesh") return csgMode;
  return meshModes.includes(meshMode) ? meshMode : meshModes.includes("point") ? "point" : "object";
}
/** The `csg_edit` last sent, as JSON. */
let sentEdit = "";
/** The buttons as the mode now has them, and the helper told of it if it's another. */
function showEdit() {
  const mode = editMode();
  for (const m of CSG_MODES) document.getElementById(`csg-${m}`)?.classList.toggle("on", m === mode);
  for (const m of MESH_MODES) {
    const button = /** @type {HTMLButtonElement | null} */ (document.getElementById(`mesh-${m}`));
    if (!button) continue;
    button.classList.toggle("on", m === mode);
    button.disabled = !meshModes.includes(m);
  }
  for (const id of ["csg-xray", "mesh-xray"]) {
    const button = document.getElementById(id);
    button?.classList.toggle("on", csgXray);
    button?.classList.toggle("none", !XRAY_MODES.includes(mode));
  }
  showElementTools();
  const command = { type: "csg_edit", mode, xray: csgXray };
  const text = JSON.stringify(command);
  if (text === sentEdit) return;
  sentEdit = text;
  send(command);
}
/** @param {string} mode @param {boolean} xray */
function setCsgEdit(mode, xray = csgXray) {
  if (!editModes().includes(mode)) return;
  if (brushBase === "mesh") meshMode = mode;
  else csgMode = mode;
  csgXray = xray;
  vscode.setState({ ...(vscode.getState() || {}), csgMode, meshMode, csgXray });
  showEdit();
}
for (const m of CSG_MODES) document.getElementById(`csg-${m}`)?.addEventListener("click", () => setCsgEdit(m));
for (const m of MESH_MODES) document.getElementById(`mesh-${m}`)?.addEventListener("click", () => setCsgEdit(m));
for (const id of ["csg-xray", "mesh-xray"]) document.getElementById(id)?.addEventListener("click", () => setCsgEdit(editMode(), !csgXray));
// X: X-ray on and off, in the modes where its button shows.
window.addEventListener("keydown", (e) => {
  if (e.key.toLowerCase() !== "x" || e.ctrlKey || e.metaKey || e.altKey || e.repeat || !csgNow() || !XRAY_MODES.includes(editMode())) return;
  if (e.target instanceof HTMLInputElement) return;
  e.preventDefault();
  setCsgEdit(editMode(), !csgXray);
});
window.addEventListener("keydown", (e) => {
  if (e.key !== "Tab" || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey || !csgNow()) return;
  if (e.target instanceof HTMLInputElement) return;
  e.preventDefault();
  const modes = editModes();
  if (!e.repeat) setCsgEdit(modes[(modes.indexOf(editMode()) + 1) % modes.length]);
});
// 1, 2 and 3: a mesh's points, edges and faces, as in Blender. (A CSG
// object's face mode has its brushes on the number keys.)
window.addEventListener("keydown", (e) => {
  const next = { 1: "point", 2: "edge", 3: "face" }[e.key];
  if (!next || e.ctrlKey || e.metaKey || e.altKey || e.repeat || !csgNow() || brushBase !== "mesh") return;
  if (e.target instanceof HTMLInputElement) return;
  e.preventDefault();
  setCsgEdit(next);
});
// ---- the tools on what's selected ---------------------------------------------------------
//
// Cutting and joining the vertices, edges or faces selected, in a CSG object
// and in a mesh of its own alike: the helper does it (`mesh_tool`), selects
// what it made, or says why it can't (`tool_refused`). Each tool shows in
// the modes that select what it needs.

const elementTools = /** @type {HTMLElement} */ (document.getElementById("element-tools"));
/** Each tool's key (a capital: with Shift) and modes. @type {Record<string, { key: string, modes: string[] }>} */
const TOOLS = {
  subdivide: { key: "d", modes: ["vertex", "edge", "face"] },
  loop_cut: { key: "l", modes: ["vertex", "edge"] },
  extend: { key: "p", modes: ["point"] },
  connect: { key: "j", modes: ["vertex", "point"] },
  inset: { key: "i", modes: ["face"] },
  merge: { key: "m", modes: ["vertex", "point", "edge"] },
  dissolve: { key: "D", modes: ["vertex", "point", "edge"] },
};
/** Whether `tool` can be used now. @param {string} tool */
const toolNow = (tool) => csgNow() && TOOLS[tool].modes.includes(editMode());
function showElementTools() {
  for (const tool of Object.keys(TOOLS)) document.getElementById(`tool-${tool}`)?.classList.toggle("none", !toolNow(tool));
  elementTools.classList.toggle("on", csgNow() && editMode() !== "object");
}
const toolNote = /** @type {HTMLElement} */ (document.getElementById("tool-note"));
/** @type {ReturnType<typeof setTimeout> | undefined} */
let toolNoteGoes;
/** Why a tool did nothing, a moment (none: gone). @param {string} [message] */
function showToolNote(message = "") {
  clearTimeout(toolNoteGoes);
  toolNote.textContent = message;
  toolNote.classList.toggle("on", !!message);
  if (message) toolNoteGoes = setTimeout(showToolNote, 4000);
}
/** @param {string} tool */
function applyTool(tool) {
  showToolNote();
  send({ type: "mesh_tool", tool });
}
for (const tool of Object.keys(TOOLS)) document.getElementById(`tool-${tool}`)?.addEventListener("click", () => toolNow(tool) && applyTool(tool));
window.addEventListener("keydown", (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey || e.repeat || e.target instanceof HTMLInputElement) return;
  // (By Shift, not by the letter's case: Caps Lock changes that.)
  const key = e.shiftKey ? e.key.toUpperCase() : e.key.toLowerCase();
  const tool = Object.keys(TOOLS).find((t) => TOOLS[t].key === key);
  if (!tool || !toolNow(tool)) return;
  e.preventDefault();
  applyTool(tool);
});

// Face mode: a number key finishes the selected face with the palette's
// brush of that number (the extension knows which).
window.addEventListener("keydown", (e) => {
  if (!/^[1-9]$/.test(e.key) || e.ctrlKey || e.metaKey || e.altKey || e.repeat || !csgNow() || brushBase !== "csg" || editMode() !== "face") return;
  if (e.target instanceof HTMLInputElement) return;
  e.preventDefault();
  vscode.postMessage({ type: "face-brush-key", digit: e.key });
});

// ---- a terrain's sculpting tools ----------------------------------------------------------
//
// Brush mode on a terrain: a left drag raises (Ctrl/Cmd: lowers), flattens,
// smooths or roughens it. The tip: the toolbar's, [ and ] its size.

const sculptTools = /** @type {HTMLElement} */ (document.getElementById("sculpt-tools"));
const SCULPT_KINDS = ["raise", "flatten", "smooth", "noise", "erode", "paint", "plant", "place"];
/** What the terrain can be painted with (`paint-allowed`'s `layers`). @type {string[]} */
let groundLayers = [];
/** What grows on it (its `plants`). @type {string[]} */
let groundPlants = [];
/** What can be placed on it (its `placed`). @type {{ number: number, name: string }[]} */
let groundPlaced = [];
/** The tool and its tip: kept across the page's reloads. */
let sculpt = { kind: "raise", radius: 8, strength: 0.5, softness: 0.7, layer: "", plant: "", brush: 0, ...((vscode.getState() || {}).sculpt || {}) };
if (!SCULPT_KINDS.includes(sculpt.kind)) sculpt.kind = "raise";
const sculptInput = (/** @type {string} */ id) => /** @type {HTMLInputElement} */ (document.getElementById(`sculpt-${id}`));
/** @param {Partial<typeof sculpt>} change */
function setSculpt(change) {
  sculpt = { ...sculpt, ...change };
  // Painting begins with the layer after the ground's own, if none of its is chosen.
  if (sculpt.kind === "paint" && groundLayers.length && !groundLayers.includes(sculpt.layer)) sculpt.layer = groundLayers[1] ?? groundLayers[0];
  if (sculpt.kind === "plant" && groundPlants.length && !groundPlants.includes(sculpt.plant)) sculpt.plant = groundPlants[0];
  if (sculpt.kind === "place" && groundPlaced.length && !groundPlaced.some((p) => p.number === sculpt.brush)) sculpt.brush = groundPlaced[0].number;
  vscode.setState({ ...(vscode.getState() || {}), sculpt });
  for (const kind of SCULPT_KINDS) document.getElementById(`sculpt-${kind}`)?.classList.toggle("on", kind === sculpt.kind);
  sculptInput("size").value = String(sculpt.radius);
  sculptInput("strength").value = String(sculpt.strength);
  sculptInput("softness").value = String(sculpt.softness);
  send({ type: "sculpt", ...sculpt });
  showPaintMode();
}
for (const kind of SCULPT_KINDS) document.getElementById(`sculpt-${kind}`)?.addEventListener("click", () => setSculpt({ kind }));
sculptInput("size").addEventListener("change", () => {
  const radius = Number(sculptInput("size").value);
  setSculpt(radius > 0 && Number.isFinite(radius) ? { radius } : {});
});
for (const what of /** @type {const} */ (["strength", "softness"])) {
  const input = sculptInput(what);
  input.addEventListener("input", () => setSculpt({ [what]: Number(input.value) }));
  // Keys are the viewport's again once it's let go.
  input.addEventListener("change", () => input.blur());
}
window.addEventListener("keydown", (e) => {
  if (!["[", "]"].includes(e.key) || e.ctrlKey || e.metaKey || !sculptingNow() || e.target instanceof HTMLInputElement) return;
  e.preventDefault();
  const radius = Math.min(1000, Math.max(0.1, sculpt.radius * (e.key === "]" ? 1.2 : 1 / 1.2)));
  setSculpt({ radius: Number(radius.toPrecision(3)) });
});

// ---- the painting tool -----------------------------------------------------------------

/** The game's voxel brush types (the helper's `ready`). */
/** @type {string[]} */
let kinds = [];
const paintTools = /** @type {HTMLElement} */ (document.getElementById("paint-tools"));
const paintReplace = /** @type {HTMLButtonElement} */ (document.getElementById("paint-replace"));
const paintRect = /** @type {HTMLButtonElement} */ (document.getElementById("paint-rect"));
/** The kind painted, whether it repaints, and what a drag paints (`free`, `rect`): kept across the page's reloads. */
let painting = { kind: "", replace: false, shape: "free", ...((vscode.getState() || {}).painting || {}) };
/** The kinds the painted grid's brush sets allow (`paint-allowed`; null: every kind). @type {string[] | null} */
let allowedKinds = null;
const paintMode = /** @type {HTMLElement} */ (document.getElementById("paint-mode"));
/** Ctrl or Cmd held, as the page last saw it. */
let erasing = false;
/** The badge saying what a click does while painting: add, replace, or (Ctrl/Cmd) erase. @param {boolean} [held] */
function showPaintMode(held = erasing) {
  erasing = held;
  const mac = /Mac/.test(navigator.platform);
  const ctrl = mac ? "⌘" : "Ctrl";
  if (sculptingNow()) {
    if (sculpt.kind === "paint") {
      const layer = held ? groundLayers[0] : sculpt.layer;
      paintMode.className = `on ${held ? "erase" : "add"}`;
      paintMode.textContent = groundLayers.length ? `Paint ${layer}  ·  ${ctrl} for ${groundLayers[0]}  ·  [ ] size` : "This terrain's material has no layers to paint";
      return;
    }
    if (sculpt.kind === "plant") {
      paintMode.className = `on ${held ? "erase" : "add"}`;
      paintMode.textContent = groundPlants.length ? `${held ? "Less" : "More"} ${sculpt.plant}  ·  ${ctrl} for ${held ? "more" : "less"}  ·  [ ] size` : "Nothing grows on this terrain (Ground Cover, in Properties)";
      return;
    }
    if (sculpt.kind === "place") {
      const name = groundPlaced.find((p) => p.number === sculpt.brush)?.name;
      paintMode.className = `on ${held ? "erase" : "add"}`;
      paintMode.textContent = name ? `${held ? "Take away" : "Place"} ${name}  ·  ${ctrl} to ${held ? "place" : "take away"}  ·  [ ] size` : "Nothing to place yet: add a prefab in the Brush Palette";
      return;
    }
    const lower = held && sculpt.kind === "raise";
    const name = lower ? "Lower" : sculpt.kind[0].toUpperCase() + sculpt.kind.slice(1);
    paintMode.className = `on ${lower ? "erase" : "add"}`;
    paintMode.textContent = `${name}  ·  ${sculpt.kind === "raise" ? `${ctrl} to lower  ·  ` : ""}[ ] size`;
    return;
  }
  const on = paintingNow();
  const what = erasing ? "erase" : painting.replace ? "replace" : "add";
  paintMode.className = on ? `on ${what}` : "";
  const names = { add: "Add", replace: "Replace", erase: "Erase" };
  const shape = painting.shape === "rect" ? " rectangle" : "";
  const height = shape ? "  ·  ⇧ while dragging: height" : "";
  const outside = what !== "erase" && !allowed(painting.kind) ? " (not in this grid's sets)" : "";
  paintMode.textContent = `${names[what]}${shape}${what === "erase" ? "" : `: ${painting.kind}${outside}`}  ·  ${ctrl} to erase${height}`;
}
function sendPaint() {
  if (!kinds.includes(painting.kind)) painting.kind = kinds[0] || "";
  paintReplace.classList.toggle("on", painting.replace);
  paintRect.classList.toggle("on", painting.shape === "rect");
  vscode.setState({ ...(vscode.getState() || {}), painting });
  if (painting.kind) send({ type: "paint", kind: painting.kind, replace: painting.replace, shape: painting.shape });
  showPaintMode();
}
/** @param {unknown} list */
function setKinds(list) {
  kinds = Array.isArray(list) ? list.filter((k) => typeof k === "string") : [];
  // (Nothing's known to be selected yet: a terrain's brush mode is B again.)
  if (brush && !canBrush()) setBrush(false);
  showBrushButton();
  showBrushTools();
}
paintRect.addEventListener("click", () => {
  painting = { ...painting, shape: painting.shape === "rect" ? "free" : "rect" };
  sendPaint();
});
paintReplace.addEventListener("click", () => {
  painting = { ...painting, replace: !painting.replace };
  sendPaint();
});
for (const button of document.querySelectorAll("#modes button")) {
  button.addEventListener("click", () => {
    const m = /** @type {HTMLElement} */ (button).dataset.mode || "";
    if (m === "paint") toggleBrush();
    else setMode(m);
  });
}
/**
 * While the scene plays, its keys are the game's: those with no Ctrl, Cmd or
 * Alt (VS Code's), and none typed in a step box; with Ctrl too once it has the
 * cursor, and Ctrl itself (crouching). Let go ones always, so a key
 * isn't left held. First, so no shortcut of the editor's below sees them.
 * @param {KeyboardEvent} e
 */
function gameKey(e) {
  if (!play.classList.contains("on") || e.target instanceof HTMLInputElement) return;
  const pressed = e.type === "keydown";
  const ctrl = e.ctrlKey && e.key !== "Control" && !captured();
  if (pressed && (ctrl || e.metaKey || e.altKey)) return;
  e.preventDefault();
  e.stopImmediatePropagation();
  send({ type: "key", key: e.code, pressed, repeat: e.repeat });
}
window.addEventListener("keydown", gameKey, true);
window.addEventListener("keyup", gameKey, true);

// ---- transforming by keys, as in Blender ------------------------------------------------
//
// G moves what's selected, R turns it, S scales it: at once, with the
// pointer, no button held. X, Y or Z: along (around) that axis; again, its
// own axis; a third time, free again; with Shift, the other two axes. A
// number: that much. A click, Enter or Space: done; a right click or
// Escape: back as it was. Another of G, R, S: that instead. The helper does
// it (`transform`, all of it said at each key).

const TRANSFORMS = /** @type {Record<string, string>} */ ({ g: "translate", r: "rotate", s: "scale" });
/** What's being done (null: nothing). `text`: the number as typed. @type {{ mode: string, axis: string | null, plane: boolean, local: boolean, text: string } | null} */
let keyed = null;
const keyedBadge = /** @type {HTMLElement} */ (document.getElementById("transform-mode"));
/** The number typed, if it's one yet. @param {string} text */
function amountOf(text) {
  const amount = /\d/.test(text) ? Number(text) : NaN;
  return Number.isFinite(amount) ? { amount } : {};
}
function showKeyed() {
  keyedBadge.classList.toggle("on", !!keyed);
  if (!keyed) return;
  const { mode, axis, plane, local, text } = keyed;
  const what = { translate: "Translate", rotate: "Rotate", scale: "Scale" }[mode];
  const along = !axis ? "" : ` ${plane && mode !== "rotate" ? ["X", "Y", "Z"].filter((a) => a !== axis.toUpperCase()).join("") : axis.toUpperCase()}${local ? " (local)" : ""}`;
  const unit = mode === "rotate" ? "°" : "";
  keyedBadge.textContent = `${what}${along}${text ? `: ${text}${unit}` : ""}`;
}
function sendKeyed() {
  if (!keyed) return;
  const { text, ...rest } = keyed;
  send({ type: "transform", phase: "hold", ...rest, ...amountOf(text) });
  showKeyed();
}
/** @param {"done" | "cancel"} phase */
function endKeyed(phase) {
  if (!keyed) return;
  // (Where the pointer is now, first.)
  if (pendingMove) pointer("move", pendingMove);
  pendingMove = undefined;
  send({ type: "transform", phase, mode: keyed.mode });
  keyed = null;
  showKeyed();
}
/** The number as `key` leaves it; null: not a key of a number's. @param {string} text @param {string} key */
function typed(text, key) {
  if (/^[0-9]$/.test(key)) return text + key;
  if (key === "." || key === ",") return text.includes(".") ? text : `${text}.`;
  if (key === "-") return text.startsWith("-") ? text.slice(1) : `-${text}`;
  return key === "Backspace" ? text.slice(0, -1) : null;
}
// First, so that no other shortcut sees its keys (X is X-ray's, numbers modes').
window.addEventListener(
  "keydown",
  (e) => {
    if (e.target instanceof HTMLInputElement || play.classList.contains("on")) return;
    const key = e.key.toLowerCase();
    if (["control", "meta", "shift", "alt"].includes(key)) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return endKeyed("cancel"); // VS Code's: undo, save...
    const mode = TRANSFORMS[key];
    if (!keyed && (!mode || e.shiftKey || e.repeat || paintingNow() || menu.classList.contains("on"))) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    if (!keyed) {
      keyed = { mode, axis: null, plane: false, local: false, text: "" };
      return sendKeyed();
    }
    if (key === "enter" || key === " ") return endKeyed("done");
    if (key === "escape") return endKeyed("cancel");
    const text = typed(keyed.text, e.key);
    if (text !== null) keyed.text = text;
    else if (e.repeat) return;
    else if (mode) {
      if (mode === keyed.mode) return;
      keyed = { ...keyed, mode, text: "" };
    } else if (key === "x" || key === "y" || key === "z") {
      const again = keyed.axis === key && keyed.plane === e.shiftKey;
      keyed = { ...keyed, axis: again && keyed.local ? null : key, plane: e.shiftKey && !(again && keyed.local), local: again && !keyed.local };
    } else return;
    sendKeyed();
  },
  true,
);
// A press ends it, wherever: in the viewport it does nothing else.
/** The press that ended it is still held. */
let keyedPress = false;
window.addEventListener(
  "pointerdown",
  (e) => {
    keyedPress = false;
    if (!keyed) return;
    endKeyed(e.button === 2 ? "cancel" : "done");
    if (!viewport.contains(/** @type {Node} */ (e.target))) return;
    keyedPress = true;
    e.stopImmediatePropagation();
  },
  true,
);
window.addEventListener(
  "pointerup",
  (e) => {
    if (keyedPress) e.stopImmediatePropagation();
    keyedPress = false;
  },
  true,
);
window.addEventListener("blur", () => endKeyed("cancel"));

// W, E, T the gizmo's modes, B brush mode on and off (with no modifier: Ctrl/Cmd ones are VS Code's).
const KEYS = /** @type {Record<string, string>} */ ({ w: "translate", e: "rotate", t: "scale", b: "paint" });
window.addEventListener("keydown", (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey || e.repeat) return;
  if (e.target instanceof HTMLInputElement) return; // typing a step
  const next = KEYS[e.key.toLowerCase()];
  if (next) {
    e.preventDefault();
    if (next === "paint") toggleBrush();
    else setMode(next);
  }
});
setMode(mode);
setBrush(brush);
showEdit();
setSculpt({});

// ---- the palette ------------------------------------------------------------------------
//
// The Brush Palette view (paletteView.js) picks a brush type here (`pick-kind`:
// painted with, the tool turned to painting), and gives brushes number
// keys (`palette-keys`, digit → kind): in the viewport, 1–9 pick theirs.
/** @type {Record<string, string>} */
let paletteKeys = {};
/** Whether `kind` may be painted into the painted grid. @param {string} kind */
function allowed(kind) {
  return allowedKinds === null || allowedKinds.includes(kind);
}
/** Paint with `kind`, painting from now. @param {string} kind */
function pickKind(kind) {
  if (kind.startsWith("layer:")) {
    if (!groundLayers.includes(kind.slice(6))) return;
    setSculpt({ kind: "paint", layer: kind.slice(6) });
    if (!brush) setBrush(true);
    return;
  }
  if (kind.startsWith("plant:")) {
    if (!groundPlants.includes(kind.slice(6))) return;
    setSculpt({ kind: "plant", plant: kind.slice(6) });
    if (!brush) setBrush(true);
    return;
  }
  if (kind.startsWith("place:")) {
    const number = Number(kind.slice(6));
    if (!groundPlaced.some((p) => p.number === number)) return;
    setSculpt({ kind: "place", brush: number });
    if (!brush) setBrush(true);
    return;
  }
  if (!kinds.includes(kind)) return;
  painting = { ...painting, kind };
  if (!brush) setBrush(true);
  sendPaint();
}
window.addEventListener("message", (e) => {
  const m = e.data;
  if (m && m.type === "pick-kind" && typeof m.kind === "string") pickKind(m.kind);
  if (m && m.type === "palette-keys" && m.keys && typeof m.keys === "object") paletteKeys = { ...m.keys };
  if (m && m.type === "paint-allowed") {
    allowedKinds = Array.isArray(m.kinds) ? m.kinds.filter((k) => typeof k === "string") : null;
    brushBase = typeof m.base === "string" ? m.base : null;
    const strings = (/** @type {unknown} */ list) => (Array.isArray(list) ? list.filter((l) => typeof l === "string") : []);
    groundLayers = strings(m.layers);
    groundPlants = strings(m.plants);
    groundPlaced = Array.isArray(m.placed) ? m.placed.filter((/** @type {any} */ p) => p && Number.isInteger(p.number) && typeof p.name === "string") : [];
    const gone = (/** @type {string} */ kind, /** @type {string[]} */ names, /** @type {string} */ name) => sculpt.kind === kind && names.length > 0 && !names.includes(name);
    if (gone("paint", groundLayers, sculpt.layer) || gone("plant", groundPlants, sculpt.plant) || (sculpt.kind === "place" && groundPlaced.length && !groundPlaced.some((p) => p.number === sculpt.brush))) setSculpt({});
    if (brushBase === "mesh") meshModes = Array.isArray(m.modes) ? m.modes : ["object"];
    showEdit();
    showBrushTools();
  }
});
window.addEventListener("keydown", (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey || e.repeat) return;
  if (e.target instanceof HTMLInputElement || play.classList.contains("on") || csgNow()) return;
  const kind = paletteKeys[e.key];
  if (kind && (brushBase === "terrain" ? /^(layer|plant|place):/.test(kind) : kinds.includes(kind) && allowed(kind))) {
    e.preventDefault();
    pickKind(kind);
  }
});

// ---- copy, cut, paste, duplicate -----------------------------------------------------
//
// VS Code runs Ctrl/Cmd+C, X and V in a webview as the page's copy, cut
// and paste events; the extension does them on the selected entity
// (sceneTree.js), the clipboard its text. A step box being typed in keeps
// its own. An event can come twice (the browser's and VS Code's): one.
/** @type {Record<string, number>} */
const lastClip = {};
/** @param {string} action @param {Event} e */
function clipboard(action, e) {
  if (e.target instanceof HTMLInputElement) return;
  e.preventDefault();
  const now = performance.now();
  if (now - (lastClip[action] || -1e9) < 150) return;
  lastClip[action] = now;
  vscode.postMessage({ type: "clipboard", action });
}
for (const action of ["copy", "cut", "paste"]) document.addEventListener(action, (e) => clipboard(action, e));
window.addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "d") clipboard("duplicate", e);
  // Delete, or Cmd/Ctrl+Backspace (a Mac's delete key is Backspace): what's selected goes.
  const del = (e.key === "Delete" && !e.ctrlKey && !e.metaKey) || (e.key === "Backspace" && (e.ctrlKey || e.metaKey));
  if (del && !e.altKey && !e.shiftKey && !e.repeat) clipboard("delete", e);
});

// ---- snapping --------------------------------------------------------------------------

/**
 * How the gizmo's drags snap (the helper's `snap` command): on, and the
 * steps (move, turn in degrees, scale). Kept across the page's reloads.
 * @typedef {{ on: boolean, translate: number, rotate_degrees: number, scale: number }} Snap
 */
/** @type {Snap} */
const SNAP = { on: true, translate: 0.25, rotate_degrees: 15, scale: 0.1 };
/** @type {Snap} */
let snap = { ...SNAP, ...((vscode.getState() || {}).snap || {}) };
const snapBox = /** @type {HTMLElement} */ (document.getElementById("snap"));
const snapOn = /** @type {HTMLButtonElement} */ (document.getElementById("snap-on"));
const STEPS = /** @type {[keyof Snap, HTMLInputElement][]} */ ([
  ["translate", document.getElementById("snap-translate")],
  ["rotate_degrees", document.getElementById("snap-rotate")],
  ["scale", document.getElementById("snap-scale")],
]);
/** @param {Snap} next */
function setSnap(next) {
  snap = next;
  vscode.setState({ ...(vscode.getState() || {}), snap });
  snapOn.classList.toggle("on", snap.on);
  snapBox.classList.toggle("on", snap.on);
  for (const [key, input] of STEPS) {
    if (document.activeElement !== input) input.value = String(snap[key]);
  }
  send({ type: "snap", ...snap });
}
snapOn.addEventListener("click", () => setSnap({ ...snap, on: !snap.on }));
for (const [key, input] of STEPS) {
  input.addEventListener("change", () => {
    const value = Number(input.value);
    // Not a number, or below 0: the step it was.
    setSnap(Number.isFinite(value) && value >= 0 ? { ...snap, [key]: value } : snap);
  });
}
setSnap(snap);

// ---- the bars' menus -------------------------------------------------------------------
//
// Where the scene's seen from, the snap steps, and "…": each a button and
// what it opens, one open at a time. A press outside it, Escape or Play
// closes it; a row picked too, but not the snap steps, which are typed in.

const POPS = [["view-menu", "view-pop"], ["snap-more", "snap-pop"], ["more", "more-pop"]].map(([button, pop]) => ({
  button: /** @type {HTMLButtonElement} */ (document.getElementById(button)),
  pop: /** @type {HTMLElement} */ (document.getElementById(pop)),
}));
/** Open `open`, the others closed (none: all). @param {HTMLElement} [open] */
function showPop(open) {
  for (const { button, pop } of POPS) {
    pop.classList.toggle("on", pop === open);
    button.setAttribute("aria-expanded", String(pop === open));
  }
}
for (const { button, pop } of POPS) button.addEventListener("click", () => showPop(pop.classList.contains("on") ? undefined : pop));
for (const id of ["view-pop", "more-pop"]) {
  const pop = /** @type {HTMLElement} */ (document.getElementById(id));
  pop.addEventListener("click", () => showPop());
}
window.addEventListener("pointerdown", (e) => {
  const at = /** @type {Node} */ (e.target);
  if (!POPS.some(({ button, pop }) => button.contains(at) || pop.contains(at))) showPop();
});
window.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || !POPS.some(({ pop }) => pop.classList.contains("on"))) return;
  e.preventDefault();
  e.stopImmediatePropagation();
  showPop();
}, true);
window.addEventListener("blur", () => showPop());
window.addEventListener("message", (e) => {
  if (e.data?.type === "event" && e.data.event?.type === "playing" && e.data.event.on) showPop();
});

// ---- how the scene is shown -------------------------------------------------------------

const SIDES = ["free", "top", "front", "side"];
/**
 * How the viewport shows the scene (the helper's `view` command): seen from
 * `side`, or all of them at once in four panes (`split`); its meshes as
 * wireframes. Kept with the tab, and said again to a helper that starts.
 * Playing, the helper shows one free view, and goes back to this after.
 */
let look = { side: "free", split: false, wireframe: false, ...((vscode.getState() || {}).look || {}) };
if (!SIDES.includes(look.side)) look.side = "free";
const splitButton = /** @type {HTMLButtonElement} */ (document.getElementById("split"));
const wireframe = /** @type {HTMLButtonElement} */ (document.getElementById("wireframe"));
const paneNames = /** @type {HTMLElement} */ (document.getElementById("pane-names"));
const viewIcon = /** @type {HTMLElement} */ (document.getElementById("view-icon"));
const viewName = /** @type {HTMLElement} */ (document.getElementById("view-name"));
const sideButtons = SIDES.map((side) => /** @type {HTMLButtonElement} */ (document.getElementById(`side-${side}`)));
function showLook() {
  sideButtons.forEach((button, i) => button.classList.toggle("on", !look.split && look.side === SIDES[i]));
  splitButton.classList.toggle("on", look.split);
  // The menu's button: the one chosen, its picture and name.
  const chosen = look.split ? splitButton : sideButtons[SIDES.indexOf(look.side)];
  viewIcon.innerHTML = chosen.querySelector("svg")?.outerHTML ?? "";
  viewName.textContent = chosen.textContent?.trim() ?? "";
  wireframe.classList.toggle("on", look.wireframe);
  paneNames.classList.toggle("on", look.split && !play.classList.contains("on"));
}
/** @param {typeof look} next */
function setLook(next) {
  look = next;
  vscode.setState({ ...(vscode.getState() || {}), look });
  showLook();
  send({ type: "view", ...look });
}
sideButtons.forEach((button, i) => button.addEventListener("click", () => setLook({ ...look, side: SIDES[i], split: false })));
splitButton.addEventListener("click", () => setLook({ ...look, split: !look.split }));
wireframe.addEventListener("click", () => setLook({ ...look, wireframe: !look.wireframe }));
setLook(look);

home.addEventListener("click", () => send({ type: "home" }));
const dump = /** @type {HTMLButtonElement} */ (document.getElementById("dump"));
dump.addEventListener("click", () => send({ type: "dump" }));
play.addEventListener("click", () => send({ type: "play", on: !play.classList.contains("on") }));
/**
 * The view through the scene's camera, or through `entity`'s (or no more).
 * @param {boolean} on @param {number} [entity]
 */
function setThrough(on, entity) {
  // (It's the free view that goes through the camera: from a side, there first.)
  if (on && !look.split && look.side !== "free") setLook({ ...look, side: "free" });
  send({ type: "through", on, ...(entity === undefined ? {} : { entity }) });
}
through.addEventListener("click", () => setThrough(!through.classList.contains("on")));
// The Timeline's camera icon.
window.addEventListener("message", (e) => {
  if (e.data && e.data.type === "look-through" && Number.isInteger(e.data.entity)) setThrough(!!e.data.on, e.data.entity);
});
const run = /** @type {HTMLButtonElement} */ (document.getElementById("run"));
// (The extension's to do, not the helper's: it works with no helper running.)
run.addEventListener("click", () => vscode.postMessage({ type: "run" }));
restart.addEventListener("click", () => vscode.postMessage({ type: "restart" }));

vscode.postMessage({ type: "ready" });

// ---- help ------------------------------------------------------------------------------
//
// ?, or its button: every shortcut (shortcuts.js). It stays while one works, to
// try them with it there; ? again, its cross or Escape closes it.

const help = /** @type {HTMLButtonElement} */ (document.getElementById("help"));
const helpPanel = /** @type {HTMLElement} */ (document.getElementById("help-panel"));
/** @type {HTMLElement} */ (document.getElementById("help-list")).innerHTML = shortcutsHtml(/Mac/.test(navigator.platform));
/** @param {boolean} on */
function showHelp(on) {
  helpPanel.classList.toggle("on", on);
  help.classList.toggle("on", on);
  help.setAttribute("aria-expanded", String(on));
}
const toggleHelp = () => showHelp(!helpPanel.classList.contains("on"));
help.addEventListener("click", toggleHelp);
document.getElementById("help-close")?.addEventListener("click", () => showHelp(false));
window.addEventListener("keydown", (e) => {
  if (e.target instanceof HTMLInputElement || play.classList.contains("on") || e.repeat) return;
  const closes = e.key === "Escape" && helpPanel.classList.contains("on") && !menu.classList.contains("on");
  if (e.key !== "?" && !closes) return;
  e.preventDefault();
  if (closes) showHelp(false);
  else toggleHelp();
});

// ---- the viewport's menu ---------------------------------------------------------------
//
// A right click that didn't drag (a right drag turns or pans the view) asks
// the extension for the menu (`context_menu`: where, in the frame's pixels
// too); it answers with what can be added (`context-menu`: the kinds, the
// prefabs, recent first) and a pick goes back as `add_entity`, placed on the
// ground under the click (sceneMenu.js). Not while playing: the game's.

const menu = /** @type {HTMLElement} */ (document.getElementById("context-menu"));
/** Where the right button went down (client pixels). @type {{ x: number, y: number } | undefined} */
let rightPress;
/** Moved further than this (pixels): a drag, no menu. */
const CLICK_SLOP = 4;

function closeMenu() {
  menu.classList.remove("on");
  menu.replaceChildren();
}

viewport.addEventListener("pointerdown", (e) => {
  closeMenu();
  rightPress = e.button === 2 ? { x: e.clientX, y: e.clientY } : undefined;
});
viewport.addEventListener("pointerup", (e) => {
  if (e.button !== 2 || !rightPress) return;
  const moved = Math.hypot(e.clientX - rightPress.x, e.clientY - rightPress.y);
  rightPress = undefined;
  if (moved > CLICK_SLOP || play.classList.contains("on")) return;
  vscode.postMessage({ type: "context_menu", clientX: e.clientX, clientY: e.clientY, ...at(e) });
});
window.addEventListener("pointerdown", (e) => {
  if (!menu.contains(/** @type {Node} */ (e.target)) && e.target !== viewport && !viewport.contains(/** @type {Node} */ (e.target))) closeMenu();
});
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && menu.classList.contains("on")) {
    e.preventDefault();
    closeMenu();
  }
});
window.addEventListener("blur", closeMenu);
viewport.addEventListener("wheel", closeMenu, { passive: true });

/**
 * A menu row: `label` (and a quieter `detail`), doing `pick` when clicked,
 * after its `icon` (one of `ICONS`; one not there leaves its place empty).
 * @param {string} label @param {string} [detail] @param {(() => void) | null} [pick] @param {string} [icon]
 */
function menuItem(label, detail = "", pick = null, icon = "") {
  const row = document.createElement("div");
  row.className = "menu-item" + (pick ? "" : " disabled");
  row.setAttribute("role", "menuitem");
  if (icon) {
    const picture = document.createElement("span");
    picture.className = "menu-icon";
    picture.setAttribute("aria-hidden", "true");
    picture.innerHTML = ICONS[icon] ?? "";
    row.append(picture);
  }
  const name = document.createElement("span");
  name.textContent = label;
  row.append(name);
  if (detail) {
    const quiet = document.createElement("span");
    quiet.className = "menu-detail";
    quiet.textContent = detail;
    row.append(quiet);
  }
  if (pick) {
    row.addEventListener("click", (e) => {
      e.stopPropagation();
      closeMenu();
      pick();
    });
  }
  return row;
}

/** Keep `box` (position: fixed) inside the window, at most. @param {HTMLElement} box */
function keepInside(box) {
  const r = box.getBoundingClientRect();
  if (r.right > window.innerWidth) box.style.left = `${Math.max(0, window.innerWidth - r.width - 2)}px`;
  if (r.bottom > window.innerHeight) box.style.top = `${Math.max(0, window.innerHeight - r.height - 2)}px`;
}

/**
 * A row `label` opening `sub` beside it, on hover or a click (staying open
 * while the pointer is in it); flipped to the left, or raised, to stay in
 * the window. Not a disabled row (it has no pick of its own): a disabled
 * row's text is faded.
 * @param {string} label @param {HTMLElement} sub @param {string} [icon]
 */
function submenuRow(label, sub, icon) {
  const row = menuItem(label, "", null, icon);
  row.classList.remove("disabled");
  row.classList.add("has-submenu");
  sub.className = "submenu";
  sub.setAttribute("role", "menu");
  row.append(sub);
  const open = () => {
    row.classList.add("open");
    sub.style.left = "";
    sub.style.right = "";
    sub.style.top = "";
    const r = sub.getBoundingClientRect();
    if (r.right > window.innerWidth) {
      sub.style.left = "auto";
      sub.style.right = "100%";
    }
    const below = r.bottom - window.innerHeight;
    if (below > 0) sub.style.top = `${-Math.min(below + 2, r.top)}px`;
  };
  row.addEventListener("pointerenter", open);
  row.addEventListener("click", (e) => {
    e.stopPropagation();
    open();
  });
  row.addEventListener("pointerleave", () => row.classList.remove("open"));
  return row;
}

/**
 * The menu at (`clientX`, `clientY`): Add Entity ▸ the kinds, then the
 * prefabs. A pick is placed at frame pixel (`x`, `y`).
 * @param {{ clientX: number, clientY: number, x: number, y: number,
 *   kinds: { label: string, icon?: string, what?: string, items?: { what?: string, label: string, icon?: string, detail?: string, path?: string }[] }[],
 *   prefabs: { path: string, label: string, folder: string, recent: boolean }[] }} m
 */
function showMenu(m) {
  closeMenu();
  /** @param {string} what @param {string} [path] a prefab's, or an effect's */
  const add = (what, path) => vscode.postMessage({ type: "add_entity", what, ...(path ? { path } : {}), x: m.x, y: m.y });
  const sub = document.createElement("div");
  for (const kind of m.kinds) {
    if (Array.isArray(kind.items)) {
      const inner = document.createElement("div");
      for (const item of kind.items) {
        const what = item.what; // (none: a row that only says something)
        inner.append(menuItem(item.label, item.detail, what === undefined ? null : () => add(what, item.path), item.icon));
      }
      sub.append(submenuRow(kind.label, inner, kind.icon));
    } else if (typeof kind.what === "string") {
      const what = kind.what;
      sub.append(menuItem(kind.label, "", () => add(what), kind.icon));
    }
  }
  const line = document.createElement("div");
  line.className = "menu-line";
  sub.append(line);
  const heading = menuItem(m.prefabs.some((p) => p.recent) ? "Recent prefabs" : "Prefabs");
  heading.classList.add("menu-heading");
  sub.append(heading);
  if (m.prefabs.length === 0) sub.append(menuItem("No prefabs in the content folder"));
  for (const prefab of m.prefabs) sub.append(menuItem(prefab.label, prefab.folder, () => add("prefab", prefab.path), "package"));

  const top = submenuRow("Add Entity", sub, "add");
  menu.append(top);
  menu.style.left = `${m.clientX}px`;
  menu.style.top = `${m.clientY}px`;
  menu.classList.add("on");
  keepInside(menu);
}

window.addEventListener("message", (e) => {
  const m = e.data;
  if (m && m.type === "context-menu" && Array.isArray(m.kinds) && Array.isArray(m.prefabs)) showMenu(m);
  if (m && m.type === "event" && m.event && m.event.type === "playing" && m.event.on) closeMenu();
});
