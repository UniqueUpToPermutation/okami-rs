# okami-ui

egui panels and the window module. Without the default `winit` feature,
okami-ui is egui + okami-protocol and builds for WebAssembly (the webview).
The patch editor (egui-snarl) and the `okami` desktop app were removed on
2026-12-05 (decisions.md); sound from a keyboard is an engine project's
`audio` module (okami-engine.md).

- `winit.rs` (feature **`winit`**, default; `okami_ui::register` adds
  the kind): the engine module that opens the window. `configure` makes
  the `EventLoop` (winit panics off the main thread: caught, the module
  fails) and adds the `ui` workstream (root `Ui`, not phased, with a
  `should_loop` output, tag `SHOULD_LOOP`, always `true`: the host loop
  stops stepping it once nothing asks; the UI's parts as children;
  for now `window: WindowInput`: `input` inbox, capacity 1024 →
  `pointer`, `keys`, `text`, `window`, `events` outboxes, floated up); `start` takes the runner; `host_loop` hands the event loop
  to the runtime (see [okami-engine.md](okami-engine.md)). In the loop:
  `window_event` → `translate` (winit → `okami_core::input`, tracking
  modifiers; a finger is the left button, and leaves when lifted) → `MailSender`; `about_to_wait` steps `ui` if anything
  arrived or `rate` is due, runs `host.update()` at the engine's rate,
  sleeps with `WaitUntil`. Close → step, one last update, stop.
  `find(&engine)` returns the outboxes (by root type) for modules
  configured later. Or by tag (2026-12-11): each `WindowInput` outbox
  provides one (`POINTER_INPUT`, `KEY_INPUT`, `TEXT_INPUT`,
  `WINDOW_INPUT`, `ALL_INPUT`), so a block in another workstream (a game
  block in the sim) gets the input with `#[inbox(requests = …)]`, linked
  by the engine when its workstream is added. The game's controllers are in
  `ui` itself (`Ui::new(controllers)`), after `window`, whose output `WINDOW_EVENTS`
  they read in the same step. `CaptureCursor` holds and hides the cursor while the game asks
  (`CURSOR_CAPTURE`), and `device_event` then posts the mouse's `Motion` (on macOS `raw_mouse.rs` instead: an event monitor
  adding up the mouse's own movement, posted at most every 2 ms; winit's has pointer acceleration in it). The first `Resized` is
  posted when the window opens, so a requester learns the size at once. The window reaches other modules through the
  startup workstream: `resumed` opens it into a `OnceLock` slot and then
  calls `host.startup()`, which runs the startup block `OpenWindow` (it
  outputs the window, tag `okami_engine::window::WINDOW`, or fails if
  there's none); `false` → stop and exit the loop. `exiting` calls
  `host.shut_down()`, so the window exists during shutdown. In the browser
  the loop is started by `spawn_app` and the window is the page's
  `<canvas id="okami">`, or a new canvas if it has none (`in_page`).
  `SharedWindow` keeps the size in one `AtomicU64`, updated on
  `Resized`, so the render thread never asks winit. Example: `cargo run -p okami-ui --example
  input_monitor`. `KeyEvent` can't be built outside winit, so the
  keyboard path is tested by hand only.
- `graph_view.rs`: `GraphView`, a read-only view of the block engine's
  compute graph from an `okami_protocol::EngineGraph`. Used by the VS Code
  extension's webview (`okami-webview`); usable in the app too. See
  [okami-vscode.md](okami-vscode.md#the-graph-view-okami-uisrcgraph_viewrs).
- `canvas.rs`: **the one graph renderer**, `GraphCanvas` (design:
  [material-blocks.md](../design/material-blocks.md) §2). Every graph
  view (workstreams, materials, okami-webview's state machines and
  behaviours) is a
  configuration of it; none draws nodes or wires itself. A wire going
  backwards (its input left of its output) loops below both ends
  (`curve`), so one running back doesn't lie along one running forward. With nodes
  selected (`CanvasNode::selected`), the wires touching none of them are
  greyed out (`greyed_out`, `dimmed`: the weak text colour at
  `DIMMED_WIRE` opacity, owner 2026-12-23), in every view, a wire's own
  stroke too; and so are the pins no coloured wire is on (`lit_pins`,
  `PinLook::dimmed`, `DIMMED_PIN`); the wires on the selection are drawn
  `LIT_WIRE` times thicker and opaque (`opaque`: a wire
  coloured by the half-transparent weak text colour too).
  So are the wires on the node under the pointer, and those the view says
  stand out (`CanvasWire::lit`: a transition being taken); with nothing
  selected the rest are quiet (`QUIET_WIRE`; all of it in `wire_stroke`).
  - **The model:** `show(ui, &mut [CanvasNode], &[CanvasWire], &mut dyn
    CanvasViewer) -> CanvasResponse`. A `CanvasNode` is an id (keeps its
    measured size across frames and rebuilds), a top-left `pos` (dragging
    changes it when `movable`), pin counts, a `min_size` and `selected`. A
    `CanvasWire` runs from an `End` (`Pin { node, pin }`, or `At(pos)`: a
    closed lane's title bar) to another, its stroke given or its output
    pin's colour.
  - **The viewer** (`CanvasViewer`) says what's in each node: `frame`
    (`NodeFrame`: fill, `heading` (behind the header; `heading_fill`, in a
    kind's colour or none), stroke, rounding, `side`/`top`/`bottom` margins;
    `standard` is the shared box: a solid card, `node_fill`, its shades
    mixed from the theme's window and text colours, so they show in a light one too), `header`, `input`/`output` (a row's
    content, laid out from the edge inward, returning its `PinLook`:
    circle, square or triangle, filled or hollow, a tooltip), `body`,
    `decorate` (over the node once its box is known), `background` (lanes,
    bands, frames; clickable), `foreground`, and the node and background
    context menus.
  - **A node's layout:** the header, then one row per pin pair (input `i`
    left, output `i` right, `ROW_HEIGHT` or taller), then the body; the
    box fits what they took (at least `min_size`), pins on its edges in
    their rows' middles. Rows lay out from both edges, so the width must
    be known first: the canvas keeps each node's size from the last frame
    and, when it changed, asks egui to discard the frame and lay it out
    again (`request_discard`), so nothing flickers. The node's own click
    and drag area is registered *before* its content, with that kept size,
    so buttons inside it still get their clicks.
  - **Interaction:** pan and zoom are an `egui::Scene` (scroll pans; pinch
    or ctrl+scroll zooms); clicking a node reports it (with shift or
    command: add to the selection); dragging a movable node moves it, and
    every selected one with it if it's selected; `with_drag_select` makes
    a background drag a selection rectangle (`CanvasResponse::selected`,
    `SelectMode`: shift adds, command takes away), the right or middle
    button panning instead. `with_wiring` makes pins draggable: a drag
    from a pin draws a dashed wire to the pointer, and releasing it near a
    pin of the other side (within `2 * PIN_RADIUS + 6`) reports it as
    `CanvasResponse::wired` (`PinRef`s, the output end first; the viewer
    decides whether it's allowed). A pin's drag area is registered after
    its node's, so pressing a pin never drags the node.
    `fit()` / `set_view_rect`. Wires are painted
    into a slot reserved under the nodes, once the pins are placed.
  - **The shared look:** sizes (`TITLE_SIZE`, `SUBTITLE_SIZE`,
    `PIN_LABEL_SIZE`, `PIN_RADIUS`, `NODE_ROUNDING`, `PAD`; `NODE_INSET`,
    pin centre to label and title indent; `TITLE_TOP`, `TITLE_HEIGHT`,
    `HEADER_HEIGHT`, `ROW_HEIGHT`), `NodeHeader { icon, title, subtitle }` (one
    line, the subtitle after the title, in the middle of a heading a little taller than a row),
    `node_stroke`, `CanvasText` (sharp text on the zoomed scene; `label`
    allocates the zoom-1 size and draws it sharp; `wrapped`, `selectable`:
    never an egui text widget in a node, it blurs zoomed in), `draw_curve`, `line`,
    `type_color` (the workstream viewer's hash colour per Rust type).
  - **Gotcha:** text has no width in a headless test context (glyphs
    aren't measured yet), so a test that needs sizes allocates fixed ones.
  - **Seeing it:** `cargo run -p okami-webview --example screenshot` draws
    either webview view in a window and saves a PNG (clicks can be given
    as `x,y`); see [workflow.md](workflow.md).
- `graph_view.rs` on the canvas: `BlockViewer` (header, interface rows,
  lanes and bands in `background`, `host` labels in `foreground`); the
  layout (`GraphLayout`) is unchanged and gives each box as `min_size`,
  so it looks as it did before (checked pixel for pixel).
- `material_graph.rs`: `MaterialGraphView`, a material's or function's
  graph from an `okami_protocol::material::InspectedGraph`, on the canvas
  (its `Viewer` is the material configuration). Nodes drag (their places
  are saved), a click selects (shift adds), a background drag selects with
  a rectangle; wiring is later work. The view keeps `nodes`, `places` and
  `wires` (by index) and makes `CanvasNode`s of them each frame.
  `set_graph(identity, graph, &GraphContext { parameters: &[ParamInfo],
  errors, marked, functions, split_outputs, .. })` keeps a copy and builds
  the nodes (`split_outputs`: a texture's outputs a node each,
  `outputs:<name>`, saved in `[layout]` as `output:<name>`, its block the
  bake's `output <name>`; a material's, one `outputs` node with a pin per
  output; keeping
  nodes the user moved, i.e. not where the last layout put them, and
  what's expanded, while `identity` is the same; another identity is a new
  view, fitted once drawn); expanding or collapsing a call builds it
  again. `fit()`, `show(ui, &mut dyn Textures)` (the app's texture
  source), `take_events()` (`GraphEvent::Open { node }`;
  `GraphEvent::Moved { layout }` when moved nodes are let go: every box's
  place by its `[layout]` name, `ViewNode::save`, read back through
  `InspectedGraph::layout`; `GraphEvent::SetComment` / `RemoveComment` for
  comments, added and edited through right-click menus where
  `GraphContext::editable`). `selected_preview()`: what the preview
  shows of the one node selected (`Previewed::Node` / `Output`, where
  `GraphContext::previews`: an op, inside an expanded function as its
  key's path `lit/scaled`, and split outputs; `preview_of`). Pure parts, tested without egui:
  `build` (scopes: the graph given and each expanded call's function
  graph, keys prefixed `<call>/`; every source a node:
  `const:<node>.<input>` per use, `param:<name>` and `input:<name>`
  shared, `default:<call>.<input>` for an expanded call's defaulted input;
  a node with a body gets a pin per node around it that the body reads,
  `ports_of`;
  `resolve` wires through expanded calls both ways) and `layout`
  (compound: each scope in columns back from its end, rows level with
  what each member feeds, an expanded call one box in its
  parent's). The frames, and their clickable titles (collapse, open),
  are drawn in the viewer's `background` from the node boxes of the last
  frame. Type colours and icons (`type_color`, `draw_type_icon`) are
  here. See
  [okami-vscode.md](okami-vscode.md#the-material-inspector-okami-webviewsrcmaterialrs-materialpaneljs).
- `property_inspector.rs`: `PropertyInspector`, a schema-driven editor
  for *layered* settings. Rows are `Property { schema: &PropertySchema
  (okami_protocol::content), inherited, inherited_from, own }`; `show`
  returns `PropertyChange::{Set, Reset}`. Rows are read-only until
  modified: a pencil toggle first (`modify(property, on)`: on = `Set` to
  the inherited value, off = `Reset`), then the name (bold when modified,
  weak otherwise; tooltip: doc, inherited value and its source, default),
  then the editor by `PropertyEditor` (switch / slider when both ends are
  given, logarithmic for wide int ranges / drag value / text box / combo),
  disabled unless modified. A value of the wrong type (hand-edited file) is shown with a
  warning, not editable; floats accept ints. Changes are reported every
  frame (slider drags): callers debounce. Not tied to files or to
  okami-content, and builds for WebAssembly. No crate was used: egui-probe
  and the like inspect Rust types compiled into the app, and these types
  live in okami-content, which doesn't build for the browser.
