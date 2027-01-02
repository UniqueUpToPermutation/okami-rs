// @ts-check
// The okami VS Code extension.
// - Projects (projectsPage.js, projects.js): a page listing okami projects
//   and creating new ones; a Projects view; open/run commands.
// - Inspection: listens for running okami engines (sessions.js), lists their
//   workstreams and block trees in the Debugging tab (with what to draw over
//   the scene: visualizers.js), and shows each one's compute
//   graph in a webview running the Rust graph viewer (crates/okami-webview,
//   compiled to WebAssembly by `cargo xtask webview`).
"use strict";

const vscode = require("vscode");
const { SessionServer } = require("./sessions");
const inspection = require("./inspection");
const { webviewHtml } = require("./webviewHtml");
const properties = require("./propertiesView");

/** @type {SessionServer} */
let server;
/** @type {Map<number, vscode.WebviewPanel>} session id → its graph panel */
const panels = new Map();
/** Session ids whose panel has loaded and can receive messages. */
const ready = new Set();
/** Session ids whose graph has been opened automatically once. */
const autoOpened = new Set();
/** @type {vscode.OutputChannel} */
let log;
/** @type {vscode.StatusBarItem} */
let status;
/** @type {SessionTree} */
let tree;
/** The Workstreams view (for revealing the block selected in a graph). @type {vscode.TreeView<any> | undefined} */
let sessionsView;

/** Which debug visualizers are on. @type {import("./visualizers").Visualizers} */
let visualizers;

/** @param {vscode.ExtensionContext} context */
async function activate(context) {
  log = vscode.window.createOutputChannel("okami");
  status = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 50);
  status.command = "okami.showGraph";
  tree = new SessionTree();
  require("./undoHub").init(context, log);
  require("./projectsPage").register(context, log);
  properties.register(context, log);
  require("./contentPanel").register(context, log);
  require("./materialPanel").register(context, log);
  require("./treePanel").register(context, log);
  require("./projectSettings").register(context, log);
  require("./sceneEditor").register(context, log);
  require("./recentScenes").register(context);
  require("./sceneMenu").register(context);
  require("./sceneTree").register(context, log);
  require("./paletteView").register(context, log);
  // The Scene panel's ▶ and debug buttons: the scene shown, started (OKAMI_SCENE).
  require("./sceneRun").register(context);
  require("./timelinePanel").register(context, log);
  require("./machinesPanel").register(context, log);
  require("./behavioursPanel").register(context, log);
  context.subscriptions.push(
    log,
    status,
    (sessionsView = vscode.window.createTreeView("okami.sessions", { treeDataProvider: tree })),
    vscode.commands.registerCommand("okami.showGraph", (item) => showGraph(context, item && item.session)),
    vscode.commands.registerCommand("okami.selectBlock", (session, blockId) => selectBlock(context, session, blockId)),
    vscode.commands.registerCommand("okami.showWorkstream", (session, wsId, rootId) =>
      showWorkstream(context, session, wsId, rootId),
    ),
    vscode.commands.registerCommand("okami.clearDisconnected", () => server.clearDisconnected()),
    vscode.commands.registerCommand("okami.restartServer", () => restart()),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration("okami.port") || e.affectsConfiguration("okami.host")) {
        restart();
      }
    }),
    { dispose: () => server && server.stop() },
  );

  server = new SessionServer();
  inspection.setServer(server);
  visualizers = require("./visualizers").register(context, () => server.sessions.values());
  server.on("warning", (text) => log.appendLine(`warning: ${text}`));
  server.on("changed", (session) => onChanged(context, session));
  server.on("message", (session, message) => {
    // The webview speaks the same protocol: forward hello and snapshots.
    if (message.type === "hello" || message.type === "snapshot") {
      post(session.id, message);
    }
    if (message.type === "hello") visualizers.tell(session);
    if (message.type === "snapshot") showBlock(session.id);
  });
  await listen();
}

function config() {
  const c = vscode.workspace.getConfiguration("okami");
  return { host: c.get("host", "127.0.0.1"), port: c.get("port", 7878), open: c.get("openGraphOnConnect", false) };
}

async function listen() {
  const { host, port } = config();
  try {
    await server.start(host, port);
    log.appendLine(`listening on ${host}:${port}`);
  } catch (err) {
    const message = `okami: can't listen on ${host}:${port} (${err.message}). Is another VS Code window already listening? Change "okami.port" to use another port.`;
    log.appendLine(message);
    vscode.window.showWarningMessage(message);
  }
  updateStatus();
}

async function restart() {
  await server.stop();
  const old = server;
  server = new SessionServer();
  for (const event of ["warning", "changed", "message"]) {
    for (const listener of old.listeners(event)) {
      server.on(event, /** @type {any} */ (listener));
    }
  }
  // The panels' processes still run: their sessions carry over.
  server.adopt(old);
  inspection.setServer(server);
  tree.refresh();
  await listen();
}

/** @param {vscode.ExtensionContext} context @param {import("./sessions").Session | null} session */
function onChanged(context, session) {
  tree.refresh();
  updateStatus();
  if (!session) {
    return;
  }
  if (!session.connected) {
    log.appendLine(`${session.title} disconnected`);
    post(session.id, { type: "disconnected" });
  } else if (session.graph && config().open && !autoOpened.has(session.id)) {
    autoOpened.add(session.id);
    log.appendLine(`${session.title} connected`);
    showGraph(context, session, true);
  }
}

function updateStatus() {
  const all = [...server.sessions.values()];
  const live = all.filter((s) => s.connected).length;
  if (!server.server) {
    status.text = "$(warning) okami";
    status.tooltip = "The okami inspection server isn't running (see the okami output channel)";
  } else {
    status.text = live ? `$(type-hierarchy) okami: ${live}` : "$(type-hierarchy) okami";
    status.tooltip = live ? "Show the compute graph" : `Waiting for okami on ${config().host}:${config().port}`;
  }
  status.show();
}

/**
 * Each graph panel as the Properties view's source.
 * @type {Map<number, import("./propertiesView").Source & { block: string | null }>}
 */
const sources = new Map();

/** Open the Properties tab for a block just double-clicked (unless `okami.properties.revealOnSelect` is off); it doesn't take focus. */
function revealProperties() {
  if (vscode.workspace.getConfiguration("okami").get("properties.revealOnSelect", true)) properties.reveal();
}

/** Give the Properties view a session's selected block, on its latest graph. @param {number} id */
function showBlock(id) {
  const source = sources.get(id);
  const session = server.sessions.get(id);
  if (!source || !session || !session.graph) return;
  properties.update(source, { type: "block", engine: session.graph, block: source.block });
}

/** Send a message to a session's webview, if it's open and loaded. */
function post(sessionId, message) {
  const panel = panels.get(sessionId);
  if (panel && ready.has(sessionId)) {
    panel.webview.postMessage(message);
  }
}

/**
 * Open (or reveal) the graph of `session`; without one, of the only
 * session, or ask.
 * @param {vscode.ExtensionContext} context
 * @param {import("./sessions").Session} [session]
 * @param {boolean} [background] don't take focus
 */
async function showGraph(context, session, background = false) {
  if (!session) {
    const all = [...server.sessions.values()];
    if (all.length === 0) {
      vscode.window.showInformationMessage(`No okami is connected (listening on ${config().host}:${config().port}).`);
      return;
    }
    if (all.length === 1) {
      session = all[0];
    } else {
      const pick = await vscode.window.showQuickPick(
        all.map((s) => ({ label: s.title, description: s.connected ? "connected" : "disconnected", session: s })),
        { placeHolder: "Which okami?" },
      );
      if (!pick) {
        return;
      }
      session = pick.session;
    }
  }
  const existing = panels.get(session.id);
  if (existing) {
    existing.reveal(undefined, background);
    return existing;
  }
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  const panel = vscode.window.createWebviewPanel(
    "okami.graph",
    `okami graph · ${session.title}`,
    { viewColumn: vscode.ViewColumn.Active, preserveFocus: background },
    {
      enableScripts: true,
      // Keep the WebAssembly app (and its pan/zoom/selection) alive when the tab is hidden.
      retainContextWhenHidden: true,
      localResourceRoots: [media],
    },
  );
  panel.iconPath = vscode.Uri.joinPath(media, "icon.svg");
  panels.set(session.id, panel);
  const id = session.id;
  // The Properties view follows this graph while it's the active tab: the
  // selected block's details (on the latest snapshot).
  /** @type {import("./propertiesView").Source & { block: string | null }} */
  const source = {
    state: null,
    // The Properties view asks to go to another block (the other end of a
    // link was clicked): the graph selects it, brings it into view and
    // reports it back (`selected`), which updates the Properties view.
    handle: (/** @type {any} */ message) => {
      if (message.type === "select" && typeof message.block === "string") {
        post(id, { type: "select", block: message.block });
      }
    },
    block: /** @type {string | null} */ (null),
  };
  sources.set(id, source);
  properties.follow(source);
  panel.onDidChangeViewState((e) => {
    if (e.webviewPanel.active) properties.follow(source);
  });
  panel.onDidDispose(() => {
    properties.forget(source);
    sources.delete(id);
    panels.delete(id);
    ready.delete(id);
  });
  panel.webview.onDidReceiveMessage((message) => {
    const current = server.sessions.get(id);
    if (message.type === "ready") {
      ready.add(id);
      // Catch the view up: who it is and the latest graph.
      if (current && current.hello) post(id, { type: "hello", ...current.hello });
      if (current && current.graph) post(id, { type: "snapshot", engine: current.graph });
      if (current && !current.connected) post(id, { type: "disconnected" });
      if (panel.pendingWorkstream !== undefined) post(id, { type: "show_workstream", id: panel.pendingWorkstream });
      if (panel.pendingSelect) post(id, { type: "select", block: panel.pendingSelect });
      showBlock(id);
    } else if (message.type === "error") {
      log.appendLine(`graph view: ${message.message}`);
      require("./notify").errors().error(`graph view ${id}`, `the graph view: ${message.message}`);
    } else if (message.type === "selected") {
      // Ours, not okami's: the Properties view shows the block, and the
      // Workstreams view highlights it.
      source.block = message.block || null;
      showBlock(id);
      revealInTree(id, source.block);
      if (message.picked) revealProperties();
    } else if (current) {
      // Protocol messages for okami (request_snapshot, ...).
      current.send(message);
    }
  });
  panel.webview.html = webviewHtml(panel.webview, media, "graph");
  return panel;
}

/**
 * Open the graph with workstream `wsId`'s lane open and in view (clicked in
 * the tree), its root selected for the Properties view.
 */
async function showWorkstream(context, session, wsId, rootId) {
  const panel = /** @type {any} */ (await showGraph(context, session, true));
  if (!panel) return;
  if (ready.has(session.id)) {
    post(session.id, { type: "show_workstream", id: wsId });
    if (rootId) post(session.id, { type: "select", block: rootId });
  } else {
    panel.pendingWorkstream = wsId;
    panel.pendingSelect = rootId;
  }
}

/** Reveal a block in the graph (clicked in the tree). */
async function selectBlock(context, session, blockId) {
  const panel = /** @type {any} */ (await showGraph(context, session, true));
  if (!panel) return;
  if (ready.has(session.id)) {
    post(session.id, { type: "select", block: blockId });
  } else {
    panel.pendingSelect = blockId;
  }
}

// ---- the sidebar tree ----------------------------------------------------------------

class SessionTree {
  constructor() {
    this.emitter = new vscode.EventEmitter();
    this.onDidChangeTreeData = this.emitter.event;
  }

  refresh() {
    this.emitter.fire(undefined);
  }

  /** @param {any} item */
  getTreeItem(item) {
    return item;
  }

  /** @param {any} [parent] */
  getChildren(parent) {
    if (!parent) {
      return [...server.sessions.values()].map(sessionItem);
    }
    const graph = parent.session.graph;
    if (!graph) {
      return [];
    }
    if (parent.kind === "session") {
      return graph.workstreams.map((ws) => workstreamItem(parent.session, ws));
    }
    const blocks = new Map(parent.ws.blocks.map((b) => [b.id, b]));
    return (parent.block ? parent.block.children : [])
      .map((id) => blocks.get(id))
      .filter(Boolean)
      .map((block) => blockItem(parent.session, parent.ws, block));
  }

  /** For `reveal`: a block's parent block (or its workstream, shown as the root), a workstream's session. @param {any} item */
  getParent(item) {
    if (item.kind === "session") return undefined;
    if (item.kind === "workstream") return sessionItem(item.session);
    const parentId = item.block.parent;
    if (!parentId || parentId === item.ws.root) return workstreamItem(item.session, item.ws);
    const parent = item.ws.blocks.find((/** @type {any} */ b) => b.id === parentId);
    return parent ? blockItem(item.session, item.ws, parent) : workstreamItem(item.session, item.ws);
  }
}

// Tree items, made the same way every time with stable ids, so `reveal`
// can find one it didn't hand out (a block selected in the graph).

/** @param {import("./sessions").Session} session */
function sessionItem(session) {
  const item = new vscode.TreeItem(session.title, vscode.TreeItemCollapsibleState.Expanded);
  item.id = `session/${session.id}`;
  item.description = session.connected ? "connected" : "disconnected";
  item.iconPath = new vscode.ThemeIcon(session.connected ? "vm-running" : "debug-disconnect");
  item.tooltip = session.details;
  item.contextValue = "session";
  item.command = { command: "okami.showGraph", title: "Show graph", arguments: [{ session }] };
  return Object.assign(item, { session, kind: "session" });
}

/** A workstream is shown as its root block, which carries its name. @param {any} session @param {any} ws */
function workstreamItem(session, ws) {
  const graph = session.graph;
  const root = ws.blocks.find((/** @type {any} */ b) => b.id === ws.root);
  const item = new vscode.TreeItem(ws.label, vscode.TreeItemCollapsibleState.Collapsed);
  const type = root ? `${shortType(root.type_name)} · ` : "";
  item.description = `${type}${ws.realtime ? "real-time · " : ""}${ws.blocks.length} blocks`;
  // The icon its module chose (a Codicon name), else a generic one.
  item.iconPath = new vscode.ThemeIcon(ws.icon || (ws.realtime ? "pulse" : "server-process"));
  item.id = `${session.id}/${ws.id}/${graph.revision}`;
  item.command = {
    command: "okami.showWorkstream",
    title: "Show in graph",
    arguments: [session, ws.id, root ? root.id : null],
  };
  return Object.assign(item, { session, ws, block: root, kind: "workstream" });
}

/** @param {any} session @param {any} ws @param {any} block */
function blockItem(session, ws, block) {
  const collapsible = block.children.length
    ? vscode.TreeItemCollapsibleState.Collapsed
    : vscode.TreeItemCollapsibleState.None;
  const item = new vscode.TreeItem(block.label || "(root)", collapsible);
  item.id = `${session.id}/${ws.id}/${session.graph.revision}/${block.id}`;
  // A phase's own block is labelled by what it does: lead with its phase.
  const parent = ws.blocks.find((/** @type {any} */ b) => b.id === block.parent);
  const phase = block.phase && !(parent && parent.phase) ? `${phaseTitle(block.phase)} · ` : "";
  item.description = `${phase}${shortType(block.type_name)}`;
  item.tooltip = `${block.path}\n${block.type_name}\nruns #${block.order}\n${block.id}`;
  item.iconPath = new vscode.ThemeIcon(block.children.length ? "symbol-namespace" : "symbol-class");
  item.command = { command: "okami.selectBlock", title: "Show in graph", arguments: [session, block.id] };
  return Object.assign(item, { session, ws, block, kind: "block" });
}

/**
 * Select a block's row in the Workstreams view (selected in the graph),
 * expanding its parents, without taking focus. Only while the view is
 * showing: it shouldn't switch the side bar.
 * @param {number} id the session @param {string | null} blockId
 */
function revealInTree(id, blockId) {
  const session = server.sessions.get(id);
  if (!sessionsView || !sessionsView.visible || !session || !session.graph || !blockId) return;
  for (const ws of session.graph.workstreams) {
    const block = ws.blocks.find((/** @type {any} */ b) => b.id === blockId);
    if (!block) continue;
    const item = block.id === ws.root ? workstreamItem(session, ws) : blockItem(session, ws, block);
    sessionsView.reveal(item, { select: true, focus: false, expand: false }).then(undefined, (err) => {
      log.appendLine(`workstreams: couldn't show ${blockId}: ${err.message || err}`);
    });
    return;
  }
}

/** `begin` → `Begin`: a phase as the graph's bands title it. @param {string} phase */
function phaseTitle(phase) {
  return phase.charAt(0).toUpperCase() + phase.slice(1);
}

/** `a::b::Gain<c::D>` → `Gain<D>` (as okami_ui::short_type does). */
function shortType(name) {
  return name.replace(/[A-Za-z0-9_]+(::[A-Za-z0-9_]+)+/g, (p) => p.slice(p.lastIndexOf("::") + 2));
}

function deactivate() {
  require("./sharedHelper").stopAll();
  return server && server.stop();
}

module.exports = { activate, deactivate };
