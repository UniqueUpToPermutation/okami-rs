// @ts-check
// The scene editor (docs/design/scene-editor.md): the default editor of
// `*.scene.toml` (a custom editor, `okami.sceneEditor`; *Reopen Editor
// With… → Text Editor* shows the TOML). The scene is held by the project's
// **helper** (its own program in editor mode, crates/okami-editor, run with
// `OKAMI_EDITOR`; one per project, shared by its scene tabs:
// sharedHelper.js), which reads and writes its file, edits and undoes it,
// draws it offscreen and streams frames into the tab (media/sceneView.js).
// Edits made here (a value in the Properties tab) are messages to it, one
// Ctrl+Z each (sceneDocument.js, docs/design/scene-session.md); what the
// gizmo and the tools do it writes into the scene itself, and says. The
// selected entity is shown in the Properties tab (propertiesView.js; a
// source of it, as a content browser is). Entities are named by their ids
// (sceneCopy.js). What the views show of the scene: sceneModel.js; what an
// edit here asks: sceneEdits.js. Each editor has a playhead (seconds, set by the Timeline
// view, timelinePanel.js): the helper draws the scene's animation tracks at
// it, and a value of an animated field changed here is keyed there rather
// than written into the entity (docs/design/timeline.md).
"use strict";

const vscode = require("vscode");
const { sceneStem } = require("./sceneFiles");
const path = require("path");
const fs = require("fs");
const crypto = require("crypto");
const notify = require("./notify");

/** How long a scene must stay unloadable before its error is a notification. */
const ERROR_DELAY_MS = 1000;
const materialPreview = require("./materialPreview");
const sharedHelper = require("./sharedHelper");
const projects = require("./projects");
const { helperRun } = require("./helperRun");
const sceneModel = require("./sceneModel");
const sceneEdits = require("./sceneEdits");
const sceneDocument = require("./sceneDocument");
const sceneMenu = require("./sceneMenu");
const properties = require("./propertiesView");
const recentScenes = require("./recentScenes");
const content = require("./content");
const assetDrag = require("./assetDrag");
const assetListing = require("./assetListing");
const { clipFiles } = require("./gltfClips");
const projectSettings = require("./projectSettings");
const palette = require("./palette");
const brushTypes = require("./brushTypes");

/** The custom editor's view type (package.json `customEditors`). */
const VIEW_TYPE = "okami.sceneEditor";
/** Said when an edit is refused because the scene is playing. */
const PLAYING = "The scene is playing: stop it (■ in the scene editor's toolbar) to edit it.";

/**
 * What the pointer is over in the Scene panel: an entity of the file's, one a
 * brush made, or (`group`) all its cell or chunk has.
 * @typedef {{ entity: number } | { made: import("./sceneModel").MadeRef, group: boolean }} Hovered
 */
/**
 * An open scene editor, as the Scene panel (sceneTree.js) sees it.
 * @typedef {{
 *   document: sceneDocument.SceneDocument,
 *   panel: vscode.WebviewPanel,
 *   selected: number | null,
 *   selection: number[],
 *   made: { ref: import("./sceneModel").MadeRef, components: import("./sceneCopy").ComponentText[] } | null,
 *   madeList: { made: import("./sceneModel").MadeRef, parent?: string }[],
 *   voxelKinds: string[],
 *   voxelIcons: { kind: string, image: string, part?: number[] }[],
 *   voxelSets: { name: string, kinds: string[], grids?: string[] }[],
 *   paintSets: string[],
 *   paintBase: string | null,
 *   groundLayers: { name: string, image: string }[],
 *   groundPlants: { name: string, image: string }[],
 *   groundPlaced: { number: number, name: string, image: string }[],
 *   placeNext: number | null,
 *   addPlaced: () => Promise<void>,
 *   groundKind: string | null,
 *   paintModes: string[],
 *   paintKind: string | null,
 *   pickKind: (kind: string) => void,
 *   iconFile: (image: string) => string | null,
 *   select: (index: number | null) => void,
 *   selectMade: (ref: import("./sceneModel").MadeRef) => void,
 *   hover: (over: Hovered | null) => void,
 *   showProperties: () => void,
 *   selectMany: (indices: number[], active: number | null, face?: string | null, elements?: CsgElement[]) => void,
 *   face: string | null,
 *   elements: CsgElement[],
 *   csgMode: string,
 *   csgGeometry: boolean,
 *   faceTypes: () => import("./brushTypes").BrushType[],
 *   objectBrushes: () => { number: number, label: string, type: string, material: string | null }[],
 *   applyFaceBrush: (kind: string, remove: boolean) => Promise<void>,
 *   run: (ask: (session: import("./sceneSession").SceneSession) => Promise<any>) => Promise<any>,
 *   time: number,
 *   animation: string,
 *   setTime: (seconds: number, animation?: string, playing?: boolean) => void,
 *   waveforms: Record<string, { seconds: number, peaks: string }>,
 *   sounds: { config: string, listing: any },
 *   clipFiles: import("./gltfClips").ClipFile[],
 *   looking: number | null,
 *   lookThrough: (name: string, on: boolean) => boolean,
 *   showLayers: (layers: { animation: string, time: number, weight: number }[]) => void,
 *   change: (make: (copy: import("./sceneCopy").SceneCopy) => import("./sceneCopy").EditChange[] | null) => Promise<boolean>,
 *   history: (command: "undo" | "redo") => Promise<void>,
 *   playing: boolean,
 *   behaviourBlocks: any[] | null,
 *   tags: string[],
 *   signals: {name: string, doc?: string}[] | null,
 *   fieldMarks: import("./sceneModel").FieldMarks,
 *   componentIcons: Record<string, string>,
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
/** Fired with an editor when what's selected in it changes, from anywhere. */
const selected = new vscode.EventEmitter();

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
      sceneDocument.provider((document, panel) => {
        const at = projects.locateContent(document.uri.fsPath);
        if (!at) {
          panel.webview.html = notInProject(document.uri.fsPath);
          return;
        }
        document.path = at.file;
        attach(context, panel, document, at.dir, at.rel, at.file, log);
        recentScenes.record(document.uri.fsPath);
      }),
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

/** Where the project's buses are. */
const AUDIO_CONFIG = "config/audio.toml";

/** What says how the scene's values are animated. */
const TRACK_PARTS = ["timeline", "animation", "track", "sound", "clip"];

/** The scene's own tables `names` (none said: all of them) as text (sceneCopy.js). @param {sceneDocument.SceneDocument} document @param {string[]} [names] */
function partsOf(document, names) {
  return document.session.copy?.partsText(names) ?? "";
}

/**
 * Run the scene editor in `panel` for `document`, the scene `file` (its
 * path in project `dir`'s content folder `rel`).
 * @param {vscode.ExtensionContext} context @param {vscode.WebviewPanel} panel
 * @param {sceneDocument.SceneDocument} document @param {string} dir @param {string} rel @param {string} file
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
  const { session } = document;
  /** Whether the scene has entity `id`. @param {any} id */
  const has = (id) => session.copy?.entities.has(id) ?? false;
  let disposed = false;
  /** Drops asked about (`place`), and answered (`placed`): a helper that never answers is said. */
  let dropsAsked = 0;
  let dropsAnswered = 0;

  /** @type {{ send: (command: any) => void, stop: () => void, restart: () => void } | undefined} */
  let helper;
  /** The helper said `ready`: it takes the scene. */
  let ready = false;
  /** The helper shows a preview's layers, not the playhead (`showLayers`). */
  let layered = false;
  /** Whether the playhead was last said to move by itself. */
  let timePlaying = false;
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
  /** The tip a terrain is sculpted with (`sculpt` command), likewise. */
  /** @type {any} */
  let sculpt;
  /** What the helper said: the component names it knows, the words its enum fields take, its last load error. */
  /** @type {string[]} */
  let components = [];
  /** The game's behaviours in Rust: each a component, with its doc comment. @type {{ name: string, doc?: string, type_name?: string }[]} */
  let rustBehaviours = [];
  /** @type {Record<string, Record<string, string[]>>} */
  let choices = {};
  /** The icons of those words that have one (the project's audio buses). @type {Record<string, Record<string, Record<string, string>>>} */
  let choiceIcons = {};
  /** Its components' fields' defaults (what Properties shows for fields the file leaves out). */
  /** @type {Record<string, import("./sceneModel").FieldDefault[]>} */
  let defaults = {};
  /** The scene's particle effects' settings, by path (`effects`): shown under their emitters. @type {Record<string, import("./sceneModel").EffectInfo>} */
  let effects = {};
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
   * @type {{ entity: number, components: import("./sceneCopy").ComponentText[] } | null}
   */
  let brushComponents = null;
  /**
   * The game's face brush types (a selected face's choices), asked of its
   * app the first time (brushTypes.js): shown again once it answers.
   * @returns {import("./brushTypes").BrushType[]}
   */
  const faceTypes = () => gameTypes().faceTypes;
  /** The game's content and face brush types, asked likewise. */
  const gameTypes = () =>
    brushTypes.brushTypes(dir, helperRun(dir), () => !disposed && showEntity(), {
      log: (/** @type {string} */ line) => log.appendLine(line),
    });
  /** @type {string | null} */
  let loadError = null;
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
    // Geometry editing's mode (the page's `csg_edit`): a CSG object's object,
    // face or vertex, a mesh's object, point, edge or face; `csgGeometry` any but object.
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
    // A terrain's material's layers, and the one it's painted with now (null: it's sculpted).
    groundLayers: [],
    groundPlants: [],
    groundPlaced: [],
    // A prefab just added to place: placed once the helper says it's there.
    placeNext: null,
    groundKind: null,
    // The modes the selected mesh can be edited in (`modes`).
    paintModes: [],
    // The brush type the painting tool paints now (the page's `paint`).
    paintKind: null,
    // Chosen in the palette: the page paints with it (and turns to painting).
    pickKind(kind) {
      panel.webview.postMessage({ type: "pick-kind", kind });
    },
    // Another prefab to place on the terrain selected, asked for: one of the
    // project's, which brush mode then places.
    async addPlaced() {
      const terrain = editor.selected;
      if (terrain === null || editor.paintBase !== "terrain") return;
      const found = sceneMenu.menu(contentRoot, file).prefabs;
      if (!found.length) {
        vscode.window.showInformationMessage("The content folder has no prefabs (.prefab.toml files) to place.");
        return;
      }
      const picked = await vscode.window.showQuickPick(
        found.map((p) => ({ label: p.label, description: p.folder, path: p.path })),
        { placeHolder: "A prefab to place on the terrain" },
      );
      if (!picked) return;
      let number = 0;
      const done = await editor.run((session) =>
        session.edit((copy) => {
          const added = sceneEdits.addPlaced(copy, terrain, picked.path);
          number = added.number;
          return added.changes;
        }),
      );
      if (!done) return;
      if (editor.groundPlaced.some((p) => p.number === number)) editor.pickKind(`place:${number}`);
      else editor.placeNext = number;
    },
    // The picture an icon's image is shown from: the content file itself (a
    // picture), else the asset's thumbnail; null if neither exists yet.
    iconFile(image) {
      if (/\.(png|jpe?g|gif|webp)$/i.test(image) && !image.includes("#")) {
        const file = path.join(contentRoot, ...image.split("/"));
        if (file.startsWith(contentRoot + path.sep) && fs.existsSync(file)) return file;
      }
      // (A material's own texture is named as it was built, which its thumbnail was drawn from.)
      const drawn = image.startsWith("@") ? content.thumbnailDrawnFrom(out, image) : content.readThumbnails(out).items[image]?.file;
      return drawn ? path.join(out, content.THUMBNAILS, drawn) : null;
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
      selected.fire(editor);
      showEntity();
    },
    // The Scene panel's row under the pointer: the helper outlines it in
    // the viewport, the selection as it is.
    hover(over) {
      if (helper && ready) helper.send({ type: "hover", ...over });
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
      selected.fire(editor);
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
    // Something asked of the scene, if it can be edited now. Not while it
    // plays (locked until it stops).
    async run(ask) {
      if (editor.playing) {
        vscode.window.showInformationMessage(PLAYING);
        return null;
      }
      return ask(session);
    },
    // The playhead, in the Timeline's animation: the helper draws that
    // animation's tracks at it (the others at the file's values), and
    // animated values are keyed there.
    time: 0,
    animation: sceneModel.MAIN,
    // How the sounds of its animations look (the helper's `waveforms`),
    // and what the Timeline offers for them: config/audio.toml (its
    // buses) and the content folder's sound files.
    waveforms: {},
    sounds: { config: "", listing: {} },
    // The content folder's glTF files with animations.
    clipFiles: [],
    // `playing`: it moves by itself (the sounds it gets to play on).
    setTime(seconds, animation = editor.animation, playing = false) {
      if (!Number.isFinite(seconds) || seconds < 0 || typeof animation !== "string" || animation === "") return;
      // After a preview's layers, the playhead again even if it hasn't moved.
      // (Or stops there, or starts: its sounds do.)
      if (seconds === editor.time && animation === editor.animation && !layered && playing === timePlaying) return;
      layered = false;
      timePlaying = playing;
      const switched = animation !== editor.animation;
      editor.time = seconds;
      editor.animation = animation;
      if (helper && ready) helper.send({ type: "time", seconds, animation, ...(playing ? { playing } : {}) });
      if (switched) showEntity(); // which values are animated
      else if (source.state?.model?.playhead) {
        // Only the time (it moves every frame while the Timeline plays).
        source.state.model.playhead.time = seconds;
        properties.stream(source, { type: "playhead", source: source.key, time: seconds });
      }
    },
    // The camera the view is put through (the Timeline's camera icon), as
    // the helper says it: moving the view keys it at the playhead.
    looking: null,
    lookThrough(name, on) {
      if (editor.playing) {
        vscode.window.showInformationMessage(PLAYING);
        return false;
      }
      const camera = [...(session.copy?.entities.values() ?? [])].find((e) => e.name === name && e.components.some((c) => c.name === "Camera"));
      if (!camera || !helper || !ready) return false;
      // The page says it to the helper: it shows the free view for it.
      post({ type: "look-through", entity: camera.id, on });
      return true;
    },
    // A state machine preview's frame: these animations at their times,
    // blended (the State Machines view runs the machine); the next
    // `setTime` shows the playhead again.
    showLayers(layers) {
      layered = true;
      if (helper && ready) helper.send({ type: "layers", layers });
    },
    // The palette's tiles for a CSG object: its own palette, and the game's
    // face brush types, to add one of (a material reaches it by a drop on a
    // face).
    faceTypes: () =>
      brushTypes
        .brushTypes(dir, helperRun(dir), () => {
          if (disposed) return;
          showEntity();
          if (current === editor) changed.fire(undefined); // the palette too
        }, { log: (/** @type {string} */ line) => log.appendLine(line) })
        .faceTypes,
    objectBrushes: () => sceneModel.csgBrushes(session.copy, editor.selected, file),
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
      if (!remove && brush === null) return;
      // (A number key's: a type outside the object's sets isn't offered it.)
      if (brush && typeof brush === "object" && brush.type !== "material") {
        const offered = sceneModel.offeredFaceTypes(faceTypes(), editor.paintSets);
        if (!offered.some((t) => t.name === brush.type)) {
          vscode.window.showInformationMessage(`${brush.type} is in none of this object's brush sets (Brush Sets, in Properties).`);
          return;
        }
      }
      let written = true;
      await editor.change((copy) => {
        const changes = sceneEdits.setFaceBrushes(copy, faces, brush);
        written = changes !== null;
        return changes;
      });
      // (A number key's, bound at another object.)
      if (!written) vscode.window.showInformationMessage(typeof brush === "number" ? `This object's palette has no brush ${brush}.` : "That face is no CSG object's: it has no brush.");
    },
    // An edit, made from the scene as it is then (`make`: null if it can't be).
    async change(make) {
      return (await editor.run((session) => session.edit(make))) === true;
    },
    history: (command) => history(command),
    // Playing (the toolbar's ▶; the helper said so): edits wait for Stop.
    playing: false,
    behaviourBlocks: null,
    tags: [],
    signals: null,
    fieldMarks: {},
    componentIcons: {},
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
      // Showing it the first time focuses it: the keys back to the editor (W/E/T).
      .then(() => show && vscode.commands.executeCommand("workbench.action.focusActiveEditorGroup"))
      .catch((/** @type {any} */ err) => log.appendLine(`content browser: ${err}`));
  };
  // (Not when it's opened for its tab: the content browser asked.)
  browse(!require("./sceneParts").waiting(document.uri.fsPath));
  // The content folder, for asset fields and their pickers: listed now and
  // again a little after it changes (this scene as it is in the editor).
  const sendAssets = () => {
    const assets = assetListing.assets(contentRoot, out, { file, text: partsOf(document) });
    properties.setContext(source, assets);
    const clips = clipFiles(contentRoot, assets.listing.files);
    if (JSON.stringify(clips) !== JSON.stringify(editor.clipFiles)) {
      editor.clipFiles = clips;
      if (current === editor) changed.fire(undefined);
    }
    const listing = assetListing.sounds(assets.listing);
    if (JSON.stringify(listing) !== JSON.stringify(editor.sounds.listing)) {
      editor.sounds = { ...editor.sounds, listing };
      if (current === editor) changed.fire(undefined);
    }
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

  /** The selected entity, as the scene has it, to the Properties tab. */
  const showEntity = () => {
    const { copy } = session;
    /** @type {any} */
    let own = sceneModel.entityModel(copy, editor.selected, editor.animation, defaults);
    // A face selected in geometry edit: its brush, first.
    const at = selectedFace();
    const face = copy && own && at ? sceneModel.faceModel(copy, at.entity, at.face, faceTypes()) : null;
    if (own && face) own = { ...own, components: [face, ...own.components] };
    const model = editor.made
      ? sceneModel.madeModel(copy, editor.made.ref, editor.made.components, defaults)
      : own && brushComponents && brushComponents.entity === editor.selected
        ? sceneModel.withBrushComponents(own, brushComponents.components, defaults)
        : own;
    // Its brush sets, to add and take away (the face types' asked for only then).
    const withSets = (/** @type {any} */ shown) =>
      shown.components.some((/** @type {any} */ c) => c.name === sceneModel.BRUSH_SETS)
        ? sceneModel.withSetOptions(shown, {
            grids: editor.voxelSets,
            faces: faceTypes().flatMap((t) => t.sets || []),
            voxelContent: gameTypes().types.some((t) => t.grid === "voxels"),
          })
        : shown;
    const state = {
      type: "entity",
      source: source.key,
      model: model && {
        ...sceneModel.withLayers(withChoices(sceneModel.withEffects(sceneModel.withPlaced(sceneModel.withTextures(sceneModel.withSpriteLooks(sceneModel.withMarks(withSets(sceneModel.withoutToolFields(sceneModel.withNotes(model, toolFields, defaults), toolFields)), editor.fieldMarks)))), effects, file), choices, choiceIcons), layerFields, collisionLayers),
        file: path.basename(file),
        scene: file,
        available: components,
        component_icons: editor.componentIcons,
        rust_behaviours: rustBehaviours,
        // Load errors are notifications now (notify.js), not shown here.
        error: null,
        playing: editor.playing,
        // Its animated values are shown as they are at the playhead.
        playhead: sceneModel.isAnimated(model) ? { time: editor.time, animation: editor.animation, text: partsOf(document, TRACK_PARTS) } : null,
      },
    };
    properties.update(source, state);
  };

  const start = () => {
    if (helper || disposed) return;
    ready = false;
    post({ type: "event", event: { type: "starting" } });
    // The project's helper, shared by its scene tabs (sharedHelper.js):
    // this tab opened in it, its commands and events this tab's. Its
    // engine shows under Workstreams through its pipes.
    const handle = sharedHelper.attach({
      key: path.resolve(dir),
      run: helperRun(dir),
      path: file,
      start: materialPreview.startPreview,
      onEvent: (/** @type {any} */ event) => {
        if (helper !== handle || disposed || !event) return;
        session.event(event);
        switch (event.type) {
          case "ready":
            ready = true;
            editor.voxelKinds = Array.isArray(event.voxel_kinds) ? event.voxel_kinds.filter((k) => typeof k === "string") : [];
            editor.voxelSets = Array.isArray(event.voxel_sets)
              ? event.voxel_sets
                  .filter((s) => s && typeof s.name === "string" && Array.isArray(s.kinds))
                  .map((s) => ({
                    name: s.name,
                    kinds: s.kinds.filter((/** @type {unknown} */ k) => typeof k === "string"),
                    grids: Array.isArray(s.grids) ? s.grids.filter((/** @type {unknown} */ g) => typeof g === "string") : [],
                  }))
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
            editor.looking = null; // and sees the scene as the editor does
            drops.length = 0; // and won't answer the last one's drops
            dropsAnswered = dropsAsked;
            components = Array.isArray(event.components) ? event.components : [];
            rustBehaviours = Array.isArray(event.rust_behaviours) ? event.rust_behaviours : [];
            choices = event.choices && typeof event.choices === "object" ? event.choices : {};
            choiceIcons = event.choice_icons && typeof event.choice_icons === "object" ? event.choice_icons : {};
            defaults = event.defaults && typeof event.defaults === "object" ? event.defaults : {};
            editor.componentIcons = event.component_icons && typeof event.component_icons === "object" ? event.component_icons : {};
            toolFields = event.tool_fields && typeof event.tool_fields === "object" ? event.tool_fields : {};
            collisionLayers = sceneModel.layersInfo(event.collision_layers);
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
            editor.fieldMarks = event.field_marks && typeof event.field_marks === "object" ? event.field_marks : {};
            editor.componentFields = Object.fromEntries(
              components.map((c) => [c, (Array.isArray(defaults[c]) ? defaults[c] : []).map((/** @type {any} */ d) => d.field)]),
            );
            if (current === editor) changed.fire(undefined);
            // The project's live settings: their schema kept for Properties,
            // the config as it is now to the helper (it starts from disk's).
            projectSettings.described(dir, event.settings || [], event.configs).catch((err) => log.appendLine(`project settings: ${err}`));
            for (const file of projectSettings.filesOf(dir)) {
              projectSettings.configText(dir, file).then((text) => {
                if (helper === handle) handle.send({ type: "config", file, text });
              });
            }
            showEntity();
            if (size) handle.send(size);
            if (gizmo) handle.send(gizmo);
            if (brush) handle.send(brush);
            if (csgEdit) handle.send(csgEdit);
            if (paint) handle.send(paint);
            if (sculpt) handle.send(sculpt);
            if (!panel.visible) handle.send({ type: "visible", on: false });
            document.open((command) => handle.send(command));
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
          case "made_components":
            // The selected override's components (the brush's too), for Properties.
            if (Number.isInteger(event.entity) && Array.isArray(event.components)) {
              brushComponents = { entity: event.entity, components: event.components };
              if (editor.selected === event.entity) showEntity();
            }
            break;
          case "placed": {
            // Where a drop lands (asked by `asset_drop`): made there, selected.
            dropsAnswered += 1;
            const drop = drops.shift();
            if (!drop || !Array.isArray(event.point)) break;
            /** @type {{ changes: import("./sceneCopy").EditChange[], select: number } | { error: string } | null} */
            let made = null;
            const make = (/** @type {import("./sceneCopy").SceneCopy} */ copy) => {
              const at = { point: event.point, entity: has(event.entity) ? event.entity : null, file };
              made =
                drop.kind === "add"
                  ? sceneEdits.addAt(copy, { what: drop.what || "", path: drop.path, ...at })
                  : sceneEdits.dropAsset(copy, { kind: drop.kind, path: drop.path || "", face: typeof event.face === "string" ? event.face : null, ...at });
              return "error" in made ? null : made.changes;
            };
            editor.change(make).then((done) => {
              if (!made) return;
              if ("error" in made) vscode.window.showInformationMessage(made.error);
              else if (done) {
                // A prefab placed: first among the menu's prefabs.
                if (drop.path && drop.path.endsWith(".prefab.toml")) sceneMenu.recordPrefab(path.join(contentRoot, ...drop.path.split("/")));
                editor.select(made.select);
                picked.fire({ editor, index: made.select });
              }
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
            panel.webview.postMessage(paintAllowed(editor));
            if (current === editor) changed.fire(undefined);
            break;
          }
          case "paint_sets":
            editor.paintSets = Array.isArray(event.sets) ? event.sets.filter((s) => typeof s === "string") : [];
            editor.paintBase = typeof event.base === "string" ? event.base : null;
            editor.paintModes = Array.isArray(event.modes) ? event.modes.filter((m) => typeof m === "string") : [];
            editor.groundLayers = named(event.layers);
            editor.groundPlants = named(event.plants);
            editor.groundPlaced = placeable(event.placed);
            panel.webview.postMessage(paintAllowed(editor));
            if (editor.groundPlaced.some((p) => p.number === editor.placeNext)) {
              editor.pickKind(`place:${editor.placeNext}`);
              editor.placeNext = null;
            }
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
              selected.fire(editor);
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
            loadError = typeof event.message === "string" ? event.message : null;
            // A notification, if it's still wrong in a moment; once per error.
            if (loadError !== null) notify.errors().later(`scene ${file}`, `${path.basename(file)}: ${loadError}`, ERROR_DELAY_MS);
            break;
          case "effects":
            // The scene's effects' settings, loaded or changed.
            effects = event.effects && typeof event.effects === "object" ? event.effects : {};
            showEntity();
            break;
          case "waveforms":
            // The scene's sounds, loaded or changed: the Timeline draws them.
            editor.waveforms = event.clips && typeof event.clips === "object" ? event.clips : {};
            if (current === editor) changed.fire(undefined);
            break;
          case "collision_layers":
            // The config's layers edited: offered at once.
            collisionLayers = sceneModel.layersInfo(event.collision_layers);
            showEntity();
            break;
          case "choices":
            // The project's profiles, render layers or audio buses edited: offered at once.
            choices = event.choices && typeof event.choices === "object" ? event.choices : {};
            choiceIcons = event.choice_icons && typeof event.choice_icons === "object" ? event.choice_icons : {};
            showEntity();
            break;
          case "scene_changed": {
            // What a brush made, edited: its override is selected instead.
            const added = editor.made && (event.spawned || []).find((/** @type {number} */ id) =>
              event.entities.some((/** @type {any} */ e) => e.id === id && e.components.some((/** @type {any} */ c) => c.name === "BrushOverride")));
            if (Number.isInteger(added)) {
              editor.select(added);
              picked.fire({ editor, index: added });
            }
            break;
          }
          case "scene_opened":
            notify.errors().settled(`scene ${file}`);
            if (loadError !== null) {
              loadError = null;
            }
            break;
          case "playing":
            editor.playing = !!event.on;
            showEntity();
            break;
          case "camera": {
            // (A play says its own: the camera the view was put through is back after it.)
            if (editor.playing) break;
            const looking = Number.isInteger(event.entity) ? event.entity : null;
            if (looking === editor.looking) break;
            editor.looking = looking;
            if (current === editor) changed.fire(undefined);
            break;
          }
          case "dumped":
            if (typeof event.text === "string") saveDump(document.uri, event.text, event.warnings);
            break;
          case "stopped":
            session.stop();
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
    session.stop();
    const handle = helper;
    helper = undefined;
    ready = false;
    if (handle) handle.stop();
  };

  /**
   * A change made in the Properties tab to entity `id` (crates/okami-webview/src/entity.rs,
   * `EntityChange`), one step to undo; a value dragged, one for the whole drag.
   * @param {number} id @param {any} change
   */
  const change = async (id, change) => {
    if (!Number.isInteger(id) || !change || typeof change.kind !== "string") return;
    /** Why it can't be. @type {string | null} */
    let problem = null;
    const { made } = editor;
    const context = {
      animation: editor.animation,
      time: editor.time,
      defaults,
      effects,
      brush: !made && brushComponents?.entity === id ? brushComponents.components : [],
      firstEffect: () => sceneMenu.listEffects(contentRoot)[0],
      face: selectedFace(),
    };
    /** @param {import("./sceneCopy").SceneCopy} copy */
    const make = (copy) => {
      // An entity a brush made: its override added, changed; selected once it's told.
      const changes = made
        ? sceneEdits.madeChange(copy, made.ref, made.components, change, context)
        : sceneEdits.propertyChange(copy, id, change, context);
      if (Array.isArray(changes)) return changes;
      problem = changes && changes.error;
      return null;
    };
    // (Of what a brush made, the first change makes the override: a step of its own.)
    const drag = made ? undefined : change.kind === "set" ? `${id} ${change.component} ${change.key}` : change.kind === "behaviours" ? `${id} behaviours` : undefined;
    const done = await editor.run((session) => session.edit(make, drag));
    if (problem !== null) vscode.window.showWarningMessage(problem);
    if (!done) showEntity(); // the view's own copy back to the scene's
  };

  /**
   * Undo or redo in the Properties tab: VS Code's (it runs it on the active
   * editor, so this tab is shown first).
   * @param {"undo" | "redo"} command
   */
  const history = async (command) => {
    panel.reveal(panel.viewColumn, false);
    await vscode.commands.executeCommand(command);
  };

  // The scene changed (an edit here, a tool's, an undo, its file).
  const onTold = document.onTold(() => {
    if (disposed) return;
    // What's selected may be gone.
    const kept = editor.selection.filter(has);
    if (kept.length < editor.selection.length) {
      editor.selectMany(kept, editor.selected !== null && kept.includes(editor.selected) ? editor.selected : null);
    }
    if (current === editor) changed.fire(undefined);
    showEntity();
  });
  const onRefused = document.onRefused((message) => {
    vscode.window.showWarningMessage(`Couldn't do that: ${message}.`);
  });

  // Assets dragged onto the viewport (assetDrag.js).
  const assetDrops = assetDrag.addTarget({ post, visible: () => panel.visible });
  // The project's config as edited (Properties, typed, undone): shown at once.
  const configWatch = projectSettings.onConfig((change) => {
    if (change.dir === dir && helper) helper.send({ type: "config", file: change.file, text: change.text });
    if (change.dir === dir && change.file === AUDIO_CONFIG) audioConfig(change.text);
  });
  /** @param {string} config */
  const audioConfig = (config) => {
    if (disposed || config === editor.sounds.config) return;
    editor.sounds = { ...editor.sounds, config };
    if (current === editor) changed.fire(undefined);
  };
  projectSettings.configText(dir, AUDIO_CONFIG).then(audioConfig);
  panel.onDidDispose(() => {
    configWatch.dispose();
    assetDrops.dispose();
    disposed = true;
    editors.delete(editor);
    if (current === editor) {
      current = [...editors].pop();
      changed.fire(undefined);
    }
    onTold.dispose();
    onRefused.dispose();
    assetsWatch.dispose();
    properties.forget(source);
    stop();
  });
  panel.webview.onDidReceiveMessage((message) => {
    switch (message && message.type) {
      case "ready":
        panel.webview.postMessage({ type: "palette-keys", keys: paletteKeys });
        panel.webview.postMessage(paintAllowed(editor));
        start();
        return;
      case "restart":
        // Every tab's helper is this one's: started again for them all.
        // (What isn't saved is kept for the new one.)
        if (helper) Promise.all([...sceneDocument.documents].map((d) => d.keep())).then(() => helper && helper.restart());
        else start();
        return;
      case "run":
        // This tab's scene, as the Scene panel's ▶ runs it (sceneRun.js).
        if (current !== editor) {
          current = editor;
          changed.fire(undefined);
        }
        vscode.commands.executeCommand("okami.sceneRun");
        return;
      case "camera-controller":
        context.globalState.update(CONTROLLER_KEY, { controller: message.controller === "fly" ? "fly" : "orbit" });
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
        if (typeof kind === "string" && palette.isFaceKind(kind)) void editor.applyFaceBrush(kind, false);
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
        if (command.type === "sculpt") {
          sculpt = command;
          const kind = command.kind === "paint" ? `layer:${command.layer}` : command.kind === "plant" ? `plant:${command.plant}` : command.kind === "place" ? `place:${command.brush}` : null;
          if (kind !== editor.groundKind) {
            editor.groundKind = kind;
            if (current === editor) changed.fire(undefined);
          }
        }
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
  panel.webview.html = pageHtml(panel.webview, media, context.globalState.get(CONTROLLER_KEY) || {});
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
    "Move along an axis (W; G moves at once, with the pointer, as in Blender)",
    // Four arrows out from the middle.
    `<svg viewBox="0 0 16 16"><path d="M8 1.5v13M1.5 8h13M6 3.5l2-2 2 2M6 12.5l2 2 2-2M3.5 6l-2 2 2 2M12.5 6l2 2-2 2"/></svg>`,
  ],
  [
    "rotate",
    "Turn around an axis (E; R turns at once)",
    // Most of a circle, an arrowhead at its end.
    `<svg viewBox="0 0 16 16"><path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9"/><path d="M12.4 1.6v2.9H9.5"/></svg>`,
  ],
  [
    "scale",
    "Scale along its axes, or evenly from the middle (T; S scales at once)",
    // A small box in a corner, an arrow out to the opposite corner.
    `<svg viewBox="0 0 16 16"><rect x="1.5" y="8.5" width="6" height="6"/><path d="M7.5 8.5l7-7M10 1.5h4.5V6"/></svg>`,
  ],
  [
    "paint",
    "Brush mode (B): on the selected grid, paint its cells with the kind chosen (click or drag against a face to add, Ctrl/Cmd to erase; right-drag turns the view); on a CSG object or a mesh, edit its points, edges and faces; on a terrain, sculpt or paint it; nothing selected, clicks select",
    // A paintbrush: a handle, its ferrule, the bristles' tip.
    `<svg viewBox="0 0 16 16"><path d="M14.5 1.5L8 8M9.5 9.5l-3-3M6.5 6.5c-2 0-3 1.2-3 3 0 1.6-.7 2.8-2 3.5 2.6.8 6.3.6 7.6-1.7.6-1.1.5-2.4-.1-3.3"/></svg>`,
  ],
];
/** The painting tool's rectangle toggle's icon: a dashed rectangle, a corner dragged out. */
const RECT_ICON = `<svg viewBox="0 0 16 16"><path d="M1.5 3.5h9v7h-9z" stroke-dasharray="2 1.5"/><path d="M10.5 10.5l4 4M14.5 11v3.5H11"/></svg>`;
/** CSG object mode's icon: a box whole, an arrow at its corner. */
const CSG_OBJECT_ICON = `<svg viewBox="0 0 16 16"><path d="M2.5 5.5l5-2.5 5 2.5v5l-5 2.5-5-2.5zM2.5 5.5l5 2.5 5-2.5M7.5 8v5"/></svg>`;
/** Face mode's icon: a box, its top filled. */
const CSG_FACE_ICON = `<svg viewBox="0 0 16 16"><path d="M2.5 5.5l5-2.5 5 2.5v5l-5 2.5-5-2.5zM7.5 8v5" opacity=".55"/><path d="M2.5 5.5l5-2.5 5 2.5-5 2.5z" fill="currentColor" fill-opacity=".6"/></svg>`;
/** X-ray's icon: an eye. */
const CSG_XRAY_ICON = `<svg viewBox="0 0 16 16"><path d="M1.5 8s2.5-4.5 6.5-4.5S14.5 8 14.5 8s-2.5 4.5-6.5 4.5S1.5 8 1.5 8z"/><circle cx="8" cy="8" r="2"/></svg>`;
/** Vertex mode's icon: a box's edges, its corners as dots. */
const CSG_GEOMETRY_ICON = `<svg viewBox="0 0 16 16"><path d="M2.5 5.5l5-2.5 5 2.5v5l-5 2.5-5-2.5zM2.5 5.5l5 2.5 5-2.5M7.5 8v5" stroke-dasharray="1.5 1.2"/><circle cx="2.5" cy="5.5" r="1.3"/><circle cx="12.5" cy="5.5" r="1.3"/><circle cx="7.5" cy="8" r="1.3"/><circle cx="7.5" cy="13" r="1.3"/></svg>`;
/** A mesh's points' icon: a box's corners as dots, its edges faint. */
const MESH_POINT_ICON = `<svg viewBox="0 0 16 16"><path d="M2.5 5.5l5-2.5 5 2.5v5l-5 2.5-5-2.5zM2.5 5.5l5 2.5 5-2.5M7.5 8v5" opacity=".3"/><g fill="currentColor"><circle cx="2.5" cy="5.5" r="1.3"/><circle cx="7.5" cy="3" r="1.3"/><circle cx="12.5" cy="5.5" r="1.3"/><circle cx="7.5" cy="8" r="1.3"/><circle cx="2.5" cy="10.5" r="1.3"/><circle cx="12.5" cy="10.5" r="1.3"/><circle cx="7.5" cy="13" r="1.3"/></g></svg>`;
/** Its edges' icon: a box faint, one of its edges thick. */
const MESH_EDGE_ICON = `<svg viewBox="0 0 16 16"><path d="M2.5 5.5l5-2.5 5 2.5v5l-5 2.5-5-2.5zM2.5 5.5l5 2.5 5-2.5" opacity=".45"/><path d="M7.5 8v5" stroke-width="2.8"/></svg>`;
/** The tools on the elements selected: the helper's name for each, its tooltip, its name, its icon. */
const ELEMENT_TOOLS = [
  // Two edges of a face cut in their middles, and the face between them.
  ["subdivide", "Subdivide (D): cut the selected edges in their middles, and the face between two of them; or a selected face into four. Then drag one of the pieces to extrude it", "Subdivide", `<svg viewBox="0 0 16 16"><path d="M2.5 2.5h11v11h-11z"/><path d="M8 2.5v11" stroke-width="2"/><g fill="currentColor"><circle cx="8" cy="2.5" r="1.3"/><circle cx="8" cy="13.5" r="1.3"/></g></svg>`],
  // A box, cut all the way round.
  ["loop_cut", "Loop cut (L): cut the selected edge, and every edge across a four-sided face from it, all the way round", "Loop cut", `<svg viewBox="0 0 16 16"><path d="M2.5 5.5l5-2.5 5 2.5v5l-5 2.5-5-2.5zM2.5 5.5l5 2.5 5-2.5M7.5 8v5" opacity=".5"/><path d="M2.5 8l5 2.5 5-2.5" stroke-width="2"/></svg>`],
  // A line, and its next point.
  ["extend", "Extend (P): a new point past the selected one, joined to it by a line. Drag it where it goes, then P again", "Extend", `<svg viewBox="0 0 16 16"><path d="M2.5 12.5l5-4"/><path d="M7.5 8.5l5-4" stroke-dasharray="1.6 1.6"/><g fill="currentColor"><circle cx="2.5" cy="12.5" r="1.3"/><circle cx="7.5" cy="8.5" r="1.3"/></g><circle cx="12.8" cy="4.2" r="1.7"/></svg>`],
  // A face cut from corner to corner.
  ["connect", "Connect (J): cut the face between the selected points, from one to the other; or join two points of a line", "Connect", `<svg viewBox="0 0 16 16"><path d="M2.5 2.5h11v11h-11z" opacity=".55"/><path d="M2.5 13.5l11-11" stroke-width="2"/><g fill="currentColor"><circle cx="2.5" cy="13.5" r="1.5"/><circle cx="13.5" cy="2.5" r="1.5"/></g></svg>`],
  // A face inside a face.
  ["inset", "Inset (I): a smaller face inside the selected one. Drag it to extrude it; S scales it", "Inset", `<svg viewBox="0 0 16 16"><path d="M2.5 2.5h11v11h-11zM2.5 2.5l3 3M13.5 2.5l-3 3M2.5 13.5l3-3M13.5 13.5l-3-3" opacity=".6"/><path d="M5.5 5.5h5v5h-5z" fill="currentColor" fill-opacity=".6"/></svg>`],
  // Two points brought together.
  ["merge", "Merge (M): make the selected points, or an edge's ends, one point in their middle", "Merge", `<svg viewBox="0 0 16 16"><path d="M2 8h3.5M4 6l2 2-2 2M14 8h-3.5M12 6l-2 2 2 2"/><circle cx="8" cy="8" r="1.4" fill="currentColor"/></svg>`],
  // A face whose cut is going.
  ["dissolve", "Dissolve (Shift+D): take away the selected edges between faces in one plane, and points they leave on a straight side", "Dissolve", `<svg viewBox="0 0 16 16"><path d="M2.5 2.5h11v11h-11z"/><path d="M8 2.5v11" stroke-dasharray="1.6 1.8"/></svg>`],
];
/** The painting tool's replace toggle's icon: two arrows round a square. */
const REPLACE_ICON = `<svg viewBox="0 0 16 16"><rect x="5" y="5" width="6" height="6"/><path d="M2.5 6.5a5.5 5.5 0 0 1 9.4-3.4M13.5 9.5a5.5 5.5 0 0 1-9.4 3.4M12 1v2.3H9.7M4 15v-2.3h2.3"/></svg>`;
/** A terrain's layers or plants, as the helper says them. @param {any} list @returns {{ name: string, image: string }[]} */
const named = (list) => (Array.isArray(list) ? list : []).filter((l) => l && typeof l.name === "string" && typeof l.image === "string");
/** What can be placed on it, likewise. @param {any} list @returns {{ number: number, name: string, image: string }[]} */
const placeable = (list) => /** @type {any[]} */ (named(list)).filter((p) => Number.isInteger(p.number));
/** What the page is told of what's painted. @param {any} editor */
const paintAllowed = (editor) => ({
  type: "paint-allowed",
  kinds: palette.allowedKinds(editor),
  base: editor.paintBase,
  layers: editor.groundLayers.map((/** @type {any} */ l) => l.name),
  plants: editor.groundPlants.map((/** @type {any} */ p) => p.name),
  placed: editor.groundPlaced.map((/** @type {any} */ p) => ({ number: p.number, name: p.name })),
  modes: editor.paintModes,
});
/** A terrain's sculpting tools: the `sculpt` command's `kind`, what the button says, its icon. */
const SCULPT = /** @type {[string, string, string, string][]} */ ([
  ["raise", "Raise", "Raise the ground where you drag or hold (Ctrl/Cmd: lower it)", "M1.5 12.5c3 0 3.5-5 6.5-5s3.5 5 6.5 5M8 5V1.5M6 3.5l2-2 2 2"],
  ["flatten", "Flatten", "Flatten the ground to the height where the drag begins", "M1.5 11.5h13M3 5.5c1.5-2 3-2 4.5 0s3.5 2 5.5 0M8 7.5v2.5"],
  ["smooth", "Smooth", "Smooth the ground", "M1.5 9.5c2.2-4 4.3-4 6.5 0s4.3 4 6.5 0"],
  ["noise", "Noise", "Make the ground uneven", "M1.5 10l2-4 2 5 2-7 2 8 2-5 1.5 3"],
  ["erode", "Erode", "Let rain wear the ground: gullies where it's steep, and what they lose left at their feet", "M1.5 14c2.5 0 3-3.5 6-5.5S12 6.5 14.5 6.5M4 1.5v2.5M8 1v3M12 1.5v2M6.5 11l1.5 3M10.5 9l1.5 5"],
  ["paint", "Paint", "Paint the ground with the layer chosen in the Brush Palette (Ctrl/Cmd: the first layer again)", "M14.5 1.5L8 8M9.5 9.5l-3-3M6.5 6.5c-2 0-3 1.2-3 3 0 1.6-.7 2.8-2 3.5 2.6.8 6.3.6 7.6-1.7.6-1.1.5-2.4-.1-3.3"],
  ["plant", "Plant", "Plant what's chosen in the Brush Palette: more of it grows where you drag (Ctrl/Cmd: less)", "M1.5 14h13M8 14V3M8 9C7 6 5 5 2.5 5M8 11c1-3 3-4.5 5.5-4.5M8 6c0-2 .5-3.5 2-4.5"],
  ["place", "Place", "Place the prefab chosen in the Brush Palette where you drag: trees, boulders (Ctrl/Cmd: take them away)", "M1.5 14h13M8 14v-3.5M8 1.5L4.8 6h1.5L3.5 10.5h9L9.7 6h1.5z"],
]);
/** The snap button's icon: a horseshoe magnet. */
const MAGNET_ICON = `<svg viewBox="0 0 16 16"><path d="M3 2.5v6a5 5 0 0 0 10 0v-6h-3v6a2 2 0 0 1-4 0v-6zM3 5.5h3M10 5.5h3"/></svg>`;
/**
 * Where the viewport sees the scene from (the `view` command's sides): what
 * the button and the pane are called, and its icon, a cube with that face
 * filled.
 */
const SIDES = /** @type {[string, string, string, string][]} */ ([
  ["free", "Perspective", "The scene seen freely, from the camera you turn and move", ""],
  ["top", "Top", "The scene from the top, orthographic", "M2.5 5.2L8 2.5l5.5 2.7L8 8z"],
  ["front", "Front", "The scene from the front (+Z), orthographic", "M2.5 5.2L8 8v5.5l-5.5-2.7z"],
  ["side", "Side", "The scene from the side (+X), orthographic", "M8 8l5.5-2.8v5.6L8 13.5z"],
]);
const sideIcon = (/** @type {string} */ face) =>
  `<svg viewBox="0 0 16 16"><path d="M2.5 5.2L8 2.5l5.5 2.7v5.6L8 13.5l-5.5-2.7zM2.5 5.2L8 8l5.5-2.8M8 8v5.5"/>${face && `<path d="${face}" fill="currentColor"/>`}</svg>`;
/** The four views' button's: a picture in quarters. */
const SPLIT_ICON = `<svg viewBox="0 0 16 16"><path d="M2 2.5h12v11H2zM8 2.5v11M2 8h12"/></svg>`;
/** The wireframe button's: a ball of triangles, as its edges (thinner than the other icons' lines: there are many). */
const WIREFRAME_ICON = `<svg viewBox="0 0 16 16"><path d="M8 1.2l5.9 3.4v6.8L8 14.8l-5.9-3.4V4.6zM8 4.8l3.2 5.4H4.8zM8 1.2v3.6M13.9 4.6L8 4.8 2.1 4.6l2.7 5.6-2.7 1.2M13.9 4.6l-2.7 5.6 2.7 1.2M4.8 10.2L8 14.8l3.2-4.6" stroke-width=".9"/></svg>`;
/** The fly camera's: a paper plane. */
const FLY_ICON = `<svg viewBox="0 0 16 16"><path d="M14.5 1.5L1.5 7l4.5 2.4L8.6 14.5zM14.5 1.5L6 9.4"/></svg>`;
/** The look-through button's icon: a film camera. */
const CAMERA_ICON = `<svg viewBox="0 0 16 16"><rect x="1.5" y="5.5" width="9" height="7" rx="1"/><path d="M10.5 8l4-2.5v6l-4-2.5"/><circle cx="4" cy="3.5" r="1.5"/><circle cx="8" cy="3.5" r="1.5"/></svg>`;
/** The Play button's icons: a triangle, and (playing) a square to stop. */
const PLAY_ICON = `<svg viewBox="0 0 16 16"><path d="M4.5 2.5v11l9-5.5z"/></svg>`;
const STOP_ICON = `<svg viewBox="0 0 16 16"><rect x="3.5" y="3.5" width="9" height="9"/></svg>`;
/** The run button's icon: a window, an arrow out of it. */
const WINDOW_ICON = `<svg viewBox="0 0 16 16"><path d="M8 3.5H1.5v11h11V8M10 1.5h4.5V6M14.5 1.5L7.5 8.5"/></svg>`;
/** The dump button's icon: an arrow down into a tray. */
const DUMP_ICON = `<svg viewBox="0 0 16 16"><path d="M8 1.5v8.5M4.5 6.5L8 10l3.5-3.5M1.5 10.5v4h13v-4"/></svg>`;
/** The shortcuts' icon: a question mark. */
const HELP_ICON = `<svg viewBox="0 0 16 16"><path d="M5 5.6a3 3 0 1 1 4.6 2.6c-1 .6-1.6 1.1-1.6 2.3M8 13.4v.1" stroke-width="1.6"/></svg>`;
/** A menu button's: an arrow down. (The snap steps', to the right, where they open.) */
const CHEVRON_ICON = `<svg class="chevron" viewBox="0 0 16 16"><path d="M4.5 6.5L8 10l3.5-3.5"/></svg>`;
/** The button for all the rest: three dots. */
const MORE_ICON = `<svg viewBox="0 0 16 16"><g fill="currentColor" stroke="none"><circle cx="3.5" cy="8" r="1.3"/><circle cx="8" cy="8" r="1.3"/><circle cx="12.5" cy="8" r="1.3"/></g></svg>`;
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
 * @param {M} model @param {Record<string, Record<string, string[]>>} choices
 * @param {Record<string, Record<string, Record<string, string>>>} icons the icons of those words that have one (`choice_icons`) @returns {M}
 */
function withChoices(model, choices, icons) {
  const components = model.components.map((component) => {
    const words = choices[component.name];
    if (!words) return component;
    const fields = component.fields.map((field) =>
      Array.isArray(words[field.key]) ? { ...field, choices: words[field.key], choice_icons: icons[component.name]?.[field.key] ?? {} } : field,
    );
    return { ...component, fields };
  });
  return { ...model, components };
}

/** Where the last camera controller used is kept (`{ controller }`), for new tabs. */
const CONTROLLER_KEY = "okami.cameraController";

function pageHtml(webview, media, /** @type {{ controller?: string }} */ camera) {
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
  .capture-hint { display: none; position: fixed; left: 50%; bottom: 48px; transform: translateX(-50%); pointer-events: none; z-index: 10; padding: 6px 12px;
    border-radius: 4px; background: var(--vscode-editorWidget-background); color: var(--vscode-editorWidget-foreground); border: 1px solid var(--vscode-editorWidget-border, transparent); }
  .drop-label { display: none; position: fixed; left: 0; top: 0; pointer-events: none; z-index: 10; padding: 3px 8px;
    border-radius: 3px; font-size: 13px; background: var(--vscode-editorWidget-background);
    color: var(--vscode-foreground); border: 1px solid var(--vscode-focusBorder); }
  #view { width: 100%; height: 100%; display: block; user-select: none; }
  button { background: var(--vscode-button-secondaryBackground); color: var(--vscode-button-secondaryForeground);
           border: none; padding: 3px 9px; border-radius: 2px; cursor: pointer; font: inherit; }
  /*
   * The bars over the scene, solid, so that what's in them is read over any
   * picture: how it's shown (top left), play (top middle), the rest (top
   * right), the gizmo's tools (down the left), a brush's (bottom).
   */
  body { --bar: var(--vscode-editorWidget-background, #252526); --edge: var(--vscode-contrastBorder, color-mix(in srgb, var(--vscode-foreground, #ccc) 22%, var(--bar)));
         --hover: color-mix(in srgb, var(--vscode-foreground, #ccc) 14%, var(--bar)); --text: color-mix(in srgb, var(--vscode-foreground, #ccc) 35%, #fff); }
  body.vscode-light { --text: color-mix(in srgb, var(--vscode-foreground, #333) 60%, #000); }
  body.vscode-high-contrast { --text: var(--vscode-foreground); }
  .bar, .pop { box-sizing: border-box; background: var(--bar); color: var(--text); border: 1px solid var(--edge); font-size: 13px;
               box-shadow: 0 2px 8px var(--vscode-widget-shadow, rgba(0, 0, 0, 0.36)); }
  .bar { position: absolute; display: flex; align-items: center; gap: 2px; padding: 3px; border-radius: 7px; white-space: nowrap; }
  .bar button, .pop button { box-sizing: border-box; min-width: 28px; height: 28px; padding: 0; display: flex; align-items: center; justify-content: center;
                 gap: 6px; border-radius: 5px; background: none; color: inherit; }
  .bar button.named { padding: 0 9px; }
  .bar svg, .pop svg { width: 16px; height: 16px; flex: none; fill: none; stroke: currentColor; stroke-width: 1.4; stroke-linecap: round; stroke-linejoin: round; }
  .bar svg.chevron { width: 12px; height: 12px; }
  .bar button:hover, .pop button:hover, .bar button[aria-expanded="true"] { background: var(--hover); }
  .bar button:disabled:hover { background: none; }
  .bar button.on { background: var(--vscode-button-background); color: var(--vscode-button-foreground); }
  .line { flex: none; width: 1px; height: 18px; margin: 0 4px; background: var(--edge); }
  /* What a button opens: rows, each its icon and name. */
  .pop { display: none; position: absolute; z-index: 12; padding: 4px; border-radius: 7px; }
  .pop.on { display: block; }
  .pop button { width: 100%; padding: 0 10px; gap: 9px; justify-content: flex-start; white-space: nowrap; }
  .pop button.on { background: var(--vscode-button-background); color: var(--vscode-button-foreground); }
  .pop .key { margin-left: auto; padding-left: 20px; }
  .pop .line { width: auto; height: 1px; margin: 4px 0; }

  #views { top: 8px; left: 8px; }
  #view-pop { top: calc(100% + 5px); left: -1px; min-width: 170px; }
  #view-icon { display: flex; }
  #playing { top: 8px; left: 50%; transform: translateX(-50%); }
  #rest { top: 8px; right: 8px; }
  #more-pop { top: calc(100% + 5px); right: -1px; min-width: 220px; }
  #tools { top: 52px; left: 8px; flex-direction: column; }
  #tools > .line { width: 18px; height: 1px; margin: 3px 0; }
  #modes { display: flex; flex-direction: column; gap: 2px; }
  #snap { position: relative; display: flex; flex-direction: column; gap: 2px; }
  #snap #snap-more { height: 16px; }
  #snap-more svg { transform: rotate(-90deg); }
  #snap-pop { left: calc(100% + 9px); top: -4px; padding: 9px 12px; }
  #snap-pop label { display: flex; align-items: center; justify-content: space-between; gap: 18px; height: 32px; }
  #snap-pop label > span { display: flex; align-items: center; gap: 5px; }
  #snap-pop i { width: 10px; font-style: normal; }
  .bar input[type="number"] { box-sizing: border-box; width: 68px; height: 26px; padding: 0 6px; font: inherit; border-radius: 4px;
                background: var(--vscode-input-background); color: var(--text); border: 1px solid var(--vscode-input-border, var(--edge)); }
  .bar input:focus-visible, .bar button:focus-visible, .pop button:focus-visible { outline: 1px solid var(--vscode-focusBorder); outline-offset: -1px; }
  /* At the bottom, in the middle: what a click does (the keys held), why a tool did nothing, over the brush's tools. */
  #bottom { position: absolute; left: 50px; right: 50px; bottom: 8px; display: flex; flex-direction: column; align-items: center; gap: 6px; pointer-events: none; }
  #brush-bar { position: static; display: none; flex-wrap: wrap; justify-content: center; max-width: 100%; pointer-events: auto; }
  #brush-bar:has(> .on) { display: flex; }
  #brush-bar > div { display: none; flex-wrap: wrap; align-items: center; justify-content: center; gap: 2px; }
  #brush-bar > div.on { display: flex; }
  #sculpt-tip { display: flex; flex-wrap: wrap; justify-content: center; }
  #sculpt-tools label { display: flex; align-items: center; gap: 7px; height: 28px; padding: 0 7px; }
  #sculpt-tools input[type="range"] { width: 76px; accent-color: var(--vscode-button-background); }
  #bottom > div:not(#brush-bar) { display: none; box-sizing: border-box; max-width: 100%; padding: 5px 12px; border-radius: 7px; font-size: 13px; text-align: center;
           background: var(--bar); color: var(--text); border: 1px solid var(--edge); box-shadow: 0 2px 8px var(--vscode-widget-shadow, rgba(0, 0, 0, 0.36)); }
  #bottom > div:not(#brush-bar).on { display: block; }
  #bottom > div:not(#brush-bar)::before { content: ""; display: inline-block; width: 8px; height: 8px; margin-right: 8px; border-radius: 50%; background: #3794ff; }
  #bottom > #tool-note:not(#brush-bar)::before, #bottom > #paint-mode.replace:not(#brush-bar)::before { background: #e2a52b; }
  #bottom > #paint-mode.erase:not(#brush-bar)::before { background: #f14c4c; }
  /* No room in the middle: play beside the rest. Less yet: the view's menu without its name. */
  @media (max-width: 720px) { #playing { left: auto; right: 52px; transform: none; } }
  /* (The tip's settings on a line of their own.) */
  @media (max-width: 790px) { #sculpt-tools > .line { display: none; } }
  @media (max-width: 460px) { #view-name, #play span { display: none; } }
  /* Each pane's name, at the corner in the middle: the edges are the bars'. */
  #pane-names { display: none; }
  #pane-names.on { display: block; }
  #pane-names span { position: absolute; padding: 2px 8px; margin: 5px; border-radius: 4px; font-size: 13px; pointer-events: none;
                     color: var(--text); background: var(--bar); border: 1px solid var(--edge); }
  #pane-names span:nth-child(odd) { right: 50%; }
  #pane-names span:nth-child(even) { left: 50%; }
  #pane-names span:nth-child(-n + 2) { bottom: 50%; }
  #pane-names span:nth-child(n + 3) { top: 50%; }
  button:hover { background: var(--vscode-button-secondaryHoverBackground); }
  button:disabled { opacity: 0.4; cursor: default; }
  button:disabled:hover { background: var(--vscode-button-secondaryBackground); }
  /* No brush button while brush mode has nothing to work on; X-ray and the tools only in the modes they're for. */
  #modes .none, #brush-bar .none { display: none; }
  /* Playing: the editing tools wait for Stop. */
  .locked { opacity: 0.4; pointer-events: none; }
  #play svg { fill: currentColor; }
  #play:not(.on) svg { color: var(--vscode-debugIcon-startForeground, #89d185); }
  /* Until the first frame: a spinner and a short line under it, in the middle;
     the helper stopped: why, and Restart. */
  #status-box { position: absolute; inset: 0; pointer-events: none; display: flex; flex-direction: column;
                align-items: center; justify-content: center; gap: 14px; padding: 0 2em; }
  #status-box button { pointer-events: auto; }
  #status { text-align: center; white-space: pre-wrap; color: var(--vscode-foreground); font-size: 13px; }
  #spinner { width: 30px; height: 30px; border-radius: 50%; box-sizing: border-box;
             border: 3px solid color-mix(in srgb, var(--vscode-foreground) 15%, transparent);
             border-top-color: var(--vscode-progressBar-background, #0e70c0); animation: spin 0.8s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { #spinner { animation-duration: 2.4s; } }
  #restart { display: none; }
  /* Every shortcut (? or its button), under the toolbar, scrolling where the view is short. */
  #help-panel { display: none; position: absolute; z-index: 15; top: 52px; right: 8px; width: 440px; max-width: calc(100% - 16px);
                max-height: calc(100% - 60px); box-sizing: border-box; flex-direction: column; border-radius: 7px; font-size: 13px;
                background: var(--vscode-editorWidget-background, #252526); color: var(--vscode-editorWidget-foreground, var(--vscode-foreground));
                border: 1px solid var(--vscode-widget-border, transparent); box-shadow: 0 2px 8px var(--vscode-widget-shadow, rgba(0, 0, 0, 0.36)); }
  #help-panel.on { display: flex; }
  #help-head { display: flex; align-items: center; justify-content: space-between; padding: 6px 6px 6px 12px; font-weight: 600; font-size: 13px; }
  #help-head button { background: none; color: inherit; }
  #help-head button:hover { background: var(--vscode-toolbar-hoverBackground, rgba(128, 128, 128, 0.3)); }
  #help-list { overflow-y: auto; padding: 0 12px 10px; }
  #help-list h3 { margin: 12px 0 5px; font-size: 13px; font-weight: 600; }
  #help-list small { font-size: 12px; font-weight: normal; color: var(--vscode-descriptionForeground); }
  #help-list dl { display: grid; grid-template-columns: 185px 1fr; gap: 4px 10px; margin: 0; align-items: baseline; }
  #help-list dt { display: flex; flex-wrap: wrap; gap: 3px; }
  #help-list dd { margin: 0; }
  #help-list kbd { font: inherit; font-size: 12px; padding: 0 5px; border-radius: 3px; white-space: nowrap;
                   background: var(--vscode-keybindingLabel-background, rgba(128, 128, 128, 0.17)); color: var(--vscode-keybindingLabel-foreground, inherit);
                   border: 1px solid var(--vscode-keybindingLabel-border, rgba(128, 128, 128, 0.4)); }
  /* The viewport's menu (a right click): VS Code's menu colours. */
  #context-menu { display: none; position: fixed; z-index: 20; min-width: 150px; padding: 4px 0; border-radius: 5px;
                  background: var(--vscode-menu-background, var(--vscode-editorWidget-background));
                  color: var(--vscode-menu-foreground, var(--vscode-foreground));
                  border: 1px solid var(--vscode-menu-border, var(--vscode-widget-border, transparent));
                  box-shadow: 0 2px 8px var(--vscode-widget-shadow, rgba(0, 0, 0, 0.36)); font-size: 13px; user-select: none; }
  #context-menu.on { display: block; }
  .menu-item { position: relative; display: flex; align-items: center; gap: 12px; padding: 3px 22px 3px 14px;
               white-space: nowrap; cursor: default; border-radius: 3px; margin: 0 4px; }
  .menu-item:not(.disabled):hover, .menu-item.open { background: var(--vscode-menu-selectionBackground, var(--vscode-list-activeSelectionBackground));
                  color: var(--vscode-menu-selectionForeground, var(--vscode-list-activeSelectionForeground)); }
  /* Its text faded, not the row (a faded row would fade what's inside it). */
  .menu-item.disabled > span { opacity: 0.55; }
  .menu-item.menu-heading > span { opacity: 0.8; }
  .menu-item.menu-heading { font-size: 12px; padding-top: 2px; padding-bottom: 2px; }
  .menu-icon { width: 16px; height: 16px; flex: none; margin: 0 -4px 0 -4px; }
  .menu-icon svg { width: 16px; height: 16px; display: block; }
  .menu-detail { margin-left: auto; opacity: 0.8; font-size: 12px; }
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
<div id="pane-names">${SIDES.map(([, name]) => `<span>${name}</span>`).join("")}</div>
<div id="views" class="bar">
  <div id="sides">
    <button id="view-menu" class="named" title="Where the scene is seen from" aria-haspopup="true" aria-expanded="false"><span id="view-icon">${sideIcon("")}</span><span id="view-name">${SIDES[0][1]}</span>${CHEVRON_ICON}</button>
    <div id="view-pop" class="pop">
      ${SIDES.map(([side, name, title, face]) => `<button id="side-${side}" title="${title}">${sideIcon(face)}<span>${name}</span></button>`).join("")}
      <div class="line"></div>
      <button id="split" title="All four at once: perspective, top, front and side">${SPLIT_ICON}<span>All Four</span></button>
    </div>
  </div>
  <div class="line"></div>
  <button id="wireframe" title="Meshes as wireframes" aria-label="Wireframe">${WIREFRAME_ICON}</button>
  <button id="fly" title="Fly camera (C): hold the right button to look around and fly with W A S D, E up, Q down, Shift faster, the wheel for the speed. Off: a drag turns the view around what's ahead" aria-label="Fly camera" data-controller="${camera.controller === "fly" ? "fly" : "orbit"}">${FLY_ICON}</button>
  <button id="through" title="Look through the scene's camera, at the playhead (turning the view leaves it; while playing, the mouse is then the game's)" aria-label="Look through the scene's camera" disabled>${CAMERA_ICON}</button>
  <button id="home" title="The camera back where it started" aria-label="Home">${HOME_ICON}</button>
</div>
<div id="playing" class="bar">
  <button id="play" class="named" title="Play the scene as the game would (its behaviours, animations and the game's blocks); edits wait until it stops" data-play="${encodeURIComponent(PLAY_ICON + "<span>Play</span>")}" data-stop="${encodeURIComponent(STOP_ICON + "<span>Stop</span>")}">${PLAY_ICON}<span>Play</span></button>
  <button id="run" title="Run the scene in a window of its own: saves it, then builds and starts the game with it, in a terminal" aria-label="Run in a separate window">${WINDOW_ICON}</button>
</div>
<div id="rest" class="bar">
  <button id="more" title="More" aria-label="More" aria-haspopup="true" aria-expanded="false">${MORE_ICON}</button>
  <div id="more-pop" class="pop">
    <button id="dump" title="Save the world as it is now as a scene file (while playing: the played world), to load again and see a bug again">${DUMP_ICON}<span>Save World as Scene…</span></button>
    <button id="help" title="Keyboard and mouse shortcuts (?)" aria-expanded="false" aria-controls="help-panel">${HELP_ICON}<span>Keyboard Shortcuts</span><span class="key">?</span></button>
  </div>
</div>
<div id="tools" class="bar">
  <div id="modes">${ICONS.map(([mode, title, svg]) => `<button data-mode="${mode}" title="${title}" aria-label="${title}"${mode === "paint" ? ' class="none"' : ""}>${svg}</button>`).join("")}</div>
  <div class="line"></div>
  <div id="snap">
    <button id="snap-on" title="Snap the gizmo's drags to steps (Ctrl/Cmd held while dragging: the other way)" aria-label="Snap">${MAGNET_ICON}</button>
    <button id="snap-more" title="The steps it snaps to" aria-label="Snap steps" aria-haspopup="true" aria-expanded="false">${CHEVRON_ICON}</button>
    <div id="snap-pop" class="pop">
      <label>Move<span><input id="snap-translate" type="number" min="0" step="0.05" title="Move step" aria-label="Move step"><i>m</i></span></label>
      <label>Rotate<span><input id="snap-rotate" type="number" min="0" step="1" title="Turn step (degrees)" aria-label="Turn step in degrees"><i>°</i></span></label>
      <label>Scale<span><input id="snap-scale" type="number" min="0" step="0.05" title="Scale step" aria-label="Scale step"><i></i></span></label>
    </div>
  </div>
</div>
<div id="bottom">
  <div id="paint-mode"></div>
  <div id="transform-mode"></div>
  <div id="tool-note" role="status"></div>
  <div id="brush-bar" class="bar">
    <div id="paint-tools"><button id="paint-replace" class="named" title="Repaint the cell under the pointer instead of adding one against its face">${REPLACE_ICON}<span>Replace</span></button><button id="paint-rect" class="named" title="Drag out a rectangle (from the cell the drag begins on to the one it ends on) instead of painting every cell the pointer crosses; hold Shift while dragging to raise it into a box (its height across the face it began on)">${RECT_ICON}<span>Rectangle</span></button></div>
    <div id="csg-tools"><button id="csg-object" class="named" title="Object mode (Tab cycles the modes): click primitives to select them, the gizmo moves them">${CSG_OBJECT_ICON}<span>Object</span></button><button id="csg-face" class="named" title="Face mode (Tab cycles the modes): press a face to select it, drag it to push it along its normal; the gizmo moves its corners; a Brush Palette tile, or its number key, finishes it">${CSG_FACE_ICON}<span>Face</span></button><button id="csg-vertex" class="named" title="Vertex mode (Tab cycles the modes): click a vertex, else an edge, to select it, Ctrl/Cmd-click for more; drag a box to select the vertices in it (Ctrl/Cmd adds, Ctrl/Cmd+Alt takes away); the gizmo moves what's selected">${CSG_GEOMETRY_ICON}<span>Vertex</span></button><button id="csg-xray" class="none" title="X-ray (X): every vertex and edge drawn and picked, seen or not" aria-label="X-ray">${CSG_XRAY_ICON}</button></div>
    <div id="mesh-tools"><button id="mesh-object" class="named" title="Object mode (Tab cycles the modes): click entities to select them, the gizmo moves them">${CSG_OBJECT_ICON}<span>Object</span></button><button id="mesh-point" class="named" title="Points (1; Tab cycles the modes): click a point to select it, Ctrl/Cmd-click for more; drag a box to select the points in it (Ctrl/Cmd adds, Ctrl/Cmd+Alt takes away); the gizmo moves what's selected">${MESH_POINT_ICON}<span>Point</span></button><button id="mesh-edge" class="named" title="Edges, if it has any (2; Tab cycles the modes): click an edge to select it, Ctrl/Cmd-click for more; drag a box to select the edges in it (Ctrl/Cmd adds, Ctrl/Cmd+Alt takes away); the gizmo moves what's selected">${MESH_EDGE_ICON}<span>Edge</span></button><button id="mesh-face" class="named" title="Faces, if it has any (3; Tab cycles the modes): press a face to select it, drag it to push it along its normal; the gizmo moves its corners">${CSG_FACE_ICON}<span>Face</span></button><button id="mesh-xray" class="none" title="X-ray (X): every point and edge drawn and picked, seen or not" aria-label="X-ray">${CSG_XRAY_ICON}</button></div>
    <div id="element-tools"><div class="line"></div>${ELEMENT_TOOLS.map(([tool, title, name, svg]) => `<button id="tool-${tool}" class="none" title="${title}" aria-label="${name}">${svg}</button>`).join("")}</div>
    <div id="sculpt-tools">${SCULPT.map(([kind, name, title, d]) => `<button id="sculpt-${kind}" title="${title}" aria-label="${name}"><svg viewBox="0 0 16 16"><path d="${d}"/></svg></button>`).join("")}<div class="line"></div><div id="sculpt-tip"><label title="The tip's radius, in metres ([ and ] in the viewport)">Size<input id="sculpt-size" type="number" min="0.1" step="any">m</label><label title="How much a drag does">Strength<input id="sculpt-strength" type="range" min="0.02" max="1" step="0.02"></label><label title="How much of the tip fades out towards its edge">Softness<input id="sculpt-softness" type="range" min="0" max="1" step="0.05"></label></div></div>
  </div>
</div>
<div id="help-panel" role="dialog" aria-label="Shortcuts"><div id="help-head"><span>Shortcuts</span><button id="help-close" title="Close (Escape)" aria-label="Close">✕</button></div><div id="help-list"></div></div>
<div id="context-menu" role="menu"></div>
<div id="status-box"><div id="spinner" role="progressbar" aria-label="Loading"></div><div id="status">Starting…</div><button id="restart">Restart the helper</button></div>
<script type="module" nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}

module.exports = { register, VIEW_TYPE, currentEditor, onDidChange: changed.event, onDidPick: picked.event, onDidSelect: selected.event, partsOf, setPaletteKeys };
