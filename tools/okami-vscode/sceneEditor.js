// @ts-check
// The scene editor (docs/design/scene-editor.md): the default editor of
// `*.scene.toml` (a custom text editor, `okami.sceneEditor`; *Reopen Editor
// With… → Text Editor* shows the TOML). The document is the truth: its
// text, saved or not, goes to the project's **helper** (its own program in
// editor mode, crates/okami-editor, run with `OKAMI_EDITOR`; one per
// project, shared by its scene tabs: sharedHelper.js), which draws it
// offscreen and streams frames into the tab (media/sceneView.js). Edits made
// here (a gizmo drag, a value in the Properties tab) change the document:
// unsaved until Ctrl+S, undone with Ctrl+Z, as any text edit (VS Code's own,
// the file being one). The selected entity is shown in the Properties tab
// (propertiesView.js; a source of it, as a content browser is). Each
// editor has a playhead (seconds, set by the Timeline view,
// timelinePanel.js): the helper draws the scene's animation tracks at it,
// and a value of an animated field changed here (Properties, the gizmo) is
// keyed there rather than written into the entity (docs/design/timeline.md).
"use strict";

const vscode = require("vscode");
const { sceneStem } = require("./sceneFiles");
const path = require("path");
const fs = require("fs");
const crypto = require("crypto");
const notify = require("./notify");

/** How long a scene's text must stay unloadable before its error is a notification. */
const ERROR_DELAY_MS = 1000;
const materialPreview = require("./materialPreview");
const sharedHelper = require("./sharedHelper");
const projects = require("./projects");
const sceneText = require("./sceneText");
const sceneMenu = require("./sceneMenu");
const properties = require("./propertiesView");
const recentScenes = require("./recentScenes");
const content = require("./content");
const assetDrag = require("./assetDrag");
const assetListing = require("./assetListing");
const projectSettings = require("./projectSettings");
const palette = require("./palette");
const brushTypes = require("./brushTypes");

/** The custom editor's view type (package.json `customEditors`). */
const VIEW_TYPE = "okami.sceneEditor";
/** Said when an edit is refused because the scene is playing. */
const PLAYING = "The scene is playing: stop it (■ in the scene editor's toolbar) to edit it.";

/** Typing in the text editor beside it: send the text once it pauses this long. */
const SEND_MS = 40;
/** A value changed in the Properties tab: drawn at once, written to the file once changes pause this long (one undo step per drag). */
const COMMIT_MS = 400;

/**
 * An open scene editor, as the Scene panel (sceneTree.js) sees it.
 * @typedef {{
 *   document: vscode.TextDocument,
 *   panel: vscode.WebviewPanel,
 *   selected: number | null,
 *   selection: number[],
 *   made: { ref: import("./sceneText").MadeRef, components: import("./sceneText").ComponentText[] } | null,
 *   madeList: { made: import("./sceneText").MadeRef, parent?: string }[],
 *   voxelKinds: string[],
 *   voxelIcons: { kind: string, image: string, part?: number[] }[],
 *   voxelSets: { name: string, kinds: string[] }[],
 *   paintSets: string[],
 *   paintBase: string | null,
 *   paintKind: string | null,
 *   pickKind: (kind: string) => void,
 *   iconFile: (image: string) => string | null,
 *   select: (index: number | null) => void,
 *   selectMade: (ref: import("./sceneText").MadeRef) => void,
 *   showProperties: () => void,
 *   selectMany: (indices: number[], active: number | null, face?: string | null, elements?: CsgElement[]) => void,
 *   face: string | null,
 *   elements: CsgElement[],
 *   csgMode: string,
 *   csgGeometry: boolean,
 *   faceTypeNames: () => string[],
 *   materialPaths: () => string[],
 *   applyFaceBrush: (kind: string, remove: boolean) => Promise<void>,
 *   edit: (after: string) => Promise<boolean>,
 *   time: number,
 *   animation: string,
 *   setTime: (seconds: number, animation?: string) => void,
 *   showLayers: (layers: { animation: string, time: number, weight: number }[]) => void,
 *   change: (make: (text: string) => string | null) => Promise<boolean>,
 *   history: (command: "undo" | "redo") => Promise<void>,
 *   playing: boolean,
 *   behaviourBlocks: any[] | null,
 *   tags: string[],
 *   signals: {name: string, doc?: string}[] | null,
 *   gameEnums: Record<string, {name: string, doc?: string}[]> | null,
 *   componentFields: Record<string, string[]>,
 * }} SceneEditor
 */

/** @type {Set<SceneEditor>} */
const editors = new Set();
/**
 * The palette's number keys (paletteView.js): digit → brush type, for
 * every scene editor's viewport (1–9 pick a brush while painting).
 * @type {Record<string, string>}
 */
let paletteKeys = {};
/** Tell every scene editor the palette's keys. @param {Record<string, string>} keys */
function setPaletteKeys(keys) {
  paletteKeys = { ...keys };
  for (const e of editors) e.panel.webview.postMessage({ type: "palette-keys", keys: paletteKeys });
}
/** The one the Scene panel shows: the last active. @type {SceneEditor | undefined} */
let current;
/** Fired when `current` changes, or its text. */
const changed = new vscode.EventEmitter();
/** Fired when an editor's selection changes from its viewport (a click
 * picked an entity, or nothing): `{ editor, index }`, for the Scene panel. */
const picked = new vscode.EventEmitter();

/** The scene editor the Scene panel shows, if any. */
function currentEditor() {
  return current;
}

/**
 * Register the scene editor (at activation).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  context.subscriptions.push(
    vscode.window.registerCustomEditorProvider(
      VIEW_TYPE,
      {
        resolveCustomTextEditor(document, panel) {
          const at = projects.locateContent(document.uri.fsPath);
          if (!at) {
            panel.webview.html = notInProject(document.uri.fsPath);
            return;
          }
          attach(context, panel, document, at.dir, at.rel, at.file, log);
          recentScenes.record(document.uri.fsPath);
        },
      },
      // Its frames and camera kept while the tab is hidden.
      { webviewOptions: { retainContextWhenHidden: true }, supportsMultipleEditorsPerDocument: false },
    ),
  );
}

/** @param {string} s */
const escape = (s) => s.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);

/** @param {string} file */
function notInProject(file) {
  return `<!doctype html><html><body style="font-family: var(--vscode-font-family); color: var(--vscode-foreground); padding: 1em">
<p>${escape(path.basename(file))} isn't in a content folder of an okami project, so it can't be shown.</p>
<p>To see its TOML: <b>Reopen Editor With… → Text Editor</b> (the editor's <b>⋯</b> menu).</p></body></html>`;
}

/** @param {vscode.TextDocument} document: its text with `\n` line ends. */
/**
 * A vertex, edge or face of a CSG primitive selected in brush mode
 * (Shift-click): the file's entity of the primitive and which part.
 * @typedef {{ entity: number, vertex?: number, edge?: number[], face?: string }} CsgElement
 */

/** The elements the helper said, those well formed. @param {unknown} list @returns {CsgElement[]} */
function validElements(list) {
  return (Array.isArray(list) ? list : []).filter(
    (e) =>
      e &&
      Number.isInteger(e.entity) &&
      (typeof e.face === "string" || Number.isInteger(e.vertex) || (Array.isArray(e.edge) && e.edge.length === 2)),
  );
}

function textOf(document) {
  return document.getText().replace(/\r\n/g, "\n");
}

/**
 * Run the scene editor in `panel` for `document`, the scene `file` (its
 * path in project `dir`'s content folder `rel`).
 * @param {vscode.ExtensionContext} context @param {vscode.WebviewPanel} panel
 * @param {vscode.TextDocument} document @param {string} dir @param {string} rel @param {string} file
 * @param {vscode.OutputChannel} log
 */
function attach(context, panel, document, dir, rel, file, log) {
  const contentRoot = path.join(dir, ...rel.split("/"));
  // Where it's built: the thumbnails (of generators' outputs too) are there.
  const out = projects.outputFolder(dir, rel);
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  panel.webview.options = { enableScripts: true, localResourceRoots: [media] };
  /** @param {any} message */
  const post = (message) => panel.webview.postMessage(message);
  let disposed = false;
  /** Drops asked about (`place`), and answered (`placed`): a helper that never answers is said. */
  let dropsAsked = 0;
  let dropsAnswered = 0;

  /** @type {{ send: (command: any) => void, stop: () => void, restart: () => void } | undefined} */
  let helper;
  /** The helper said `ready`: it takes the scene. */
  let ready = false;
  /** The text the helper has (`showText`); null: none, or not known. @type {string | null} */
  let shown = null;
  /** The helper shows a preview's layers, not the playhead (`showLayers`). */
  let layered = false;
  /**
   * Assets dropped, and entities added from the viewport's menu (`kind`
   * "add", `what`), waiting for the helper to say where (`placed`, in order).
   * @type {{ kind: string, path?: string, what?: string }[]}
   */
  const drops = [];
  /** The viewport's last size, for a helper (re)started after it was said. */
  /** @type {any} */
  let size;
  /** The gizmo's mode the viewport last chose (`gizmo` command), likewise. */
  /** @type {any} */
  let gizmo;
  /** Brush mode on or off (`brush` command), likewise. */
  /** @type {any} */
  let brush;
  /** Brush mode on a CSG object: object mode or geometry edit (`csg_edit`), likewise. */
  /** @type {any} */
  let csgEdit;
  /** What the painting tool paints (`paint` command), likewise. */
  /** @type {any} */
  let paint;
  /** What the helper said: the component names it knows, the words its enum fields take, its last load error. */
  /** @type {string[]} */
  let components = [];
  /** The game's behaviours in Rust: each a component, with its doc comment. @type {{ name: string, doc?: string, type_name?: string }[]} */
  let rustBehaviours = [];
  /** @type {Record<string, Record<string, string[]>>} */
  let choices = {};
  /** Its components' fields' defaults (what Properties shows for fields the file leaves out). */
  /** @type {Record<string, import("./sceneText").FieldDefault[]>} */
  let defaults = {};
  /** The scene's particle effects' settings, by path (`effects`): shown under their emitters. @type {Record<string, import("./sceneText").EffectInfo>} */
  let effects = {};
  /** `model` with its emitter's settings, if it has one. @template {{ components: { name: string, fields: any[] }[] }} M @param {M} model @param {string} text @returns {M} */
  const withEffects = (model, text) =>
    sceneText.withEffects(model, effects, file, !editor.made && editor.selected !== null && sceneText.valuesElsewhere(text, editor.selected));
  /** Its components' fields a tool writes (Properties leaves them out). @type {Record<string, string[]>} */
  let toolFields = {};
  // The project's collision layers (names, each one's row of the matrix)
  // and the components' fields of them: Properties' checkboxes.
  /** @type {{ names: string[], hits: Record<string, string[]> }} */
  let collisionLayers = { names: [], hits: {} };
  /** @type {Record<string, string[]>} */
  let layerFields = {};
  /**
   * The selected override's components as the world has them (the
   * helper's `made_components`): the brush's are shown too.
   * @type {{ entity: number, components: import("./sceneText").ComponentText[] } | null}
   */
  let brushComponents = null;
  /**
   * The game's face brush types (a selected face's choices), asked of its
   * app the first time (brushTypes.js): shown again once it answers.
   * @returns {import("./brushTypes").BrushType[]}
   */
  const faceTypes = () =>
    brushTypes.brushTypes(dir, sceneText.helperRun(dir), () => !disposed && showEntity(), {
      log: (/** @type {string} */ line) => log.appendLine(line),
    }).faceTypes;
  /** `text` with entity `index`'s `component` copied whole from what its brush made, if the file doesn't write it. @param {string} text @param {number} index @param {string} component */
  const withBrushCopy = (text, index, component) => {
    if (!brushComponents || brushComponents.entity !== index) return text;
    const entity = sceneText.entities(text)[index];
    const made = brushComponents.components.find((c) => c.name === component);
    if (!entity || !made || entity.components.includes(component)) return text;
    return sceneText.addComponent(text, index, component, made.text) ?? text;
  };
  /** @type {string | null} */
  let loadError = null;
  /**
   * Values changed in the Properties tab and not yet in the document: the
   * text with them (sent to the helper, written after COMMIT_MS).
   * @type {string | null}
   */
  let pending = null;
  /** @type {NodeJS.Timeout | undefined} */
  let commitTimer;
  /** This tab's Properties source (propertiesView.js). */
  /** @type {{ key: string, state: any, handle: (message: any) => void, undo: () => void, redo: () => void }} */
  const source = {
    key: `scene:${document.uri.toString()}`,
    state: null,
    handle: (message) => {
      if (message && message.type === "entity_change") change(message.entity, message.change);
      // A behaviour graph's open button: the Behaviours tab, on it.
      if (message && message.type === "open_behaviour" && typeof message.name === "string") {
        const sceneParts = require("./sceneParts");
        if (sceneParts.ask(document.uri.fsPath, "behaviour", message.name)) sceneParts.focus("behaviour");
      }
      // An asset field's preview (the scene's content folder).
      if (message && message.type === "read") properties.send(content.readAsset(contentRoot, out, message.path));
      // An asset field's open button: beside this scene's tab, not in Properties' column.
      if (message && message.type === "open") {
        require("./contentPanel")
          .openAsset(dir, rel, message.path, panel.viewColumn || message.column)
          .catch((/** @type {any} */ err) => log.appendLine(`open ${message.path}: ${err}`));
      }
    },
    undo: () => history("undo"),
    redo: () => history("redo"),
  };
  /** @type {SceneEditor} */
  const editor = {
    document,
    panel,
    // Where its project and content are: the palette finds brushes there.
    projectDir: dir,
    contentRel: rel,
    contentRoot,
    // The entity the gizmo is on (the active one: Properties shows it),
    // and everything selected (it too): the Scene panel's selection.
    selected: null,
    selection: [],
    // Instead, an entity a brush made (picked in the viewport; not in the
    // file): Properties shows it, an edit writes an override of it.
    made: null,
    // The active entity a CSG primitive: its face a click selected too
    // (outlined by the helper; its brush a section of Properties).
    face: null,
    // The CSG elements selected in geometry edit (the helper said them: `picked`).
    elements: [],
    // Brush mode on a CSG object's mode (the page's `csg_edit`): object,
    // face or vertex; `csgGeometry` face or vertex.
    csgMode: "object",
    csgGeometry: false,
    // Everything brushes made in the file's grids (the helper's `made`):
    // the Scene panel lists them under their grids.
    madeList: [],
    // The brush types, their icons and sets (the helper's `ready`): the palette's.
    voxelKinds: [],
    voxelIcons: [],
    voxelSets: [],
    // The painted grid's sets (the helper's `paint_sets`; none: every brush).
    paintSets: [],
    // What brush mode works on (the helper's `paint_sets`' `base`: the
    // selected grid's `voxels` or `pixels`; null: nothing to paint).
    paintBase: null,
    // The brush type the painting tool paints now (the page's `paint`).
    paintKind: null,
    // Chosen in the palette: the page paints with it (and turns to painting).
    pickKind(kind) {
      panel.webview.postMessage({ type: "pick-kind", kind });
    },
    // The picture an icon's image is shown from: the content file itself (a
    // picture), else the asset's thumbnail; null if neither exists yet.
    iconFile(image) {
      if (/\.(png|jpe?g|gif|webp)$/i.test(image) && !image.includes("#")) {
        const file = path.join(contentRoot, ...image.split("/"));
        if (file.startsWith(contentRoot + path.sep) && fs.existsSync(file)) return file;
      }
      const item = content.readThumbnails(out).items[image];
      return item ? path.join(out, content.THUMBNAILS, item.file) : null;
    },
    // An entity a brush made, chosen in the Scene panel: the helper selects
    // it and says it back (`picked { made, components }`), as a click does.
    selectMade(ref) {
      editor.selected = null;
      editor.selection = [];
      editor.face = null;
      editor.elements = [];
      editor.made = { ref, components: [] };
      if (helper && ready) helper.send({ type: "select", entity: null, entities: [], made: ref });
      showEntity();
    },
    select(index) {
      editor.selectMany(index === null ? [] : [index], index);
    },
    selectMany(indices, active, face = null, elements = []) {
      const all = [...new Set(indices)];
      const index = active !== null && all.includes(active) ? active : all.length ? all[all.length - 1] : null;
      const same = editor.selected === index && all.length === editor.selection.length && all.every((i) => editor.selection.includes(i));
      const kept = index === null ? null : face;
      const sameElements = JSON.stringify(elements) === JSON.stringify(editor.elements);
      if (same && editor.made === null && editor.face === kept && sameElements) return;
      editor.made = null;
      editor.selected = index;
      editor.selection = all;
      editor.face = kept;
      editor.elements = elements;
      if (helper && ready) helper.send(selectCommand());
      // The palette tells how many faces it would finish.
      if (!sameElements && current === editor) changed.fire(undefined);
      showEntity();
      // Picked (in the Scene panel too, which doesn't make this tab
      // active): Properties shows it, whatever it followed before (a
      // content browser's selection). It isn't opened: a double-click does
      // that (`showProperties`).
      if (index !== null) properties.follow(source);
    },
    // A double-click (in the viewport, or on a Scene panel row): the
    // Properties view opened on what's selected, without taking focus.
    showProperties() {
      if (editor.selected === null && editor.made === null) return;
      properties.follow(source);
      properties.reveal();
    },
    // The whole text replaced, as one edit (one Ctrl+Z), unsaved. Not
    // while the scene plays (locked until it stops).
    async edit(after) {
      if (textOf(document) === after) return true;
      if (editor.playing) {
        vscode.window.showInformationMessage(PLAYING);
        return false;
      }
      const edit = new vscode.WorkspaceEdit();
      edit.replace(document.uri, new vscode.Range(document.positionAt(0), document.positionAt(document.getText().length)), after);
      const done = await vscode.workspace.applyEdit(edit);
      if (!done) log.appendLine(`scene editor: ${file}: couldn't change the file`);
      return done;
    },
    // The playhead, in the Timeline's animation: the helper draws that
    // animation's tracks at it (the others at the file's values), and
    // animated values are keyed there.
    time: 0,
    animation: sceneText.MAIN,
    setTime(seconds, animation = editor.animation) {
      if (!Number.isFinite(seconds) || seconds < 0 || typeof animation !== "string" || animation === "") return;
      // After a preview's layers, the playhead again even if it hasn't moved.
      if (seconds === editor.time && animation === editor.animation && !layered) return;
      layered = false;
      const switched = animation !== editor.animation;
      editor.time = seconds;
      editor.animation = animation;
      if (helper && ready) helper.send({ type: "time", seconds, animation });
      if (switched) showEntity(); // which values are animated
    },
    // A state machine preview's frame: these animations at their times,
    // blended (the State Machines view runs the machine); the next
    // `setTime` shows the playhead again.
    showLayers(layers) {
      layered = true;
      if (helper && ready) helper.send({ type: "layers", layers });
    },
    // The palette's tiles for a CSG object: the game's face brush types,
    // and the materials the object is finished with (its own brush's and
    // its faces'; another reaches it by a drop on a face).
    faceTypeNames: () =>
      brushTypes
        .brushTypes(dir, sceneText.helperRun(dir), () => {
          if (disposed) return;
          showEntity();
          if (current === editor) changed.fire(undefined); // the palette too
        }, { log: (/** @type {string} */ line) => log.appendLine(line) })
        .faceTypes.map((t) => t.name),
    materialPaths: () => sceneText.csgMaterials(pending ?? textOf(document), editor.selected, file),
    // A palette tile clicked in brush mode on a CSG object: the faces
    // selected (Shift-click) finished with its brush, or (`remove`) their
    // brushes taken away; one edit.
    async applyFaceBrush(kind, remove) {
      const faces = editor.elements.filter((e) => typeof e.face === "string");
      if (!faces.length) {
        vscode.window.showInformationMessage(
          editor.csgMode === "face" ? "Click the face to finish first, then the brush." : "Switch to face mode (Tab), click the face to finish, then the brush.",
        );
        return;
      }
      const brush = remove ? null : palette.faceBrushOf(kind, file);
      if (!remove && !brush) return;
      const done = await editor.change((text) => sceneText.setFaceBrushes(text, faces, brush));
      if (!done) notify.errors().error(`faces ${file}`, `couldn't write the faces' brushes into ${path.basename(file)}.`);
    },
    // An edit made from the text as it is (Properties' changes written first); false if `make` can't.
    async change(make) {
      await commit();
      const after = make(textOf(document));
      return after !== null && editor.edit(after);
    },
    history: (command) => history(command),
    // Playing (the toolbar's ▶; the helper said so): edits wait for Stop.
    playing: false,
    behaviourBlocks: null,
    tags: [],
    signals: null,
    gameEnums: null,
    componentFields: {},
  };
  /** What's selected, as the helper takes it (`select`). */
  function selectCommand() {
    return {
      type: "select",
      entity: editor.selected,
      entities: editor.selection,
      ...(editor.face ? { face: editor.face } : {}),
      ...(editor.elements.length ? { elements: editor.elements } : {}),
    };
  }
  editors.add(editor);
  current = editor;
  changed.fire(undefined);
  // The content browser goes inside the scene: shown now it's opened (from
  // the Explorer, say); only pointed there when its tab comes forward
  // again, so the bottom panel stays on the Timeline or State Machines.
  /** @param {boolean} show */
  const browse = (show) => {
    // Required here: contentPanel and this file reach each other.
    require("./contentPanel")
      .showContent(context, dir, log, rel, path.posix.dirname(file) === "." ? "" : path.posix.dirname(file), undefined, { inside: file, show })
      // Showing it the first time focuses it: the keys back to the editor (W/E/R).
      .then(() => show && vscode.commands.executeCommand("workbench.action.focusActiveEditorGroup"))
      .catch((/** @type {any} */ err) => log.appendLine(`content browser: ${err}`));
  };
  // (Not when it's opened for its tab: the content browser asked.)
  browse(!require("./sceneParts").waiting(document.uri.fsPath));
  // The content folder, for asset fields and their pickers: listed now and
  // again a little after it changes (this scene as it is in the editor).
  const sendAssets = () => {
    properties.setContext(source, assetListing.assets(contentRoot, out, { file, text: textOf(document) }));
  };
  sendAssets();
  const assetsWatch = assetListing.watch(contentRoot, out, sendAssets);
  properties.track(source);
  properties.follow(source);
  panel.onDidChangeViewState(() => {
    // A hidden tab's scene isn't drawn (its root `Disabled` in the helper).
    if (helper && ready) helper.send({ type: "visible", on: panel.visible });
    if (panel.active) properties.follow(source);
    if (panel.active) recentScenes.record(document.uri.fsPath);
    if (panel.active && current !== editor) {
      current = editor;
      changed.fire(undefined);
      browse(false);
    }
  });

  /**
   * The face whose brush Properties shows: the one face selected in
   * geometry edit (an element: its primitive and name), or null.
   * @returns {{ entity: number, face: string } | null}
   */
  const selectedFace = () => {
    const faces = editor.elements.filter((e) => typeof e.face === "string");
    if (faces.length !== 1 || editor.elements.length !== 1) return null;
    return { entity: faces[0].entity, face: /** @type {string} */ (faces[0].face) };
  };

  /** The selected entity, as the text has it (changes not yet written included), to the Properties tab. */
  const showEntity = () => {
    const text = pending ?? textOf(document);
    let own = editor.selected === null ? null : sceneText.entityModel(text, editor.selected, editor.animation, defaults);
    // A face selected in geometry edit: its brush, first.
    const at = selectedFace();
    const face = own && at ? sceneText.faceModel(text, at.entity, at.face, faceTypes()) : null;
    if (own && face) own = { ...own, components: [face, ...own.components] };
    const model = editor.made
      ? sceneText.madeModel(
          editor.made.ref,
          editor.made.components,
          defaults,
          (sceneText.entities(text)[editor.made.ref.grid] || { name: null }).name,
        )
      : own && brushComponents && brushComponents.entity === editor.selected
        ? sceneText.withBrushComponents(own, brushComponents.components, defaults)
        : own;
    const state = {
      type: "entity",
      source: source.key,
      model: model && {
        ...sceneText.withLayers(withChoices(withEffects(sceneText.withoutToolFields(model, toolFields), text), choices), layerFields, collisionLayers),
        file: path.basename(file),
        scene: file,
        available: components,
        rust_behaviours: rustBehaviours,
        // Load errors are notifications now (notify.js), not shown here.
        error: null,
        playing: editor.playing,
      },
    };
    properties.update(source, state);
  };

  /**
   * The scene as it is now, to the helper: the components an edit changed,
   * put on their entities there; all of it, made again, if it changed more.
   * @param {string} text
   */
  const showText = (text) => {
    if (!helper || !ready || text === shown) return;
    const components = shown === null ? null : sceneText.componentEdits(shown, text);
    helper.send(components ? { type: "components", text, components } : { type: "scene", text });
    shown = text;
  };
  const sendScene = () => showText(textOf(document));
  const start = () => {
    if (helper || disposed) return;
    ready = false;
    post({ type: "event", event: { type: "starting" } });
    // The project's helper, shared by its scene tabs (sharedHelper.js):
    // this tab opened in it, its commands and events this tab's. Its
    // engine shows under Workstreams through its pipes.
    const handle = sharedHelper.attach({
      key: path.resolve(dir),
      run: sceneText.helperRun(dir),
      path: file,
      start: materialPreview.startPreview,
      onEvent: (/** @type {any} */ event) => {
        if (helper !== handle || disposed || !event) return;
        switch (event.type) {
          case "ready":
            ready = true;
            editor.voxelKinds = Array.isArray(event.voxel_kinds) ? event.voxel_kinds.filter((k) => typeof k === "string") : [];
            editor.voxelSets = Array.isArray(event.voxel_sets)
              ? event.voxel_sets
                  .filter((s) => s && typeof s.name === "string" && Array.isArray(s.kinds))
                  .map((s) => ({ name: s.name, kinds: s.kinds.filter((k) => typeof k === "string") }))
              : [];
            editor.paintSets = [];
            editor.paintBase = null;
            editor.voxelIcons = Array.isArray(event.voxel_icons)
              ? event.voxel_icons.filter((i) => i && typeof i.kind === "string" && typeof i.image === "string")
              : [];
            if (current === editor) changed.fire(undefined);
            if (editor.playing) {
              // A new helper isn't playing.
              editor.playing = false;
              showEntity();
            }
            layered = false; // a new helper shows the playhead
            drops.length = 0; // and won't answer the last one's drops
            dropsAnswered = dropsAsked;
            components = Array.isArray(event.components) ? event.components : [];
            rustBehaviours = Array.isArray(event.rust_behaviours) ? event.rust_behaviours : [];
            choices = event.choices && typeof event.choices === "object" ? event.choices : {};
            defaults = event.defaults && typeof event.defaults === "object" ? event.defaults : {};
            toolFields = event.tool_fields && typeof event.tool_fields === "object" ? event.tool_fields : {};
            collisionLayers = sceneText.layersInfo(event.collision_layers);
            layerFields = event.layer_fields && typeof event.layer_fields === "object" ? event.layer_fields : {};
            brushComponents = null; // the new helper says them again
            effects = {};
            loadError = null;
            notify.errors().settled(`scene ${file}`);
            // The game's own blocks and tags, for the Behaviours view.
            editor.behaviourBlocks = Array.isArray(event.behaviour_blocks) ? event.behaviour_blocks : [];
            editor.tags = Array.isArray(event.tags) ? event.tags : [];
            editor.signals = Array.isArray(event.signals) ? event.signals : null;
            editor.gameEnums = event.game_enums ?? null;
            editor.componentFields = Object.fromEntries(
              components.map((c) => [c, (Array.isArray(defaults[c]) ? defaults[c] : []).map((/** @type {any} */ d) => d.field)]),
            );
            if (current === editor) changed.fire(undefined);
            // The project's live settings: their schema kept for Properties,
            // the config as it is now to the helper (it starts from disk's).
            projectSettings.described(dir, event.settings || []).catch((err) => log.appendLine(`project settings: ${err}`));
            projectSettings.configText(dir).then((text) => {
              if (helper === handle) handle.send({ type: "config", text });
            });
            showEntity();
            if (size) handle.send(size);
            if (gizmo) handle.send(gizmo);
            if (brush) handle.send(brush);
            if (csgEdit) handle.send(csgEdit);
            if (paint) handle.send(paint);
            if (!panel.visible) handle.send({ type: "visible", on: false });
            shown = null; // a new helper has none
            sendScene();
            // Always: without it the helper draws every animation's
            // tracks, while a gizmo move is keyed only into the Timeline's
            // animation (else written as the entity's own value, which
            // another animation's track then puts back).
            handle.send({ type: "time", seconds: editor.time, animation: editor.animation });
            handle.send(
              editor.made
                ? { type: "select", entity: null, made: editor.made.ref }
                : selectCommand(),
            );
            break;
          case "moved":
            // One per entity a drag moved, all but the last `more`: one edit.
            movedBatch.push(event);
            if (!event.more) moved(movedBatch.splice(0));
            break;
          case "reshaped":
          case "resized":
            // Geometry edit pushed a face or moved vertices: one per primitive, all but the last `more`: one edit.
            resizedBatch.push(event);
            if (!event.more) resized(resizedBatch.splice(0));
            break;
          case "made_components":
            // The selected override's components (the brush's too), for Properties.
            if (Number.isInteger(event.entity) && Array.isArray(event.components)) {
              brushComponents = { entity: event.entity, components: event.components };
              if (editor.selected === event.entity) showEntity();
            }
            break;
          case "placed": {
            // Where a drop lands (asked by `asset_drop`): made in the text, selected.
            dropsAnswered += 1;
            const drop = drops.shift();
            if (!drop || !Array.isArray(event.point)) break;
            const entity = Number.isInteger(event.entity) ? event.entity : null;
            /** @type {number | null} */
            let index = null;
            /** @type {string | null} */
            let problem = null;
            editor
              .change((text) => {
                const result =
                  drop.kind === "add"
                    ? sceneText.addAt(text, { what: drop.what || "", path: drop.path, point: event.point, file, entity })
                    : sceneText.dropAsset(text, { ...drop, point: event.point, entity, file, face: typeof event.face === "string" ? event.face : null });
                if ("error" in result) {
                  problem = result.error;
                  return null;
                }
                index = result.index;
                return result.text;
              })
              .then((done) => {
                if (done && index !== null) {
                  // A prefab placed: first among the menu's prefabs.
                  if (drop.path && drop.path.endsWith(".prefab.toml")) sceneMenu.recordPrefab(path.join(contentRoot, ...drop.path.split("/")));
                  editor.select(index);
                  picked.fire({ editor, index });
                } else if (problem) vscode.window.showInformationMessage(problem);
              });
            break;
          }
          case "brush_sets": {
            // Content brush sets the painted grid names, loaded
            // (docs/design/content-brushes.md): their brushes are painted
            // as the game's types are, their tiles their icons.
            const merged = palette.withBrushSets(editor, event.sets, event.icons);
            editor.voxelKinds = merged.voxelKinds;
            editor.voxelSets = merged.voxelSets;
            editor.voxelIcons = merged.voxelIcons;
            panel.webview.postMessage({ type: "paint-allowed", kinds: palette.allowedKinds(editor), base: editor.paintBase });
            if (current === editor) changed.fire(undefined);
            break;
          }
          case "paint_sets":
            editor.paintSets = Array.isArray(event.sets) ? event.sets.filter((s) => typeof s === "string") : [];
            editor.paintBase = typeof event.base === "string" ? event.base : null;
            panel.webview.postMessage({ type: "paint-allowed", kinds: palette.allowedKinds(editor), base: editor.paintBase });
            if (current === editor) changed.fire(undefined);
            break;
          case "made":
            editor.madeList = Array.isArray(event.entities)
              ? event.entities.filter((e) => e && typeof e === "object" && e.made && typeof e.made === "object")
              : [];
            if (current === editor) changed.fire(undefined);
            break;
          case "picked": {
            if (event.made && typeof event.made === "object") {
              // An entity a brush made: the helper selected it, alone.
              editor.selected = null;
              editor.selection = [];
              editor.face = null;
              editor.elements = [];
              editor.made = { ref: event.made, components: Array.isArray(event.components) ? event.components : [] };
              showEntity();
              properties.follow(source);
              picked.fire({ editor, index: null, made: event.made });
              break;
            }
            // A click in the viewport: the helper selected it already
            // (a Ctrl/Cmd-click: added to the selection, or taken away).
            const index = Number.isInteger(event.entity) ? event.entity : null;
            const all = Array.isArray(event.entities) ? event.entities.filter(Number.isInteger) : index === null ? [] : [index];
            editor.selectMany(all, index, typeof event.face === "string" ? event.face : null, validElements(event.elements));
            picked.fire({ editor, index });
            break;
          }
          case "error":
            shown = null; // it kept the last good text
            loadError = typeof event.message === "string" ? event.message : null;
            // A notification, if it's still wrong in a moment (typing the
            // text is wrong at almost every keystroke); once per error.
            if (loadError !== null) notify.errors().later(`scene ${file}`, `${path.basename(file)}: ${loadError}`, ERROR_DELAY_MS);
            break;
          case "effects":
            // The scene's effects' settings, loaded or changed.
            effects = event.effects && typeof event.effects === "object" ? event.effects : {};
            showEntity();
            break;
          case "collision_layers":
            // The config's layers edited: offered at once.
            collisionLayers = sceneText.layersInfo(event.collision_layers);
            showEntity();
            break;
          case "loaded":
            notify.errors().settled(`scene ${file}`);
            if (loadError !== null) {
              loadError = null;
            }
            break;
          case "playing":
            editor.playing = !!event.on;
            showEntity();
            break;
          case "dumped":
            if (typeof event.text === "string") saveDump(document.uri, event.text, event.warnings);
            break;
          case "voxels_painted":
            // The painting tool's cells, written into the grid (one edit each:
            // undone a stroke at a time). Drawn already: the helper has them.
            // Overrides of cells it erased or repainted go in the same edit.
            if (Number.isInteger(event.grid)) {
              const gone = Array.isArray(event.gone) ? event.gone.filter((i) => Number.isInteger(i) && i !== event.grid) : [];
              editor.change((text) => {
                const component = event.component === "PixelGrid" ? "PixelGrid" : "VoxelGrid";
                const painted = sceneText.setVoxels(text, event.grid, event.palette, event.cells, component);
                return painted === null || !gone.length ? painted : sceneText.deleteEntity(painted, gone);
              });
            }
            break;
          case "stopped":
            helper = undefined;
            ready = false;
            editor.madeList = [];
            if (editor.playing) {
              editor.playing = false;
              showEntity();
            }
            break;
        }
        post({ type: "event", event });
      },
      log: (line) => log.appendLine(line),
    });
    helper = handle;
  };
  const stop = () => {
    const handle = helper;
    helper = undefined;
    ready = false;
    if (handle) handle.stop();
  };

  /** `moved` events of a drag still coming (`more`). @type {any[]} */
  const movedBatch = [];
  /** `resized` events of a drag still coming (`more`). @type {any[]} */
  const resizedBatch = [];

  /**
   * Geometry edit let go of a face it pushed or vertices it moved: each
   * primitive's new shape (a box's or wedge's size and translation, or a
   * mesh) into the text, as one edit (one Ctrl+Z).
   * @param {any[]} events
   */
  const resized = async (events) => {
    const vector = (/** @type {any} */ v) => Array.isArray(v) && v.length === 3 && v.every(Number.isFinite);
    await commit(); // values from the Properties tab first
    let text = textOf(document);
    for (const event of events) {
      if (!Number.isInteger(event.entity)) continue;
      if (event.type === "reshaped") {
        const after = sceneText.setCsgMesh(text, event.entity, event.vertices, event.faces, event.names, event.made);
        if (after === null) log.appendLine(`scene editor: ${file}: primitive ${event.entity} not reshaped`);
        else text = after;
        continue;
      }
      if (!vector(event.size) || !vector(event.translation)) continue;
      const after = sceneText.setCsgSize(text, event.entity, event.shape, event.size, event.translation);
      if (after === null) {
        log.appendLine(`scene editor: ${file}: no primitive ${event.entity} to resize`);
        continue;
      }
      text = after;
    }
    await editor.edit(text);
  };

  /**
   * The gizmo let go: what it changed of each entity it moved
   * (`translation`, `rotation_degrees` or `scale`) into the text, as one
   * edit (one Ctrl+Z).
   * @param {any[]} events
   */
  const moved = async (events) => {
    const vector = (/** @type {any} */ v) => Array.isArray(v) && v.length === 3 && v.every(Number.isFinite);
    await commit(); // values from the Properties tab first
    let text = textOf(document);
    /** An override written for a moved entity a brush made: selected after. @type {number | null} */
    let overridden = null;
    for (const event of events) {
      let index = event.entity;
      /** @type {any} */
      const change = {};
      for (const key of ["translation", "rotation_degrees", "scale"]) if (vector(event[key])) change[key] = event[key];
      if (!Number.isInteger(index) || Object.keys(change).length === 0) continue;
      if (event.made && typeof event.made === "object") {
        // A brush's entity: written as an override of it (its Transform as it was, then moved).
        const components = editor.made ? editor.made.components : [];
        const added = sceneText.addOverride(text, event.made, components, ["Transform"]);
        if (!added) continue;
        text = added.text;
        index = added.index;
        overridden = index;
      }
      // An animated value is keyed at the playhead instead.
      const entity = sceneText.entities(text)[index];
      const animated = sceneText.trackFields(text, entity ? entity.name : null, editor.animation);
      for (const key of Object.keys(change)) {
        if (!entity || entity.name === null || !animated.has(`Transform.${key}`)) continue;
        const keyed = sceneText.keyTrack(text, editor.animation, entity.name, `Transform.${key}`, editor.time, change[key]);
        if (keyed !== null) {
          text = keyed;
          delete change[key];
        }
      }
      if (Object.keys(change).length) text = withBrushCopy(text, index, "Transform");
      const after = Object.keys(change).length ? sceneText.setTransform(text, index, change) : text;
      if (after === null) {
        log.appendLine(`scene editor: ${file}: no entity ${index} to move`);
        continue;
      }
      text = after;
    }
    if ((await editor.edit(text)) && overridden !== null) {
      editor.select(overridden);
      picked.fire({ editor, index: overridden });
    }
  };

  /** Write the changes waiting in `pending` into the document (one edit). */
  const commit = async () => {
    clearTimeout(commitTimer);
    const text = pending;
    pending = null;
    if (text !== null) await editor.edit(text);
  };

  /**
   * A change made in the Properties tab to entity `index` (crates/okami-webview/src/entity.rs,
   * `EntityChange`): a value is drawn at once and written once changes pause; the rest are
   * written at once.
   * @param {number} index @param {any} change
   */
  const change = async (index, change) => {
    if (!Number.isInteger(index) || !change || typeof change.kind !== "string") return;
    if (editor.playing) {
      vscode.window.showInformationMessage(PLAYING);
      showEntity(); // the form's own copy back
      return;
    }
    if (editor.made) {
      // An entity a brush made: its override written first (with the
      // component edited, as it is), selected, then changed as any other.
      const made = editor.made;
      if (change.kind === "remove_component") {
        vscode.window.showInformationMessage(`${made.ref.name} is the brush's: its components come from the brush.`);
        showEntity();
        return;
      }
      const carry = change.kind === "set" || change.kind === "key" ? [String(change.component)] : [];
      const added = sceneText.addOverride(pending ?? textOf(document), made.ref, made.components, carry);
      if (!added) {
        showEntity();
        return;
      }
      pending = added.text;
      index = added.index;
      editor.made = null;
      editor.selected = index;
      editor.selection = [index];
      editor.elements = [];
      showText(added.text);
      if (helper && ready) helper.send({ type: "select", entity: index, entities: [index] });
      picked.fire({ editor, index });
    }
    let text = pending ?? textOf(document);
    // The selected face's section: its brush, a line of the primitive's CsgShape.
    if (typeof change.component === "string" && change.component.startsWith(sceneText.FACE_SECTION)) {
      const face = change.component.slice(sceneText.FACE_SECTION.length);
      // Written into the face's primitive (geometry edit selects its object).
      const at = selectedFace();
      if (at && at.face === face) index = at.entity;
      const after =
        change.kind === "set" && typeof change.key === "string"
          ? sceneText.setFaceField(text, index, face, change.key, change.value)
          : change.kind === "remove_component"
            ? sceneText.setFaceBrush(text, index, face, null)
            : null;
      if (change.kind === "key") vscode.window.showInformationMessage("A face's brush isn't animated.");
      if (after === null) {
        if (change.kind !== "key") vscode.window.showWarningMessage(`The ${face} face's brush couldn't be written (are the faces written as one table?).`);
        showEntity();
        return;
      }
      pending = after;
      showText(after);
      clearTimeout(commitTimer);
      commitTimer = setTimeout(commit, COMMIT_MS);
      return;
    }
    /** `after` drawn at once, written once changes pause. @param {string} after */
    const later = (after) => {
      pending = after;
      showText(after);
      clearTimeout(commitTimer);
      commitTimer = setTimeout(commit, COMMIT_MS);
    };
    const firstEffect = () => {
      const [first] = sceneMenu.listEffects(contentRoot);
      return first ? `particles = ${JSON.stringify(first)}` : "";
    };
    // A component an override has from its brush, not the file: copied whole first.
    if ((change.kind === "set" || change.kind === "key") && typeof change.component === "string") {
      text = withBrushCopy(text, index, change.component);
    }
    if (change.kind === "remove_component" && brushComponents && brushComponents.entity === index) {
      const entity = sceneText.entities(text)[index];
      if (entity && !entity.components.includes(String(change.component))) {
        vscode.window.showInformationMessage(`${change.component} is the brush's: an override can't take it away.`);
        showEntity();
        return;
      }
    }
    /** @type {string | null} */
    let after = null;
    switch (change.kind) {
      case "set": {
        const setting = change.component === "ParticleEmitter" && typeof change.key === "string" && /^values\.(.+)$/.exec(change.key);
        if (setting) {
          // A setting of its effect: one of its `values` (null: the effect's again).
          const info = Object.values(effects).flatMap((e) => e.values).find((v) => v.field === setting[1]);
          after = sceneText.setEffectValue(text, index, setting[1], change.value, info ? info.value : "");
          if (after === null) break;
          later(after);
          return;
        }
        if (change.value === null && typeof change.key === "string") {
          // Taken out of the file (a mask back to the collision matrix's).
          after = sceneText.removeComponentKey(text, index, String(change.component), change.key);
          break;
        }
        const model = sceneText.entityModel(text, index, editor.animation, defaults);
        const component = model && model.components.find((c) => c.name === change.component);
        const field = component && component.fields.find((f) => f.key === change.key);
        const value = sceneText.formatValue(change.value, field ? field.text : "");
        if (value === null || typeof change.key !== "string") break;
        after =
          field && field.animated && model && model.name !== null
            ? // Animated: keyed at the playhead, the entity's own value kept.
              sceneText.keyTrack(text, editor.animation, model.name, `${change.component}.${change.key}`, editor.time, change.value)
            : sceneText.setComponentKey(text, index, change.component, change.key, value);
        if (after !== null) later(after);
        return;
      }
      case "behaviours": {
        // The behaviours it runs (Properties' Behaviour section): drawn at once, written once changes pause.
        after = sceneText.setBehaviours(text, index, change.runs);
        if (after !== null) later(after);
        return;
      }
      case "rename":
        after = typeof change.name === "string" ? sceneText.renameEntity(text, index, change.name.trim()) : null;
        if (after === null) vscode.window.showWarningMessage(`"${change.name}" is empty or another entity's name.`);
        break;
      case "add_component":
        // (An emitter gives off something: the project's first effect, to change.)
        after = sceneText.addComponent(text, index, String(change.component), change.component === "ParticleEmitter" ? firstEffect() : "");
        break;
      case "remove_component":
        after = sceneText.removeComponent(text, index, String(change.component));
        break;
      case "key": {
        // The key button: the value keyed at the playhead (a new track if it has none).
        const entity = sceneText.entities(text)[index];
        if (entity && entity.name === null) {
          vscode.window.showWarningMessage("Name the entity to animate it: tracks name their entity.");
          break;
        }
        const field = `${change.component}.${change.key}`;
        after = entity ? sceneText.keyTrack(text, editor.animation, entity.name || "", field, editor.time, change.value) : null;
        if (after === null) vscode.window.showWarningMessage(`${field} can't be keyed: its track's keys aren't readable here.`);
        break;
      }
    }
    if (after === null) {
      showEntity(); // the view's own copy back to the text's
      return;
    }
    pending = after;
    await commit();
  };

  /**
   * Undo or redo in the Properties tab: the document's (VS Code runs it on
   * the active editor, so this tab is shown first).
   * @param {"undo" | "redo"} command
   */
  const history = async (command) => {
    await commit();
    panel.reveal(panel.viewColumn, false);
    await vscode.commands.executeCommand(command);
  };

  // The text changed (an edit here, an undo, the text editor): drawn as it is.
  /** @type {NodeJS.Timeout | undefined} */
  let sendTimer;
  const onChange = vscode.workspace.onDidChangeTextDocument((event) => {
    if (event.document !== document || disposed) return;
    if (pending !== null && textOf(document) !== pending) {
      // Edited elsewhere meanwhile (the text, the Scene panel): that wins.
      clearTimeout(commitTimer);
      pending = null;
    }
    clearTimeout(sendTimer);
    sendTimer = setTimeout(sendScene, SEND_MS);
    if (current === editor) changed.fire(undefined);
    showEntity();
  });

  // Assets dragged onto the viewport (assetDrag.js).
  const assetDrops = assetDrag.addTarget({ post, visible: () => panel.visible });
  // The project's config as edited (Properties, typed, undone): shown at once.
  const configWatch = projectSettings.onConfig((change) => {
    if (change.dir === dir && helper) helper.send({ type: "config", text: change.text });
  });
  panel.onDidDispose(() => {
    configWatch.dispose();
    assetDrops.dispose();
    disposed = true;
    editors.delete(editor);
    if (current === editor) {
      current = [...editors].pop();
      changed.fire(undefined);
    }
    onChange.dispose();
    clearTimeout(sendTimer);
    // Values still waiting are written (the document outlives the tab).
    commit();
    assetsWatch.dispose();
    properties.forget(source);
    stop();
  });
  panel.webview.onDidReceiveMessage((message) => {
    switch (message && message.type) {
      case "ready":
        panel.webview.postMessage({ type: "palette-keys", keys: paletteKeys });
        panel.webview.postMessage({ type: "paint-allowed", kinds: palette.allowedKinds(editor), base: editor.paintBase });
        start();
        return;
      case "restart":
        // Every tab's helper is this one's: started again for them all.
        if (helper) helper.restart();
        else start();
        return;
      case "show_properties":
        editor.showProperties();
        return;
      case "clipboard": {
        // Ctrl/Cmd+C, X, V, D and Delete in the viewport: the Scene panel's commands
        // (sceneTree.js), on this editor (it's the current one); the
        // keyboard stays here.
        /** @type {Record<string, string>} */
        const commands = {
          copy: "okami.sceneCopy",
          cut: "okami.sceneCut",
          paste: "okami.scenePaste",
          duplicate: "okami.sceneDuplicate",
          delete: "okami.sceneDelete",
        };
        const command = commands[String(message.action)];
        if (!command || current !== editor) return;
        vscode.commands.executeCommand(command).then(
          () => panel.reveal(undefined, false),
          (err) => log.appendLine(`scene editor: ${message.action}: ${err}`),
        );
        return;
      }
      case "context_menu": {
        // A right click that didn't drag: the menu, with this content's prefabs.
        if (editor.playing) return;
        const shown = sceneMenu.menu(contentRoot, file);
        panel.webview.postMessage({ type: "context-menu", clientX: message.clientX, clientY: message.clientY, x: message.x, y: message.y, ...shown });
        return;
      }
      case "add_entity": {
        // Picked in the menu: placed on the ground under the click, as a drop is.
        const what = String(message.what || "");
        const named = what === "prefab" || what === "particles";
        const asset = named && typeof message.path === "string" ? message.path : undefined;
        if (named && !asset) return;
        if (editor.playing) {
          vscode.window.showInformationMessage(PLAYING);
          return;
        }
        if (!helper || !ready) {
          vscode.window.showInformationMessage("The scene editor's helper isn't running yet: try again once the scene shows.");
          return;
        }
        drops.push({ kind: "add", what, path: asset });
        helper.send({ type: "place", x: Number(message.x) || 0, y: Number(message.y) || 0 });
        return;
      }
      case "asset_drop": {
        // From this content folder only: a path elsewhere means nothing here.
        if (message.root !== projects.pathKey(contentRoot)) {
          vscode.window.showInformationMessage("That's from another content folder: drop assets of this scene's own.");
          return;
        }
        if (typeof message.path !== "string") return;
        if (editor.playing) {
          vscode.window.showInformationMessage(PLAYING);
          return;
        }
        if (!helper || !ready) {
          vscode.window.showInformationMessage("The scene editor's helper isn't running yet: drop it again once the scene shows.");
          return;
        }
        drops.push({ kind: String(message.kind || ""), path: message.path });
        helper.send({ type: "place", x: Number(message.x) || 0, y: Number(message.y) || 0 });
        // An older helper doesn't know `place` and never answers.
        const mine = ++dropsAsked;
        setTimeout(() => {
          if (!disposed && dropsAnswered < mine && drops.length > 0) {
            drops.length = 0;
            vscode.window.showWarningMessage("The scene editor's helper didn't answer the drop: close and reopen the scene to restart it.");
          }
        }, 5000);
        return;
      }
      case "face-brush-key": {
        // Face mode: a number key, the palette's brush of that number on the selected face.
        const kind = paletteKeys[String(message.digit)];
        if (typeof kind === "string" && /^(type|material):/.test(kind)) void editor.applyFaceBrush(kind, false);
        else vscode.window.showInformationMessage(`No face brush has the number ${message.digit}: hover a Brush Palette tile and press it to give it.`);
        return;
      }
      case "command": {
        const command = message.command;
        if (!command || typeof command.type !== "string") return;
        if (command.type === "resize") {
          size = command;
          properties.noteEditorSize(command.width, command.height);
        }
        if (command.type === "gizmo") gizmo = command;
        if (command.type === "brush") brush = command;
        if (command.type === "csg_edit") {
          csgEdit = command;
          editor.csgMode = typeof command.mode === "string" ? command.mode : "object";
          editor.csgGeometry = editor.csgMode !== "object";
          // The helper selects the object in face and vertex mode, and clears the
          // elements out of it: it says so (`picked`).
          if (current === editor) changed.fire(undefined);
        }
        if (command.type === "paint") {
          paint = command;
          editor.paintKind = typeof command.kind === "string" ? command.kind : null;
          if (current === editor) changed.fire(undefined);
        }
        if (helper) helper.send(command);
        return;
      }
    }
  });
  panel.webview.html = pageHtml(panel.webview, media);
}

/**
 * The world the helper dumped (the toolbar's dump button: the played world
 * during Play), saved where the user says: beside the scene to start with.
 * @param {vscode.Uri} scene @param {string} text @param {unknown} warnings
 */
async function saveDump(scene, text, warnings) {
  const base = sceneStem(scene.fsPath);
  const stamp = new Date().toISOString().slice(0, 19).replace(/[-:]/g, "").replace("T", "-");
  const target = await vscode.window.showSaveDialog({
    defaultUri: vscode.Uri.file(path.join(path.dirname(scene.fsPath), `${base}.dump-${stamp}.scene.toml`)),
    filters: { Scene: ["toml"] },
    title: "Save the world as a scene",
  });
  if (!target) return;
  try {
    await vscode.workspace.fs.writeFile(target, Buffer.from(text, "utf8"));
  } catch (err) {
    vscode.window.showErrorMessage(`Couldn't save the dump: ${err}`);
    return;
  }
  const left = Array.isArray(warnings) ? warnings.length : 0;
  const note = left > 0 ? ` (${left} thing${left === 1 ? "" : "s"} left out: see the comments at its top)` : "";
  vscode.window.showInformationMessage(`Saved the world as ${path.basename(target.fsPath)}${note}.`, "Open").then((open) => {
    if (open) vscode.commands.executeCommand("vscode.openWith", target, VIEW_TYPE);
  });
}

/** The gizmo modes' toolbar icons (16 × 16, drawn in the text colour): mode, tooltip, SVG. */
const ICONS = [
  [
    "translate",
    "Move along an axis (W)",
    // Four arrows out from the middle.
    `<svg viewBox="0 0 16 16"><path d="M8 1.5v13M1.5 8h13M6 3.5l2-2 2 2M6 12.5l2 2 2-2M3.5 6l-2 2 2 2M12.5 6l2 2-2 2"/></svg>`,
  ],
  [
    "rotate",
    "Turn around an axis (E)",
    // Most of a circle, an arrowhead at its end.
    `<svg viewBox="0 0 16 16"><path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9"/><path d="M12.4 1.6v2.9H9.5"/></svg>`,
  ],
  [
    "scale",
    "Scale along its axes, or evenly from the middle (R)",
    // A small box in a corner, an arrow out to the opposite corner.
    `<svg viewBox="0 0 16 16"><rect x="1.5" y="8.5" width="6" height="6"/><path d="M7.5 8.5l7-7M10 1.5h4.5V6"/></svg>`,
  ],
  [
    "paint",
    "Brush mode (B): on the selected grid, paint its cells with the kind chosen (click or drag against a face to add, Ctrl/Cmd to erase; right-drag turns the view); nothing selected, clicks select",
    // A paintbrush: a handle, its ferrule, the bristles' tip.
    `<svg viewBox="0 0 16 16"><path d="M14.5 1.5L8 8M9.5 9.5l-3-3M6.5 6.5c-2 0-3 1.2-3 3 0 1.6-.7 2.8-2 3.5 2.6.8 6.3.6 7.6-1.7.6-1.1.5-2.4-.1-3.3"/></svg>`,
  ],
];
/** The painting tool's rectangle toggle's icon: a dashed rectangle, a corner dragged out. */
const RECT_ICON = `<svg viewBox="0 0 16 16"><path d="M1.5 3.5h9v7h-9z" stroke-dasharray="2 1.5"/><path d="M10.5 10.5l4 4M14.5 11v3.5H11"/></svg>`;
/** CSG object mode's icon: a box whole, an arrow at its corner. */
const CSG_OBJECT_ICON = `<svg viewBox="0 0 16 16"><path d="M2.5 5.5l5-2.5 5 2.5v5l-5 2.5-5-2.5zM2.5 5.5l5 2.5 5-2.5M7.5 8v5"/></svg>`;
/** Geometry edit's icon: a box's edges, its corners as dots. */
/** Face mode's icon: a box, its top filled. */
const CSG_FACE_ICON = `<svg viewBox="0 0 16 16"><path d="M2.5 5.5l5-2.5 5 2.5v5l-5 2.5-5-2.5zM7.5 8v5" opacity=".55"/><path d="M2.5 5.5l5-2.5 5 2.5-5 2.5z" fill="currentColor" fill-opacity=".6"/></svg>`;
/** X-ray's icon: an eye. */
const CSG_XRAY_ICON = `<svg viewBox="0 0 16 16"><path d="M1.5 8s2.5-4.5 6.5-4.5S14.5 8 14.5 8s-2.5 4.5-6.5 4.5S1.5 8 1.5 8z"/><circle cx="8" cy="8" r="2"/></svg>`;
/** Vertex mode's icon: a box's edges, its corners as dots. */
const CSG_GEOMETRY_ICON = `<svg viewBox="0 0 16 16"><path d="M2.5 5.5l5-2.5 5 2.5v5l-5 2.5-5-2.5zM2.5 5.5l5 2.5 5-2.5M7.5 8v5" stroke-dasharray="1.5 1.2"/><circle cx="2.5" cy="5.5" r="1.3"/><circle cx="12.5" cy="5.5" r="1.3"/><circle cx="7.5" cy="8" r="1.3"/><circle cx="7.5" cy="13" r="1.3"/></svg>`;
/** The painting tool's replace toggle's icon: two arrows round a square. */
const REPLACE_ICON = `<svg viewBox="0 0 16 16"><rect x="5" y="5" width="6" height="6"/><path d="M2.5 6.5a5.5 5.5 0 0 1 9.4-3.4M13.5 9.5a5.5 5.5 0 0 1-9.4 3.4M12 1v2.3H9.7M4 15v-2.3h2.3"/></svg>`;
/** The snap button's icon: a horseshoe magnet. */
const MAGNET_ICON = `<svg viewBox="0 0 16 16"><path d="M3 2.5v6a5 5 0 0 0 10 0v-6h-3v6a2 2 0 0 1-4 0v-6zM3 5.5h3M10 5.5h3"/></svg>`;
/** The look-through button's icon: a film camera. */
const CAMERA_ICON = `<svg viewBox="0 0 16 16"><rect x="1.5" y="5.5" width="9" height="7" rx="1"/><path d="M10.5 8l4-2.5v6l-4-2.5"/><circle cx="4" cy="3.5" r="1.5"/><circle cx="8" cy="3.5" r="1.5"/></svg>`;
/** The Play button's icons: a triangle, and (playing) a square to stop. */
const PLAY_ICON = `<svg viewBox="0 0 16 16"><path d="M4.5 2.5v11l9-5.5z"/></svg>`;
const STOP_ICON = `<svg viewBox="0 0 16 16"><rect x="3.5" y="3.5" width="9" height="9"/></svg>`;
/** The dump button's icon: an arrow down into a tray. */
const DUMP_ICON = `<svg viewBox="0 0 16 16"><path d="M8 1.5v8.5M4.5 6.5L8 10l3.5-3.5M1.5 10.5v4h13v-4"/></svg>`;
/** The Home button's icon: a house. */
const HOME_ICON = `<svg viewBox="0 0 16 16"><path d="M1.5 7.5L8 1.8l6.5 5.7M3.5 6v8.5h3.5v-4h2v4h3.5V6"/></svg>`;

/**
 * The scene editor's page: the viewport, a toolbar, the status.
 * @param {vscode.Webview} webview @param {vscode.Uri} media
 */
/**
 * `model` with each field the helper gave words for (an enum's) carrying
 * them as `choices`, for a drop-down.
 * @template {{ components: { name: string, fields: { key: string }[] }[] }} M
 * @param {M} model @param {Record<string, Record<string, string[]>>} choices @returns {M}
 */
function withChoices(model, choices) {
  const components = model.components.map((component) => {
    const words = choices[component.name];
    if (!words) return component;
    const fields = component.fields.map((field) =>
      Array.isArray(words[field.key]) ? { ...field, choices: words[field.key] } : field,
    );
    return { ...component, fields };
  });
  return { ...model, components };
}

function pageHtml(webview, media) {
  const nonce = crypto.randomBytes(16).toString("base64");
  const script = webview.asWebviewUri(vscode.Uri.joinPath(media, "sceneView.js"));
  const csp = [
    "default-src 'none'",
    `script-src 'nonce-${nonce}' ${webview.cspSource}`,
    `style-src 'unsafe-inline'`,
    `img-src ${webview.cspSource} data:`,
  ].join("; ");
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
  html, body { margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; background: var(--vscode-editor-background, #1b1b1b);
               font-family: var(--vscode-font-family); font-size: var(--vscode-font-size); color: var(--vscode-foreground); }
  #viewport { position: absolute; inset: 0; touch-action: none; cursor: default; }
  #viewport.dropping { outline: 2px dashed var(--vscode-focusBorder); outline-offset: -2px; }
  .drop-label { display: none; position: fixed; left: 0; top: 0; pointer-events: none; z-index: 10; padding: 3px 8px;
    border-radius: 3px; font: 12px sans-serif; background: var(--vscode-editorWidget-background);
    color: var(--vscode-foreground); border: 1px solid var(--vscode-focusBorder); }
  #view { width: 100%; height: 100%; display: block; user-select: none; }
  #toolbar { position: absolute; top: 6px; right: 6px; display: flex; gap: 4px; }
  /* The snap bar: the magnet and its steps, bottom left. */
  #snap { position: absolute; left: 6px; bottom: 6px; display: flex; gap: 1px; align-items: stretch; }
  button { background: var(--vscode-button-secondaryBackground); color: var(--vscode-button-secondaryForeground);
           border: none; padding: 3px 9px; border-radius: 2px; cursor: pointer; font: inherit; }
  #toolbar button, #snap button { width: 26px; height: 26px; padding: 0; display: flex; align-items: center; justify-content: center; }
  #toolbar svg, #snap svg { width: 16px; height: 16px; fill: none; stroke: currentColor; stroke-width: 1.4;
                 stroke-linecap: round; stroke-linejoin: round; }
  button:hover { background: var(--vscode-button-secondaryHoverBackground); }
  button:disabled { opacity: 0.4; cursor: default; }
  button:disabled:hover { background: var(--vscode-button-secondaryBackground); }
  button.on { background: var(--vscode-button-background); color: var(--vscode-button-foreground); }
  #modes { display: flex; gap: 1px; margin-right: 6px; }
  /* Painting: no paint button for a game without brush types, the kind and replace only while painting. */
  #modes button[data-mode="paint"].none { display: none; }
  #csg-xray.none { display: none; }
  #paint-tools, #csg-tools { display: none; gap: 1px; margin-right: 6px; }
  #paint-tools.on, #csg-tools.on { display: flex; }
  /* What a click does while painting (the keys held), bottom right: the toolbar is top right, the snap
     bar bottom left; at most half the width, wrapping, so it reaches neither however narrow the view. */
  #paint-mode { display: none; position: absolute; right: 6px; bottom: 6px; max-width: 50%; text-align: right; padding: 3px 10px;
                border-radius: 2px; font-size: 12px; pointer-events: none; color: #fff; background: rgba(40, 150, 200, 0.85); }
  #paint-mode.on { display: block; }
  #paint-mode.replace { background: rgba(200, 150, 30, 0.9); }
  #paint-mode.erase { background: rgba(200, 50, 40, 0.9); }
  #snap input { width: 64px; height: 26px; box-sizing: border-box; padding: 0 4px; font: inherit; border-radius: 2px;
                background: var(--vscode-input-background); color: var(--vscode-input-foreground);
                border: 1px solid var(--vscode-input-border, transparent); }
  #snap:not(.on) input { opacity: 0.55; }
  /* Playing: the editing tools wait for Stop. */
  .locked { opacity: 0.4; pointer-events: none; }
  #play.on { background: var(--vscode-button-background); color: var(--vscode-button-foreground); }
  #play svg { fill: currentColor; }
  /* Until the first frame: a spinner and a short line under it, in the middle;
     the helper stopped: why, and Restart. */
  #status-box { position: absolute; inset: 0; pointer-events: none; display: flex; flex-direction: column;
                align-items: center; justify-content: center; gap: 14px; padding: 0 2em; }
  #status-box button { pointer-events: auto; }
  #status { text-align: center; white-space: pre-wrap; color: var(--vscode-descriptionForeground); font-size: 12px; }
  #spinner { width: 30px; height: 30px; border-radius: 50%; box-sizing: border-box;
             border: 3px solid color-mix(in srgb, var(--vscode-foreground) 15%, transparent);
             border-top-color: var(--vscode-progressBar-background, #0e70c0); animation: spin 0.8s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { #spinner { animation-duration: 2.4s; } }
  #restart { display: none; }
  /* The viewport's menu (a right click): VS Code's menu colours. */
  #context-menu { display: none; position: fixed; z-index: 20; min-width: 150px; padding: 4px 0; border-radius: 5px;
                  background: var(--vscode-menu-background, var(--vscode-editorWidget-background));
                  color: var(--vscode-menu-foreground, var(--vscode-foreground));
                  border: 1px solid var(--vscode-menu-border, var(--vscode-widget-border, transparent));
                  box-shadow: 0 2px 8px var(--vscode-widget-shadow, rgba(0, 0, 0, 0.36)); font-size: 13px; user-select: none; }
  #context-menu.on { display: block; }
  .menu-item { position: relative; display: flex; align-items: baseline; gap: 12px; padding: 3px 22px 3px 14px;
               white-space: nowrap; cursor: default; border-radius: 3px; margin: 0 4px; }
  .menu-item:not(.disabled):hover, .menu-item.open { background: var(--vscode-menu-selectionBackground, var(--vscode-list-activeSelectionBackground));
                  color: var(--vscode-menu-selectionForeground, var(--vscode-list-activeSelectionForeground)); }
  /* Its text faded, not the row (a faded row would fade what's inside it). */
  .menu-item.disabled > span { opacity: 0.55; }
  .menu-item.menu-heading > span { opacity: 0.65; }
  .menu-item.menu-heading { font-size: 11px; padding-top: 2px; padding-bottom: 2px; }
  .menu-detail { margin-left: auto; opacity: 0.6; font-size: 11px; }
  .has-submenu::after { content: "›"; position: absolute; right: 8px; }
  .submenu { display: none; position: absolute; left: 100%; top: -5px; min-width: 170px; padding: 4px 0; border-radius: 5px;
             background: var(--vscode-menu-background, var(--vscode-editorWidget-background));
             color: var(--vscode-menu-foreground, var(--vscode-foreground));
             border: 1px solid var(--vscode-menu-border, var(--vscode-widget-border, transparent));
             box-shadow: 0 2px 8px var(--vscode-widget-shadow, rgba(0, 0, 0, 0.36)); }
  .has-submenu.open > .submenu { display: block; }
  .menu-line { height: 1px; margin: 4px 0; background: var(--vscode-menu-separatorBackground, var(--vscode-widget-border, rgba(128, 128, 128, 0.35))); }
</style>
</head>
<body>
<div id="viewport"><img id="view" alt=""></div>
<div id="toolbar"><button id="play" title="Play the scene as the game would (its behaviours, animations and the game's blocks); edits wait until it stops" aria-label="Play" data-play="${encodeURIComponent(PLAY_ICON)}" data-stop="${encodeURIComponent(STOP_ICON)}">${PLAY_ICON}</button><div id="modes">${ICONS.map(([mode, title, svg]) => `<button data-mode="${mode}" title="${title}" aria-label="${title}"${mode === "paint" ? ' class="none"' : ""}>${svg}</button>`).join("")}</div><div id="paint-tools"><button id="paint-replace" title="Repaint the cell under the pointer instead of adding one against its face" aria-label="Replace">${REPLACE_ICON}</button><button id="paint-rect" title="Drag out a rectangle (from the cell the drag begins on to the one it ends on) instead of painting every cell the pointer crosses; hold Shift while dragging to raise it into a box (its height across the face it began on)" aria-label="Rectangle">${RECT_ICON}</button></div><div id="csg-tools"><button id="csg-object" title="Object mode (Tab cycles the modes): click primitives to select them, the gizmo moves them" aria-label="Object mode">${CSG_OBJECT_ICON}</button><button id="csg-face" title="Face mode (Tab cycles the modes): press a face to select it, drag it to push it along its normal; the gizmo moves its corners; a Brush Palette tile, or its number key, finishes it" aria-label="Face mode">${CSG_FACE_ICON}</button><button id="csg-vertex" title="Vertex mode (Tab cycles the modes): click a vertex, else an edge, to select it, Ctrl/Cmd-click for more; drag a box to select the vertices in it (Ctrl/Cmd adds, Ctrl/Cmd+Alt takes away); the gizmo moves what's selected" aria-label="Vertex mode">${CSG_GEOMETRY_ICON}</button><button id="csg-xray" class="none" title="X-ray (X): every vertex and edge drawn and picked, seen or not" aria-label="X-ray">${CSG_XRAY_ICON}</button></div><button id="through" title="Look through the scene's camera, at the playhead (turning the view leaves it; while playing, the mouse is then the game's)" aria-label="Look through the scene's camera" disabled>${CAMERA_ICON}</button><button id="home" title="The camera back where it started" aria-label="Home">${HOME_ICON}</button><button id="dump" title="Save the world as it is now as a scene file (while playing: the played world), to load again and see a bug again" aria-label="Dump the world to a scene file">${DUMP_ICON}</button></div>
<div id="snap"><button id="snap-on" title="Snap the gizmo's drags to steps (Ctrl/Cmd held while dragging: the other way)" aria-label="Snap">${MAGNET_ICON}</button><input id="snap-translate" type="number" min="0" step="0.05" title="Move step" aria-label="Move step"><input id="snap-rotate" type="number" min="0" step="1" title="Turn step (degrees)" aria-label="Turn step in degrees"><input id="snap-scale" type="number" min="0" step="0.05" title="Scale step" aria-label="Scale step"></div>
<div id="paint-mode"></div>
<div id="context-menu" role="menu"></div>
<div id="status-box"><div id="spinner" role="progressbar" aria-label="Loading"></div><div id="status">Starting…</div><button id="restart">Restart the helper</button></div>
<script type="module" nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}

module.exports = { register, VIEW_TYPE, currentEditor, onDidChange: changed.event, onDidPick: picked.event, textOf, setPaletteKeys };
