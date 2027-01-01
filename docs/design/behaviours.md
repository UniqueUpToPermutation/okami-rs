# Design: behaviours (entities talking in signals)

**Status:** step 1 built (2026-12-10): the file, `okami-behaviour`, the
`Behaviour` component, the `RunBehaviours` block, the nodes of §3, the
`signals` example. Step 2 in part (2026-12-10): the Behaviours tab in VS
Code edits the graphs; signals shown live from the helper are still to
come. Step 3 in part (2026-12-11, §8): mouse clicks, raycasts, a game's
own blocks, and timelines made while the game runs.
Owner's decisions are under *Decisions*; **Proposal** marks the agent's.

## Owner's brief (2026-12-10)

> Now I want to start implementing the behaviour system. It will be very
> similar to unreal's blueprint system. Entities communicate via signals.
> Each entity has a set of input signals and output signals and a single
> behaviour routes data from input to output. So for example, OnTick is an
> input signal and will carry with it timing information, then we can
> string together blocks to form interesting behaviours. In particular,
> behaviours can do things like trigger animations, or state transitions,
> set component data, etc. There will need to be a dynamic block in the
> simulation called "Run behaviours" that executes everything and it will
> need read access to the ECS. We should be able to trivially parallelize
> behaviours and our policy will be to continue to run behaviours in
> parallel until there are no more signals pending.

## Decisions (owner)

B1. **Writes land at the end of the step.** Every behaviour reads the
    world as it was when the step began; what behaviours write is collected
    and applied once, after the last wave. Two writes to the same field in
    one step: the later wave wins, ties by entity order. (Like the rest of
    the ECS: start-of-step reads, staged stores.)
    **But a behaviour's own variables change at once** (2026-12-27): what follows in the run,
    and what the entity hears later in the step, finds them so.
B2. **A signal is sent to an entity**: itself, its parent, its children, an
    entity of its scene by name, or an entity it was given (a signal's
    payload). The receiver handles it if its behaviour has that input;
    otherwise the signal is dropped.
B3. **Exec and data pins**, as in Blueprints: an input signal starts an
    execution wire through action nodes, in order (set a component, play an
    animation, fire a trigger, send a signal, branch); pure nodes (maths,
    reading a component) are evaluated when an action needs their value.
B4. **Behaviours live in the scene file**, beside its generators; an
    entity's `Behaviour` component names one. The runtime comes first, the
    VS Code graph editor (on the existing graph canvas) after.
B5. **An entity runs any number of behaviours** (owner, 2026-12-10: "allow
    multiple behaviours per entity"), listed in its `Behaviour`: `run =
    [{ graph = "door", speed = 2.0 }, { graph = "blink" }]` (the single
    form `graph = "door"` still reads, as one). Each runs on its own, with
    its own variables; a signal reaching the entity runs every one that
    handles it, in the list's order.
B6. **An entity sets its own starting values of a behaviour's variables**
    (owner: "behaviours can also have parameters that you should be able
    to set in the properties menu"; chosen: editable variables, not
    separate read-only parameters, like Unreal's *instance editable*): in
    its list item, beside `graph`, of the variable's kind; the rest start
    at the graph's values. Properties shows each behaviour's variables,
    the graph's values dimmed, the entity's own where it has them.

## 1. The file (Proposal)

A behaviour is a graph of named nodes under `[behaviours.<name>]`, written
like a generator's nodes (`{ op = ..., pin = ... }`, an input naming
another node's output as `"node.pin"`, or an inline node); an entity uses
one with a `Behaviour` component:

```toml
[[entity]]
name = "door"
[entity.Behaviour]
run = [
  { graph = "door", open = true },   # a [behaviours.door] of this scene, starting open
  { graph = "blink" },               # any number, each its own variables
]

[behaviours.door]
# Opens when something says "open", says "opened" to whoever asked.

[behaviours.door.variables]
open = false              # kept by each entity, between steps

[behaviours.door.nodes]
asked  = { op = "on", signal = "open", then = "check" }
check  = { op = "branch", if = { op = "not", x = "open" }, then = ["swing", "mark", "reply"] }
swing  = { op = "fire", machine = "door", trigger = "open" }
mark   = { op = "set_var", var = "open", value = true }
reply  = { op = "send", signal = "opened", to = "asked.from" }
```

- **Exec:** an event or action node's `then` names the node(s) to run
  next, in order (a list is a sequence); `branch` has `then` and `else`.
  Exec wires may not loop (checked when the scene loads), so a run always
  ends.
- **Data:** an input is a constant (`2.0`, `true`, `[0, 1, 0]`), a node's
  output (`"tick.time"`; `"node"` alone is its only output), a variable
  (`"open"`), `"self"`, or an inline pure node. Data wires may not loop
  either.
- **Input signals** are the behaviour's `on` nodes (and `on_tick`,
  `on_start`); **output signals** its `send` nodes. Both are read from the
  graph (`Graph::inputs`, `Graph::outputs`), not declared twice.

## 2. Values

`Bool`, `Number` (f32), `Vec3`, `Vec4`, `Entity`, `Text`, and `None` (what a
missing thing reads as: a parent the root hasn't). Text is a variable's value
(`scene = "scenes/maze.scene.toml"`), or written in a pin if it's a content
path: with a `/`, and no node or variable called that (other text there names
one of those). Maths broadcasts a
number over a vector. A value of the wrong type for a pin makes the action
do nothing (it never panics on the live path); the scene's check catches
what it can when it loads (unknown ops, pins, nodes, signals' shapes).

## 3. The nodes of step 1 (Proposal)

| Kind | Nodes |
|---|---|
| Events (start exec) | `on_tick` (`dt`, `time`, `step`), `on_start` (the first step an entity has the behaviour), `on { signal }` (`value`, `from`) |
| Actions (exec) | `set { of?, component, field, value }`, `set_var { var, value }`, `play`/`stop { animation }`, `fire { machine, trigger }`, `send { signal, to, value? }`, `branch { if }`, `sequence` |
| Pure | `add` `sub` `mul` `div` `min` `max` `mod` (`a`, `b`), `neg` `abs` `sin` `cos` `floor` `fract` `not` (`x`), `lt` `le` `gt` `ge` `equals` `ne` `and` `or` (`a`, `b`), `select { if, a, b }`, `vec3 { x, y, z }`, `x`/`y`/`z`/`w { of }`, `get { of?, component, field }`, `parent { of? }`, `entity { name }`, `get_var { var }` |

A variable is read by a `get_var` node (owner, 2026-12-10: "variables
should be blocks", as Blueprint's get nodes), or by its bare name in a
pin (`b = "place"`), which the Behaviours tab shows as a get node there
and writes out as one when it's edited or wired elsewhere.

`to` of `send` takes an entity, or `"children"` (each child). `of`
defaults to `self`. In step 1 `get` reads a `Transform`'s `translation`,
`rotation_degrees` or `scale`; `set` writes those, or a field of any
registered component of an entity of the behaviour's scene (the rest
of it stays as it is: §6).

## 4. Running: the `RunBehaviours` block (Proposal)

One block in the sim's Parallel phase (`run behaviours`), the
"dynamic block" of the brief: which entities run and what they do comes
from the world, not from the block graph.

1. **Wave 0:** every entity with a `Behaviour` gets `start` (its first step), the step's clicks, keys
   and signals from outside, and then `tick` (if one of its behaviours has an `on_tick`): last, so that
   what moves every step does so on what its player said in this one. Every signal
   an entity gets runs each of its behaviours that handles it, in its
   list's order, each reading and writing its own variables.
2. **A wave** runs every entity with pending signals **in parallel**
   (rayon, the engine's pool): each runs its signals in the order they
   came, reading only the start-of-step world, and returns what it did
   (*effects*): writes, animation commands, signals sent.
3. Signals sent become the next wave's; **waves go on until none are
   pending** (the brief's policy), at most 64 a step: past that the rest
   are dropped and it says so once (a behaviour pinging itself forever
   must not hang the sim). A step stepped again hears what local entities (not `Server`) sent
   from the record, each signal in the wave it was in, before that wave's others
   (multiplayer.md §4).
4. **After the last wave** the effects are applied in order (wave, then
   entity, then the order a run made them): `Store<Transform>`, a
   `DynamicStore` for other components, `TrackControl` to `Animate` (for
   the behaviour's own scene instance), and the `Behaviour`s' variables.

Each run is a pure function of (graph, entity, signal, start-of-step
world, the entity's own variables), so the order runs happen in can't change the result: the
parallelism is free, and a step is deterministic.

Variables are the exception to B1 (since 2026-12-27): `set_var` is seen by whatever
runs after it on that entity, in the same run too, so a behaviour counting the signals it
gets in one step counts them all. An action that uses a variable's old value goes before the `set_var`.

**Behaviours in Rust** run in the same waves: [rust-behaviours](rust-behaviours.md).

## 5. Where the code lives (Proposal)

- **`okami-behaviour`** (new, plain data like `okami-animation`): the file
  format, checking and building a `Graph`, the values and the interpreter
  (`run`), generic over the entity type and reading the world through a
  small `World` trait. Shared later by the VS Code editor (WebAssembly).
- **`okami-ecs`**: the `Behaviour` component (the graph, the variables, the
  scene's entities mapped to the instance's own, so `entity { name }` finds
  its scene's), made by the scene importer from `[behaviours]` and
  `[entity.Behaviour]`.
- **`okami-sim`**: `RunBehaviours`, linked like any block (its
  `Out<TrackControl>` to `Animate` by `TrackControlLinks`).

## 6. Limits of step 1

- `set` changes only its field: the rest of the component stays as it is now,
  whoever set it (an entity without the component gets the file's, or its
  defaults). The component's type `#[derive(Component)]`s (okami-ecs); a field
  takes a number, 2–4 of them, true or false, or text: a `String`, an enum's
  word, an asset's path. Reading any registered component through the
  registry is later.
- No timers (`delay`: behaviours in Rust have `cx.wait`), loops over entities, or events from MIDI
  yet (the mouse and keys: §8).

## 7. Steps

1. The runtime: the file, `okami-behaviour`, `Behaviour`, `RunBehaviours`,
   the nodes above, an example with a golden image.
2. The editor: a Behaviours tab on the graph canvas (nodes, exec and data
   wires), the selection in Properties, signals shown live from the
   helper. **Built, but for the live signals:** the tab (`BehavioursApp`
   in okami-webview, `behavioursPanel.js`) shows one behaviour at a time on
   `GraphCanvas`: a node per named node and per inline pure node (to the
   left of its owner), exec wires and data wires; nodes added from a
   right-click menu (`okami_behaviour::catalogue`: every op's pins,
   grouped), wired by dragging from pin to pin (`GraphCanvas::with_wiring`;
   wiring from an inline node first makes it a named one), moved (saved
   as `[behaviours.<name>.places]`), unwired and deleted (its menu, Delete or
   Cmd/Ctrl+Backspace), several at once (the background dragged, or
   shift-click, selects; the right or middle button pans); behaviours
   added, renamed (entities' `graph` follow) and deleted. **Nodes have no
   names to show** (owner, 2026-12-10): each is titled by what it does to
   what (an `on` node by its signal, `play`/`stop` by the animation, a
   variable's node by the variable, `set` by `Component.field`, maths and
   comparisons as they're written: `gt` is *a > b*, `OpInfo::label`); the
   file's keys are made up (`get_var`, `branch2`) and only wires use
   them; a node may have a `comment` (shown over it). **A variable is its
   nodes:** *New variable* in the background menu makes one (starting at
   0) and a node reading it; selected, Properties names it (renamed
   everywhere) and sets its starting value; deleting its last node
   removes it (`[variables]` only holds starting values; a variable no
   table lists starts with none). The selected node's pins and comment
   are edited in Properties (`BehaviourForm`). Every change is an edit of the scene file through
   `toml_edit` (undo, save), written only if the file hasn't changed under
   it.
3. More nodes and events (timers, input, reading any component). **In
   part:** §8.

## 8. Clicks, raycasts, a game's own blocks, timelines (2026-12-11)

The owner's brief, for a game whose cube rolls where you click:

> The controller should have a controller behavior that has an event for
> mouse click, performs a raycast, finds the location associated with it,
> and then sends a signal to the player that he should move there. At that
> point, the player creates a timeline in the scene above him that moves
> him, waits for that timeline to signal him back, at which point, he
> signals back to the controller, the whole while keeping the controller as
> a variable. [...] a behavior block for raycast (in engine), a behavior
> block for figuring out pathing to that location (our game), and a
> behavior block for creating the timeline (our game).

(The timeline signalled back at first; since the same day its block's
`then` waits for it instead.)

**New nodes** (the engine's):

| Node | |
|---|---|
| `on_click { button }` | Event: `left`, `middle` or `right` pressed. Outputs `origin`, `direction`: the ray from the scene's first camera through the mouse |
| `on_mouse_move` | Event: what the mouse points at may have changed (it moved, or the camera did), once a step at most. `origin`, `direction` as `on_click`'s; none once it leaves the window, so a `raycast` from it misses |
| `on_key { key }` | Event: a key pressed, once however long it's held. By its place on a US keyboard, spelt as okami's `Key` (and the web's `KeyboardEvent.code`): `KeyA`, `ArrowLeft`, `Space` |
| `mouse_ray` | Pure: `origin`, `direction` of what the mouse points at now, for any event (a key, a tick): `on_mouse_move`'s ray, there every step. None while it's outside the window |
| `own_player` | Pure: this scene's player that's played here (`PlayedBy`; [multiplayer](multiplayer.md) §3), none for a program that only watches. For entities that aren't shared, as a controller: it's another in each program |
| `raycast { origin, direction }` | Pure: `hit`, `point`, `normal`, `entity`, `distance` of the first `Collider` (the collision world as the step began) |
| `find_path { graph, from, to, mover?, costs?, algorithm? }` | Pure: `found`, `path`, `cost`: the cheapest way for `mover` through the `NavGraph` on `graph`, each edge costing what the game's rule `costs` says ([navigation](navigation.md)) |
| `child { of?, tag }` | Pure: the child with a tag ([tags](tags.md)) |
| `get` of `WorldTransform` | Where an entity is in the world |
| `load_scene { scene }` | Action: play another scene instead, from its start (owner, 2026-12-25: "I want a load scene node", for okami-demos' menu made of behaviours). A content path, or a variable holding one, so entities can share a graph and each name its own. This scene goes on until that one has loaded; then every entity goes and it's made (the sim's `ChangeScene`). In the editor's Play it's only logged |
| `on_collision` | Event: the entity began to touch another, `other`, once each time they meet: a moving body (`KinematicBody`) its `Collider`, or what moves into it if it's a **trigger** (`trigger = true`). Both hear it, a step after the move ([collision](collision.md) §13) |
| `set_camera { camera? }` | Action: show the game through this entity's `Camera` from now on, instead of the scene's own (owner, 2027-01-01, for cutscenes): an animated one is followed. Without `camera`, the scene's own again. What has no `Camera` changes nothing, with a warning. On this program's screen only, when several play. It puts `okami_visual::Presented` on the camera, one per scene, which wins over the `View` of the player's own eyes |
| `view_ray { x, y }` | Pure: the ray from the scene's camera through a place in the window (0 to 1, from its top left), as `mouse_ray` for the mouse. In a 2D scene its `origin` is what's seen there: to keep something in a corner |
| `on_text` | Event: text typed, as the keyboard's layout makes it; output `text`, all of the step's together. Backspace and Enter are `on_key`'s |
| `text { text }`, `join_text { a, b }`, `drop_last { text }`, `text_length { text }` | Pure: these words (a text in a data pin otherwise names a node); two texts or numbers as one; a text without its last character; how long it is |
| `host_game`, `join_game { address }`, `leave_game` | Action: play with others, or alone again (the `network` module: okami-net.md). Alone, the sim steps once per frame; with others, by the tick |
| `multiplayer` | Pure: how that goes: `available` (not in a browser), `on`, `hosting`, `joined` (in the host's game), `address`, `players`, `limit` (how many can play), `problem` (empty: none) |
| `in_state { machine, state }` | Pure: whether the scene's [state machine](state-machines.md) is in a state, or on its way to it (as the step began) |

**What a behaviour remembers can be a state machine** (owner, 2026-12-11:
"get rid of the waiting variable in controller and a state machine
instead"): `fire` moves it on, `in_state` asks it, and its states'
animations show it. One thing says where it is, rather than a variable and
a machine kept in step. A scene asking about a machine or a state it hasn't
doesn't load.

A node with several outputs is read by name (`"ray.point"`). A variable
holds an entity like any value: `set_var { var = "controller", value =
"asked.from" }`, not listed under `[variables]` (it starts as none).

**A game's own blocks** are an `OpInfo` (name, pins, doc) and a Rust
function, given to the sim where the game adds its blocks:

```rust
static FACE_AT: OpInfo = OpInfo::pure("face_at", &[data("point"), data("normal")], &["face"], "...");
game.behaviour_value(&FACE_AT, |cx, args| vec![/* face */])?;
static SHOW: OpInfo = OpInfo::action("show", &[maybe("path")], "...");
game.behaviour_action(&SHOW, |cx, args, writes| writes.set(cx.me(), Shown { /* ... */ }))?;
static ROLL: OpInfo = OpInfo::timeline("roll_timeline", &[data("in"), data("path")], "...");
game.behaviour_timeline(&ROLL, |cx, args| Some(NewTimeline::new(entity, within, poses).set(time, component)))?;
```

A value block only reads (the start-of-step world, through `BlockContext`),
so waves stay parallel and a step deterministic; one node runs once per
run, however many pins read it. An action block gives entities components
(the game's own Rust types), with the other effects after the last wave:
how a graph tells the game's blocks something that lasts, such as what to
draw every step until told otherwise. A timeline block describes one, made
with the other effects after the last wave. `raycast` is
such a block too: the interpreter knows neither colliders nor timelines.

A scene naming a block nobody registered doesn't load in the game. Reading
the graph alone (`Graph::read_open`: the content build, the Behaviours tab)
lets it by, as it does components: only the program knows what it has.

**Timelines: `then` is when it's over** (owner, 2026-12-11: "could we just
have the roll_timeline block call its then after the timeline finishes
instead of having a signal?"). `NewTimeline::new(entity, within, poses)` is
made as an entity under `within` with an `Animator` of its own, moving
`entity` through `poses` (in the world; kept in its parent's space), and a
`TimelineEnd`. It plays from the next step; the step after it ends it's
despawned, and the run goes on from the node's `then`:

- **The event's outputs are as they were** (`asked.from`, `asked.value`):
  no variables to keep them in. Everything else (variables, transforms,
  other blocks) is read as it is by then.
- **A wire may lead back through such a node**: roll, look, roll again.
  A loop that takes no time is still refused.
- Nothing else of the behaviour waits: it goes on hearing signals (a
  state machine or a variable says it's busy), and several runs may wait at once.
- If `within` or the entity goes, or the block makes no timeline (`None`,
  with a warning), what follows never runs.

**A path goes along a wire** (owner, 2026-12-11: "have find_path pass a
path into roll_timeline that then sets up the entire timeline").
`Value::Points`: places in order, made by one block and read by another
(`args.points("path")`); no scene file writes one, and maths on it is none.
So the game's whole way is one timeline, rather than a loop in the graph
making one a roll.

**What happens on the way** is the timeline's too: `.set(time, component)`
gives the entity a component once it gets there, which the game's blocks
read. Two of one type reached in the same step leave the last, so one that
mustn't miss any says all there has been (the game's `Standing` lists every
face landed on so far).

What it gives at 0 is there as soon as it's made, in the same step. A game's block
can call timelines off (`TrackControl::cancel(entity)`): the entity stays as it is
that step, and what waited never runs.

Its last pose is written exactly, not through its rounded keys, so a cube
rolled a thousand times is still square.

**From Rust:** a game's block signals a behaviour with
`#[output] signals: Out<Messages<SignalMail>>`, heard the same step. A block of another
workstream (the window's) mails it: `#[outbox(requests = SIGNALS)] signals: Outbox<SignalMail>`.
Either is for one entity (`SignalMail::to`) or for each with a component (`To::Each`:
players' controllers, `SignalMail::from_controller`, multiplayer.md §4).

## 9. Signals and enums, defined in Rust (2026-12-11)

> The behaviours' block parameters for things like signals should be enums
> and we should be able to define the signals all in Rust.

**The game's signals are an enum's variants:**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, BehaviourEnum)]
pub enum Signal {
    /// To the player: go to a face (its value).
    Move,
    /// A roll's timeline is over.
    RollDone,
}
game.signals::<Signal>();
```

Files write them in `snake_case` (`signal = "roll_done"`). They're all
there are: a scene naming another doesn't load, and the message says the
node and the signals there are (a misspelt one reached nobody, silently).
Rust sends the variant, never a string: `SignalMail::to(player,
Signal::Move, value, from)`.

**A block's pins** can be:

| Pin | In the file | In Rust |
|---|---|---|
| `data("time")` | a value, or where it's wired from | `args.number("time")`, … |
| `signal("signal")` | one of the game's signals | `args.signal("signal")` |
| `choice::<Turn>("turn")` | one of `Turn`'s variants (`Turn: BehaviourEnum`) | `args.choice::<Turn>("turn")` |
| `text("name")` | any name | `args.text("name")` |

The engine's nodes too: `on`/`send`'s `signal`, `on_click`'s `button`,
`get`'s `component` and `field`.

**In VS Code** a name pin is a drop-down wherever what it can be is known,
each word with its variant's doc comment: the above, and what the scene and
project have (tags, entities, a machine's triggers, components and fields).
What the game has comes from the scene editor's helper; until it's up, a
signal is typed.

**A program without the game** (the content build, thumbnails) has declared
no signals, so it lets any by, as it does tags and unknown blocks.

**An enum the game defines for the engine's node** (2026-12-27): `find_path` can't know the enum its `costs` takes, as the game
defines it. Such a pin is `catalogue::game_enum(pin, what)`; the game's enum implements the engine's trait for it (`NavCosts`) and
is given with `Game::nav_costs::<E>()`. Its words are checked as signals are: as the scene loads (`Graph::check_game_enums`), and
in the editor, which lists them (`ready { game_enums }`).
