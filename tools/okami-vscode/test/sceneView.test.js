// The scene editor's page (media/sceneView.js) on a fake page: what it sends
// the helper when keys are pressed with the pointer still.
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const path = require("path");
const { pathToFileURL } = require("url");

/** A page of fake elements: listeners by target and type, messages sent kept. */
function fakePage() {
  const listeners = new Map();
  const locks = { on: 0 };
  const on = (target) => (type, fn) => {
    const key = `${target}:${type}`;
    if (!listeners.has(key)) listeners.set(key, []);
    listeners.get(key).push(fn);
  };
  const fire = (target, type, e) => (listeners.get(`${target}:${type}`) || []).forEach((fn) => fn(e));
  const element = (id) => ({
    id,
    dataset: {},
    style: {},
    value: "",
    title: "",
    textContent: "",
    className: "",
    innerHTML: "",
    classList: {
      s: new Set(),
      toggle(c, v) {
        if (v ?? !this.s.has(c)) this.s.add(c);
        else this.s.delete(c);
      },
      contains(c) {
        return this.s.has(c);
      },
      add(c) {
        this.s.add(c);
      },
      remove(c) {
        this.s.delete(c);
      },
    },
    addEventListener: on(id),
    setAttribute() {},
    replaceChildren() {},
    setPointerCapture() {},
    requestPointerLock() {
      locks.on++;
    },
    hasPointerCapture: () => false,
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 200, height: 100 }),
    querySelector: () => null,
    querySelectorAll: () => [],
    appendChild() {},
    append() {},
    contains: () => false,
  });
  const elements = new Map();
  const byId = (id) => {
    if (!elements.has(id)) elements.set(id, element(id));
    return elements.get(id);
  };
  const sent = [];
  const focus = { on: true };
  globalThis.document = {
    hasFocus: () => focus.on,
    getElementById: byId,
    querySelector: () => null,
    querySelectorAll: () => [],
    addEventListener: on("document"),
    createElement: () => element("x"),
    body: element("body"),
  };
  globalThis.acquireVsCodeApi = () => ({ postMessage: (m) => sent.push(m), getState: () => ({ mode: "paint" }), setState() {} });
  globalThis.window = { addEventListener: on("window") };
  Object.defineProperty(globalThis, "navigator", { value: { platform: "MacIntel" }, configurable: true });
  globalThis.requestAnimationFrame = (fn) => setTimeout(fn, 0);
  globalThis.HTMLInputElement = class {};
  globalThis.ResizeObserver = class {
    observe() {}
  };
  return { fire, sent, byId, focus, locks };
}

test("Ctrl or Cmd pressed and let go with the pointer still: the pointer said again, the badge says erase", async () => {
  const page = fakePage();
  await import(pathToFileURL(path.join(__dirname, "..", "media", "sceneView.js")).href);
  page.fire("window", "message", { data: { type: "event", event: { type: "ready", voxel_kinds: ["wall"] } } });
  page.fire("window", "message", { data: { type: "event", event: { type: "frame", width: 200, height: 100, jpeg: "" } } });
  page.sent.length = 0;
  page.fire("run", "click", {});
  assert.deepStrictEqual(page.sent, [{ type: "run" }], "a window of its own: the extension starts it");
  // The views: a side, all four, wireframes; the scene's camera is the free view's.
  const looks = () => page.sent.splice(0).map((m) => m.command);
  looks();
  page.fire("side-top", "click", {});
  assert.deepStrictEqual(looks(), [{ type: "view", side: "top", split: false, wireframe: false }]);
  assert.ok(page.byId("side-top").classList.contains("on") && !page.byId("side-free").classList.contains("on"));
  page.fire("wireframe", "click", {});
  page.fire("split", "click", {});
  assert.deepStrictEqual(looks().at(-1), { type: "view", side: "top", split: true, wireframe: true });
  assert.ok(page.byId("pane-names").classList.contains("on") && !page.byId("side-top").classList.contains("on"));
  const playing = (on) => page.fire("window", "message", { data: { type: "event", event: { type: "playing", on } } });
  // A bar's menu: one open at a time; a row picked, Escape or Play closes it.
  const open = () => ["view-pop", "snap-pop", "more-pop"].filter((id) => page.byId(id).classList.contains("on"));
  page.fire("view-menu", "click", {});
  page.fire("snap-more", "click", {});
  assert.deepStrictEqual(open(), ["snap-pop"]);
  const escape = { key: "Escape", preventDefault() {}, stopImmediatePropagation() {} };
  page.fire("window", "keydown", escape);
  assert.deepStrictEqual(open(), []);
  page.fire("more", "click", {});
  page.fire("more-pop", "click", {});
  assert.deepStrictEqual(open(), []);
  page.fire("view-menu", "click", {});
  playing(true);
  assert.deepStrictEqual(open(), []);
  assert.ok(!page.byId("pane-names").classList.contains("on") && page.byId("sides").classList.contains("locked"), "a play: one view");
  playing(false);
  assert.ok(page.byId("pane-names").classList.contains("on"), "four again");
  looks();
  page.fire("window", "message", { data: { type: "event", event: { type: "ready", voxel_kinds: ["wall"] } } });
  assert.deepStrictEqual(looks().at(-1), { type: "view", side: "top", split: true, wireframe: true }, "a helper started again is told");
  page.fire("split", "click", {});
  looks();
  page.fire("through", "click", {});
  assert.deepStrictEqual(looks(), [
    { type: "view", side: "free", split: false, wireframe: true },
    { type: "through", on: true },
  ]);
  // The Timeline's camera icon: through that camera, the button lit until it's let go.
  page.fire("window", "message", { data: { type: "look-through", entity: 3, on: true } });
  assert.deepStrictEqual(looks(), [{ type: "through", on: true, entity: 3 }]);
  page.fire("window", "message", { data: { type: "event", event: { type: "camera", through: false, available: true, entity: 3 } } });
  page.fire("through", "click", {});
  assert.deepStrictEqual(looks(), [{ type: "through", on: false }]);
  page.fire("wireframe", "click", {});
  page.sent.length = 0;
  // Brush mode on (as the page was left), but no grid selected: nothing painted, no badge.
  assert.strictEqual(page.byId("paint-mode").className, "", "no grid selected: no painting");
  assert.ok(!page.byId("paint-tools").classList.contains("on"));
  page.fire("window", "message", { data: { type: "paint-allowed", kinds: null, base: "csg" } });
  assert.ok(!page.byId("paint-tools").classList.contains("on"), "a CSG object: no painting tools");
  assert.ok(page.byId("csg-tools").classList.contains("on"), "a CSG object: its modes");
  assert.ok(page.byId("csg-object").classList.contains("on"), "object mode to start");
  // The fly camera: only the right button held flies, from a drag or a key on; its keys are shortcuts otherwise.
  {
    const commands = () => page.sent.splice(0).filter((m) => m.type === "command").map((m) => m.command);
    const at = (x, y, buttons = 0) => ({ clientX: x, clientY: y, button: 2, buttons, pointerId: 1, movementX: 6, movementY: 0, ctrlKey: false, metaKey: false, shiftKey: false, altKey: false });
    const key = (code, k, more = {}) => ({ type: "keydown", code, key: k, repeat: false, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, target: {}, preventDefault() {}, stopImmediatePropagation() {}, ...more });
    const press = (code, k) => page.fire("window", "keydown", key(code, k));
    const release = (code, k) => page.fire("window", "keyup", key(code, k, { type: "keyup" }));
    commands();
    page.fire("viewport", "pointerdown", at(50, 50, 2));
    page.fire("viewport", "pointerup", at(50, 50));
    assert.ok(commands().some((c) => c.type === "pointer" && c.kind === "down"), "orbiting: the helper's");
    press("KeyC", "c");
    assert.deepStrictEqual(page.sent.filter((m) => m.type === "camera-controller").map((m) => m.controller), ["fly"], "for the next tab");
    assert.deepStrictEqual(commands(), [{ type: "controller", controller: "fly" }]);
    assert.ok(page.byId("fly").classList.contains("on"));
    // Its speed: the helper's, by what's ahead, once; then the wheel's.
    const says = (speed) => page.fire("window", "message", { data: { type: "event", event: { type: "fly_speed", speed } } });
    says(8);
    says(50);
    // A right click that doesn't drag: the menu, no flight.
    page.fire("viewport", "pointerdown", at(50, 50, 2));
    page.fire("viewport", "pointermove", at(52, 50, 2));
    page.fire("viewport", "pointerup", at(52, 50));
    assert.ok(page.sent.some((m) => m.type === "context_menu"));
    assert.ok(commands().every((c) => c.type === "pointer" && c.kind === "move"));
    // A key with the button held: off it goes, until let go.
    page.fire("viewport", "pointerdown", at(50, 50, 2));
    commands();
    press("KeyW", "w");
    press("ShiftLeft", "Shift");
    release("ShiftLeft", "Shift");
    press("KeyD", "d");
    release("KeyW", "w");
    const way = (right, forward, speed) => ({ type: "fly", on: true, right, up: 0, forward, speed });
    assert.deepStrictEqual(commands().filter((c) => c.type === "fly"), [way(0, 1, 8), way(0, 1, 32), way(0, 1, 8), way(1, 1, 8), way(1, 0, 8)]);
    assert.strictEqual(page.locks.on, 1, "the cursor taken");
    page.fire("viewport", "wheel", { ...at(50, 50, 2), deltaMode: 1, deltaY: -1, preventDefault() {} });
    assert.ok(commands()[0].speed > 8, "the wheel: faster, no zoom");
    page.fire("viewport", "pointermove", at(50, 50, 2));
    page.fire("viewport", "pointerup", at(50, 50));
    assert.deepStrictEqual(commands(), [{ type: "motion", dx: 6, dy: 0 }, { type: "fly", on: false }]);
    assert.strictEqual(page.sent.length, 0, "no menu after a flight");
    // Losing the window ends it too; from a side the right button is the helper's.
    page.fire("viewport", "pointerdown", at(50, 50, 2));
    page.fire("viewport", "pointermove", at(70, 50, 2));
    commands();
    page.fire("window", "blur", {});
    assert.ok(commands().some((c) => c.type === "fly" && !c.on));
    page.fire("viewport", "pointerup", at(70, 50));
    page.fire("side-top", "click", {});
    commands();
    page.fire("viewport", "pointerdown", at(50, 50, 2));
    assert.ok(commands().some((c) => c.type === "pointer" && c.kind === "down"));
    page.fire("viewport", "pointerup", at(50, 50));
    page.fire("side-free", "click", {});
    // A 2D scene: nothing to fly.
    const camera = (flat) => page.fire("window", "message", { data: { type: "event", event: { type: "camera", through: false, available: true, flat } } });
    camera(true);
    assert.ok(page.byId("fly").disabled && !page.byId("fly").classList.contains("on"));
    camera(false);
    assert.ok(!page.byId("fly").disabled && page.byId("fly").classList.contains("on"));
    commands();
    page.fire("fly", "click", {});
    assert.deepStrictEqual(commands(), [{ type: "controller", controller: "orbit" }]);
  }
  page.sent.length = 0;
  const tab = { key: "Tab", repeat: false, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, target: {}, preventDefault() {} };
  // A mesh of its own: points, edges and faces apart, only those it has.
  const edits = () => page.sent.splice(0).filter((m) => m.command && m.command.type === "csg_edit").map((m) => m.command.mode);
  const mesh = (...modes) => page.fire("window", "message", { data: { type: "paint-allowed", kinds: null, base: "mesh", modes } });
  const disabled = () => ["object", "point", "edge", "face"].filter((m) => page.byId(`mesh-${m}`).disabled);
  mesh("object", "point", "edge", "face");
  assert.ok(page.byId("mesh-tools").classList.contains("on") && !page.byId("csg-tools").classList.contains("on"), "a mesh: its own modes");
  assert.deepStrictEqual(disabled(), []);
  edits();
  for (let i = 0; i < 4; i++) page.fire("window", "keydown", tab);
  assert.deepStrictEqual(edits(), ["point", "edge", "face", "object"], "Tab: each in turn");
  for (const key of ["1", "2", "3"]) page.fire("window", "keydown", { ...tab, key });
  assert.deepStrictEqual(edits(), ["point", "edge", "face"], "1, 2, 3");
  assert.ok(page.byId("mesh-xray").classList.contains("none"), "faces: no X-ray");
  mesh("object", "point", "edge");
  assert.deepStrictEqual(disabled(), ["face"], "lines: no faces");
  assert.deepStrictEqual(edits(), ["point"], "its points instead");
  assert.ok(!page.byId("mesh-xray").classList.contains("none"), "points: X-ray");
  page.fire("mesh-face", "click", {});
  assert.deepStrictEqual(edits(), [], "can't be chosen");
  for (let i = 0; i < 3; i++) page.fire("window", "keydown", tab);
  assert.deepStrictEqual(edits(), ["edge", "object", "point"], "Tab passes faces by");
  mesh("object", "point");
  assert.deepStrictEqual(disabled(), ["edge", "face"], "points alone");
  // The tools on what's selected: those the mode has something for, by their
  // button or key; why one did nothing, said.
  const ALL = ["subdivide", "loop_cut", "extend", "connect", "inset", "merge", "dissolve"];
  const shown = () => (page.byId("element-tools").classList.contains("on") ? ALL.filter((t) => !page.byId(`tool-${t}`).classList.contains("none")) : []);
  const used = () => page.sent.splice(0).filter((m) => m.command && m.command.type === "mesh_tool").map((m) => m.command.tool);
  assert.deepStrictEqual(shown(), ["extend", "connect", "merge", "dissolve"], "points");
  mesh("object", "point", "edge", "face");
  page.fire("window", "keydown", { ...tab, key: "3" });
  assert.deepStrictEqual(shown(), ["subdivide", "inset"], "faces");
  page.fire("window", "keydown", { ...tab, key: "i" });
  page.fire("window", "keydown", { ...tab, key: "l" });
  assert.deepStrictEqual(used(), ["inset"], "no loop cut of a face");
  page.fire("window", "keydown", { ...tab, key: "2" });
  assert.deepStrictEqual(shown(), ["subdivide", "loop_cut", "merge", "dissolve"], "edges");
  page.fire("window", "keydown", { ...tab, key: "D" });
  page.fire("window", "keydown", { ...tab, key: "D", shiftKey: true });
  page.fire("window", "keydown", { ...tab, key: "d", ctrlKey: true });
  page.fire("tool-loop_cut", "click", {});
  assert.deepStrictEqual(used(), ["subdivide", "dissolve", "loop_cut"], "D (Caps Lock or not), Shift+D, the button; Ctrl+D is duplicate");
  page.fire("window", "message", { data: { type: "event", event: { type: "tool_refused", message: "Loop cut: select an edge first" } } });
  assert.ok(page.byId("tool-note").classList.contains("on"));
  assert.strictEqual(page.byId("tool-note").textContent, "Loop cut: select an edge first");
  page.fire("tool-merge", "click", {});
  assert.ok(!page.byId("tool-note").classList.contains("on"), "another tool: gone");
  page.fire("window", "message", { data: { type: "paint-allowed", kinds: null, base: "csg" } });
  assert.deepStrictEqual(shown(), [], "object mode: none");
  assert.deepStrictEqual(edits(), ["object"], "a CSG object: its own mode, as it was left");
  page.sent.length = 0;
  page.fire("window", "keydown", tab);
  const csgEdits = () => page.sent.filter((m) => m.command && m.command.type === "csg_edit").map((m) => m.command);
  assert.deepStrictEqual(csgEdits(), [{ type: "csg_edit", mode: "face", xray: true }], "Tab: face mode (X-ray on to start)");
  assert.ok(page.byId("csg-face").classList.contains("on"));
  assert.ok(page.byId("csg-xray").classList.contains("none"), "face mode: no X-ray");
  // Face mode: a number key asks for the palette's brush of that number.
  page.sent.length = 0;
  page.fire("window", "keydown", { ...tab, key: "2" });
  assert.deepStrictEqual(page.sent.filter((m) => m.type === "face-brush-key"), [{ type: "face-brush-key", digit: "2" }], "2: face brush 2");
  page.sent.length = 0;
  page.fire("window", "keydown", tab);
  assert.deepStrictEqual(csgEdits(), [{ type: "csg_edit", mode: "vertex", xray: true }], "Tab again: vertex mode, X-ray on");
  assert.ok(!page.byId("csg-xray").classList.contains("none"), "vertex mode: X-ray");
  assert.ok(page.byId("csg-xray").classList.contains("on"), "X-ray on to start");
  assert.deepStrictEqual(shown(), ["subdivide", "loop_cut", "connect", "merge", "dissolve"], "a CSG object's vertices and edges: the same tools");
  page.fire("csg-xray", "click", {});
  assert.deepStrictEqual(csgEdits().at(-1), { type: "csg_edit", mode: "vertex", xray: false }, "X-ray off");
  page.fire("csg-xray", "click", {});
  assert.deepStrictEqual(csgEdits().at(-1), { type: "csg_edit", mode: "vertex", xray: true }, "X-ray on");
  page.fire("window", "keydown", { ...tab, key: "x" });
  assert.deepStrictEqual(csgEdits().at(-1), { type: "csg_edit", mode: "vertex", xray: false }, "X: X-ray off");
  page.fire("window", "keydown", { ...tab, key: "x" });
  assert.deepStrictEqual(csgEdits().at(-1), { type: "csg_edit", mode: "vertex", xray: true }, "X: X-ray on again");
  page.sent.length = 0;
  page.fire("window", "keydown", { ...tab, key: "2" });
  assert.deepStrictEqual(page.sent.filter((m) => m.type === "face-brush-key"), [], "vertex mode: no face brush keys");
  page.fire("window", "keydown", tab);
  assert.ok(page.byId("csg-object").classList.contains("on"), "Tab a third time: object mode");
  page.fire("window", "message", { data: { type: "paint-allowed", kinds: null, base: "voxels" } });
  assert.ok(page.byId("paint-tools").classList.contains("on"), "a grid selected: its tools");
  assert.ok(!page.byId("csg-tools").classList.contains("on"), "a grid: no CSG modes");
  const still = { clientX: 50, clientY: 40, button: 0, pointerId: 1, ctrlKey: false, metaKey: false, shiftKey: false };
  page.fire("viewport", "pointermove", still);
  await new Promise((resolve) => setTimeout(resolve, 5));
  page.sent.length = 0;
  const key = (type, name, held) =>
    page.fire("window", type, {
      key: name,
      repeat: false,
      ctrlKey: held && name === "Control",
      metaKey: held && name === "Meta",
      shiftKey: false,
      target: {},
      preventDefault() {},
      stopImmediatePropagation() {},
    });
  const pointers = () => page.sent.filter((m) => m.command && m.command.type === "pointer").map((m) => [m.command.kind, m.command.ctrl]);
  key("keydown", "Meta", true);
  assert.deepStrictEqual(pointers(), [["move", true]]);
  assert.match(page.byId("paint-mode").className, /erase/);
  key("keyup", "Meta", false);
  key("keydown", "Control", true);
  key("keyup", "Control", false);
  assert.deepStrictEqual(pointers(), [["move", true], ["move", false], ["move", true], ["move", false]]);
  assert.match(page.byId("paint-mode").className, /\badd\b/);
  // The rectangle toggle: sent with the kind, said in the badge.
  page.sent.length = 0;
  page.fire("paint-rect", "click", {});
  const paint = page.sent.map((m) => m.command).filter((c) => c && c.type === "paint");
  assert.deepStrictEqual(paint, [{ type: "paint", kind: "wall", replace: false, shape: "rect" }]);
  assert.match(page.byId("paint-mode").textContent, /^Add rectangle: wall/);
  assert.match(page.byId("paint-mode").textContent, /⇧ while dragging: height$/);
  // Without focus (another part of VS Code has it): no preview, as its
  // keys can't reach the page; back with focus.
  page.sent.length = 0;
  page.focus.on = false;
  page.fire("window", "blur", {});
  page.fire("viewport", "pointermove", { ...still, clientX: 60 });
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.deepStrictEqual(pointers(), [["leave", false]], "left once, moves not said");
  page.focus.on = true;
  page.fire("window", "focus", {});
  assert.deepStrictEqual(pointers(), [["leave", false], ["move", false]]);
  // A click that brings focus back only focuses: not a paint.
  page.sent.length = 0;
  page.focus.on = false;
  page.fire("window", "blur", {});
  page.sent.length = 0;
  page.fire("viewport", "pointerdown", still);
  page.focus.on = true;
  page.fire("window", "focus", {});
  page.sent.length = 0;
  page.fire("viewport", "pointermove", { ...still, clientX: 70 });
  page.fire("viewport", "pointerup", still);
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.deepStrictEqual(pointers(), [["move", false]], "no down or up: the preview back");
  // The next press, focused, paints.
  await new Promise((resolve) => setTimeout(resolve, 200));
  page.sent.length = 0;
  page.fire("viewport", "pointerdown", still);
  page.fire("viewport", "pointerup", still);
  assert.deepStrictEqual(pointers().map(([kind]) => kind), ["down", "up"]);
  // The palette: a brush picked there is painted with; a number key it gave picks one.
  page.sent.length = 0;
  page.fire("window", "message", { data: { type: "event", event: { type: "ready", voxel_kinds: ["wall", "crate"] } } });
  page.fire("window", "message", { data: { type: "palette-keys", keys: { 2: "crate" } } });
  page.sent.length = 0;
  const paints = () => page.sent.map((m) => m.command).filter((c) => c && c.type === "paint").map((c) => c.kind);
  page.fire("window", "keydown", { key: "2", repeat: false, ctrlKey: false, metaKey: false, altKey: false, target: {}, preventDefault() {} });
  page.fire("window", "message", { data: { type: "pick-kind", kind: "wall" } });
  page.fire("window", "keydown", { key: "5", repeat: false, ctrlKey: false, metaKey: false, altKey: false, target: {}, preventDefault() {} });
  assert.deepStrictEqual(paints(), ["crate", "wall"], "5 has no brush");
  // A right click that doesn't drag asks for the menu, where it was; a
  // right drag (the view turning) doesn't; the answer shows it.
  page.sent.length = 0;
  const right = { ...still, button: 2 };
  page.fire("viewport", "pointerdown", right);
  page.fire("viewport", "pointerup", { ...right, clientX: 52 });
  page.fire("viewport", "pointerdown", right);
  page.fire("viewport", "pointerup", { ...right, clientX: 90 });
  const asked = page.sent.filter((m) => m.type === "context_menu");
  assert.deepStrictEqual(asked.map((m) => [m.clientX, m.clientY, Math.round(m.x), Math.round(m.y)]), [[52, 40, 52, 40]]);
  page.fire("window", "message", {
    data: { type: "context-menu", clientX: 52, clientY: 40, x: 52, y: 40, kinds: [{ what: "light", label: "Light" }], prefabs: [] },
  });
  assert.ok(page.byId("context-menu").classList.contains("on"));
  page.fire("window", "keydown", { key: "Escape", repeat: false, ctrlKey: false, metaKey: false, altKey: false, target: {}, preventDefault() {} });
  assert.ok(!page.byId("context-menu").classList.contains("on"), "Escape closes it");
  // A double-click opens Properties; not painting (clicks paint), nor while playing.
  page.sent.length = 0;
  page.fire("viewport", "dblclick", still);
  assert.deepStrictEqual(page.sent.filter((m) => m.type === "show_properties"), [], "not painting");
  // W changes the gizmo's mode, not brush mode: B turns it off.
  page.fire("window", "keydown", { key: "w", repeat: false, ctrlKey: false, metaKey: false, altKey: false, target: {}, preventDefault() {} });
  page.fire("viewport", "dblclick", still);
  assert.deepStrictEqual(page.sent.filter((m) => m.type === "show_properties"), [], "still painting after W");
  assert.deepStrictEqual(page.sent.map((m) => m.command).filter((c) => c && c.type === "brush"), [], "W leaves brush mode alone");
  page.fire("window", "keydown", { key: "b", repeat: false, ctrlKey: false, metaKey: false, altKey: false, target: {}, preventDefault() {} });
  page.fire("viewport", "dblclick", still);
  assert.deepStrictEqual(page.sent.filter((m) => m.type === "show_properties").length, 1, "a double-click opens Properties");
  // Not while playing: the keys are the game's.
  page.fire("window", "message", { data: { type: "event", event: { type: "playing", on: true } } });
  page.sent.length = 0;
  page.fire("viewport", "dblclick", still);
  assert.deepStrictEqual(page.sent.filter((m) => m.type === "show_properties"), [], "not while playing");
  page.sent.length = 0;
  page.fire("viewport", "pointerdown", right);
  page.fire("viewport", "pointerup", right);
  assert.deepStrictEqual(page.sent.filter((m) => m.type === "context_menu"), [], "no menu while playing");
  page.sent.length = 0;
  key("keydown", "Control", true);
  assert.deepStrictEqual(pointers(), []);
});

test("G, R and S transform what's selected, with an axis and a number, as in Blender", async () => {
  const page = fakePage();
  await import(`${pathToFileURL(path.join(__dirname, "..", "media", "sceneView.js")).href}?keyed`);
  let stopped = 0;
  const press = (key, more = {}) =>
    page.fire("window", "keydown", {
      key, code: "", repeat: false, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, target: {}, preventDefault() {}, stopImmediatePropagation: () => (stopped += 1), ...more,
    });
  const keys = (text) => [...text].forEach((key) => press(key));
  const said = () => page.sent.splice(0).filter((m) => m.command && m.command.type === "transform").map(({ command: { type, ...rest } }) => rest);
  const free = { phase: "hold", mode: "translate", axis: null, plane: false, local: false };
  said();
  keys("x5");
  assert.deepStrictEqual([said(), stopped], [[], 0], "nothing begun: no keys taken");
  keys("gx-2.5");
  const x = { ...free, axis: "x" };
  assert.deepStrictEqual(said(), [free, x, x, { ...x, amount: -2 }, { ...x, amount: -2 }, { ...x, amount: -2.5 }]);
  assert.strictEqual(stopped, 6, "no other shortcut has them");
  assert.strictEqual(page.byId("transform-mode").textContent, "Translate X: -2.5");
  press("Backspace");
  press("Enter");
  assert.deepStrictEqual(said(), [{ ...x, amount: -2 }, { phase: "done", mode: "translate" }]);
  assert.ok(!page.byId("transform-mode").classList.contains("on"));
  // An axis again: its own; again: none. Shift: the other two. R and S likewise.
  keys("rzzz");
  const turn = { ...free, mode: "rotate" };
  assert.deepStrictEqual(said(), [turn, { ...turn, axis: "z" }, { ...turn, axis: "z", local: true }, turn]);
  press("s");
  press("Z", { shiftKey: true });
  assert.strictEqual(page.byId("transform-mode").textContent, "Scale XY");
  press("Escape");
  const scale = { ...free, mode: "scale" };
  assert.deepStrictEqual(said(), [scale, { ...scale, axis: "z", plane: true }, { phase: "cancel", mode: "scale" }]);
  // Ctrl+S saves, no more; a click ends it, and isn't the viewport's.
  press("s", { ctrlKey: true });
  assert.deepStrictEqual(said(), []);
  page.byId("viewport").contains = () => true;
  const click = (button) => {
    let mine = false;
    page.fire("window", "pointerdown", { button, target: {}, stopImmediatePropagation: () => (mine = true) });
    page.fire("window", "pointerup", { button, target: {}, stopImmediatePropagation() {} });
    return mine;
  };
  press("g");
  assert.ok(click(0));
  press("g");
  assert.ok(click(2));
  assert.deepStrictEqual(said().map((t) => t.phase), ["hold", "done", "hold", "cancel"]);
  assert.ok(!click(0), "the next is the viewport's");
  // Nothing selected: the helper says it isn't on.
  press("g");
  page.fire("window", "message", { data: { type: "event", event: { type: "transforming", on: false } } });
  assert.deepStrictEqual(said().map((t) => t.phase), ["hold", "cancel"]);
  assert.ok(!click(0));
  // The gizmo's modes: R is turning's now, T the scale gizmo.
  press("t");
  assert.ok(page.sent.some((m) => m.command && m.command.type === "gizmo" && m.command.mode === "scale"));
});

test("a game that asks has the cursor after a click: the mouse as how far it moved, Ctrl as a key", async () => {
  const page = fakePage();
  const viewport = page.byId("viewport");
  let asked = 0;
  const ways = [];
  // A system without the mouse's own movement refuses to give it.
  viewport.requestPointerLock = (options) => {
    asked += 1;
    ways.push(options);
    return options ? Promise.reject(Object.assign(new Error("no"), { name: "NotSupportedError" })) : Promise.resolve();
  };
  document.exitPointerLock = () => (document.pointerLockElement = null);
  document.pointerLockElement = null;
  // (Another copy of the page's script, for this page.)
  await import(`${pathToFileURL(path.join(__dirname, "..", "media", "sceneView.js")).href}?captured`);
  const event = (e) => page.fire("window", "message", { data: { type: "event", event: e } });
  const commands = (type) => page.sent.filter((m) => m.command && m.command.type === type).map((m) => m.command);
  const at = { clientX: 50, clientY: 40, button: 0, pointerId: 1, movementX: 3, movementY: -2 };
  const settle = () => new Promise((resolve) => setTimeout(resolve, 5));
  const ctrl = { key: "Control", code: "ControlLeft", ctrlKey: true, repeat: false, target: {}, preventDefault() {}, stopImmediatePropagation() {} };
  event({ type: "playing", on: true });
  page.fire("viewport", "pointerdown", at);
  assert.strictEqual(asked, 0, "nobody asked for it");
  page.sent.length = 0;

  event({ type: "capture", on: true });
  page.fire("viewport", "pointerdown", at);
  assert.strictEqual(asked, 1);
  await settle();
  assert.deepStrictEqual(ways, [{ unadjustedMovement: true }, undefined], "the pointer's movement, if there's no other");
  assert.deepStrictEqual(commands("pointer"), [], "that click takes the cursor, no more");
  document.pointerLockElement = viewport;
  page.fire("viewport", "pointermove", at);
  page.fire("viewport", "pointermove", at);
  await settle();
  assert.deepStrictEqual(commands("motion"), [{ type: "motion", dx: 6, dy: -4 }], "a frame's moves at once");
  assert.deepStrictEqual(commands("pointer"), []);
  page.fire("window", "keydown", ctrl);
  page.fire("window", "keydown", { ...ctrl, key: "w", code: "KeyW" });
  assert.deepStrictEqual(commands("key").map((k) => k.key), ["ControlLeft", "KeyW"], "crouching forwards");

  event({ type: "playing", on: false });
  assert.strictEqual(document.pointerLockElement, null, "given back when the play stops");
});

test("brush mode on a terrain: its tools, the tip's size by [ and ], Ctrl lowers; no brush types needed", async () => {
  const page = fakePage();
  const brushButton = page.byId("brush-button");
  document.querySelector = (query) => (query.includes("paint") ? brushButton : null);
  await import(`${pathToFileURL(path.join(__dirname, "..", "media", "sceneView.js")).href}?sculpt`);
  const key = (k, more = {}) => page.fire("window", "keydown", { key: k, repeat: false, ctrlKey: false, metaKey: false, altKey: false, target: {}, preventDefault() {}, ...more });
  const sent = (type) => page.sent.splice(0).map((m) => m.command).filter((c) => c && c.type === type);
  page.fire("window", "message", { data: { type: "event", event: { type: "ready", voxel_kinds: [] } } });
  assert.ok(brushButton.classList.contains("none"), "a game without brushes, nothing selected");
  assert.deepStrictEqual(sent("sculpt"), [{ type: "sculpt", kind: "raise", radius: 8, strength: 0.5, softness: 0.7, layer: "", plant: "", brush: 0 }], "the helper knows the tip from the start");
  page.fire("window", "message", { data: { type: "paint-allowed", kinds: null, base: "terrain" } });
  assert.ok(!brushButton.classList.contains("none"));
  assert.ok(!page.byId("sculpt-tools").classList.contains("on"));
  key("b");
  assert.deepStrictEqual(sent("brush"), [{ type: "brush", on: true }]);
  assert.ok(page.byId("sculpt-tools").classList.contains("on") && !page.byId("paint-tools").classList.contains("on"));
  assert.match(page.byId("paint-mode").textContent, /^Raise/);
  key("Control", { ctrlKey: true });
  assert.match(page.byId("paint-mode").textContent, /^Lower/);
  page.sent.length = 0;
  key("]");
  key("[");
  key("[");
  assert.deepStrictEqual(sent("sculpt").map((c) => c.radius), [9.6, 8, 6.67]);
  page.fire("sculpt-smooth", "click", {});
  page.byId("sculpt-strength").value = "0.25";
  page.fire("sculpt-strength", "input", {});
  assert.deepStrictEqual(sent("sculpt").map((c) => [c.kind, c.strength]), [["smooth", 0.5], ["smooth", 0.25]]);
  page.fire("sculpt-erode", "click", {});
  assert.deepStrictEqual(sent("sculpt").map((c) => c.kind), ["erode"]);
  page.fire("window", "keyup", { key: "Control", ctrlKey: false, metaKey: false });
  // Painting: the layer after the ground's own, until one is picked.
  page.fire("window", "message", { data: { type: "paint-allowed", kinds: null, base: "terrain", layers: ["grass", "rock", "snow"] } });
  page.fire("sculpt-paint", "click", {});
  assert.match(page.byId("paint-mode").textContent, /^Paint rock/);
  page.fire("window", "message", { data: { type: "pick-kind", kind: "layer:snow" } });
  page.fire("window", "message", { data: { type: "pick-kind", kind: "layer:lava" } });
  page.fire("window", "message", { data: { type: "palette-keys", keys: { 1: "layer:rock", 2: "wall" } } });
  key("1");
  key("2");
  assert.deepStrictEqual(sent("sculpt").map((c) => [c.kind, c.layer]), [["paint", "rock"], ["paint", "snow"], ["paint", "rock"]]);
  key("Control", { ctrlKey: true });
  assert.match(page.byId("paint-mode").textContent, /^Paint grass/);
  page.fire("window", "message", { data: { type: "paint-allowed", kinds: null, base: "terrain", layers: ["mud"] } });
  assert.deepStrictEqual(sent("sculpt").map((c) => c.layer), ["mud"], "another terrain's");
  page.fire("window", "keyup", { key: "Control", ctrlKey: false, metaKey: false });
  page.fire("sculpt-plant", "click", {});
  assert.match(page.byId("paint-mode").textContent, /^Nothing grows/);
  page.fire("window", "message", { data: { type: "paint-allowed", kinds: null, base: "terrain", plants: ["reeds", "ferns"] } });
  assert.match(page.byId("paint-mode").textContent, /^More reeds/);
  page.fire("window", "message", { data: { type: "pick-kind", kind: "plant:ferns" } });
  page.fire("window", "message", { data: { type: "pick-kind", kind: "plant:lava" } });
  assert.deepStrictEqual(sent("sculpt").map((c) => [c.kind, c.plant]), [["plant", ""], ["plant", "reeds"], ["plant", "ferns"]]);
  key("Control", { ctrlKey: true });
  assert.match(page.byId("paint-mode").textContent, /^Less ferns/);
  page.fire("window", "keyup", { key: "Control", ctrlKey: false, metaKey: false });
  sent("sculpt");
  page.fire("sculpt-place", "click", {});
  assert.match(page.byId("paint-mode").textContent, /^Nothing to place/);
  page.fire("window", "message", { data: { type: "paint-allowed", kinds: null, base: "terrain", placed: [{ number: 2, name: "oak" }, { number: 5, name: "rock" }] } });
  assert.match(page.byId("paint-mode").textContent, /^Place oak/);
  page.fire("window", "message", { data: { type: "pick-kind", kind: "place:5" } });
  page.fire("window", "message", { data: { type: "pick-kind", kind: "place:+" } });
  key("Control", { ctrlKey: true });
  assert.match(page.byId("paint-mode").textContent, /^Take away rock/);
  assert.deepStrictEqual(sent("sculpt").map((c) => [c.kind, c.brush]), [["place", 0], ["place", 2], ["place", 5]]);
  page.fire("window", "message", { data: { type: "event", event: { type: "playing", on: true } } });
  assert.ok(!page.byId("sculpt-tools").classList.contains("on"), "not while playing");
});

test("? or its button lists the shortcuts, and it stays until it's closed; playing, ? is the game's", async () => {
  const page = fakePage();
  await import(`${pathToFileURL(path.join(__dirname, "..", "media", "sceneView.js")).href}?help`);
  const shown = () => page.byId("help-panel").classList.contains("on");
  const press = (key) =>
    page.fire("window", "keydown", { key, code: key, ctrlKey: false, metaKey: false, altKey: false, shiftKey: key === "?", repeat: false, target: {}, preventDefault() {}, stopImmediatePropagation() {} });
  const list = page.byId("help-list").innerHTML;
  assert.ok(list.includes("<kbd>⌘ D</kbd>") && list.includes("Fly camera"), "as a Mac's keys are called");
  assert.ok(!shown());
  press("?");
  assert.ok(shown());
  press("w");
  page.fire("viewport", "pointerdown", { clientX: 5, clientY: 5, button: 0, pointerId: 1 });
  assert.ok(shown(), "still there while working");
  press("Escape");
  assert.ok(!shown());
  page.fire("help", "click", {});
  assert.ok(shown());
  page.fire("help-close", "click", {});
  assert.ok(!shown());
  page.fire("window", "message", { data: { type: "event", event: { type: "playing", on: true } } });
  press("?");
  assert.ok(!shown());
  const { shortcutsHtml } = await import(pathToFileURL(path.join(__dirname, "..", "media", "shortcuts.js")).href);
  assert.ok(shortcutsHtml(false).includes("<kbd>Ctrl Shift Z</kbd>"));
});
