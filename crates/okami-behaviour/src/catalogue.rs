//! Every node a behaviour can have, described for editors: its pins, what
//! each takes, and a new node's table (docs/design/behaviours.md §3). The
//! reader ([`Graph::read`](crate::Graph::read)) is the authority; a test
//! keeps the two agreeing.

use std::sync::RwLock;

use okami_core::Key;

use crate::{BehaviourEnum, Button, Choice};

/// What a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// Starts a run: no exec input.
    Event,
    /// Runs in an exec wire.
    Action,
    /// Computes a value when asked.
    Pure,
}

/// What an input pin takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinKind {
    /// A value: a constant, a node's output, a variable, `self`, `parent`.
    Data,
    /// A name written in the file (a component, a field, an animation, a
    /// machine, a trigger, a variable, an entity).
    Text,
    /// One of the game's signals ([`declare_signals`](crate::declare_signals)).
    Signal,
    /// One of these words: a Rust enum's variants ([`choice`]).
    Enum(&'static [Choice]),
    /// A word of an enum too, but one the game defines for the engine's node: which, by what it's for
    /// ([`declare_game_enums`](crate::declare_game_enums)).
    GameEnum(&'static str),
}

impl PinKind {
    /// A word written in the file, not a value.
    pub fn is_name(self) -> bool {
        self != Self::Data
    }
}

/// One input pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinInfo {
    pub name: &'static str,
    pub kind: PinKind,
    /// It may be left out (`of`: `self`; `send`'s `value`: none).
    pub optional: bool,
}

/// One node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpInfo {
    pub op: &'static str,
    pub kind: NodeKind,
    /// Its input pins, in the order they're shown.
    pub inputs: &'static [PinInfo],
    /// Its exec outputs (`then`; a branch's `else`).
    pub exec_outputs: &'static [&'static str],
    /// Its data outputs (a pure node's `value`, an event's outputs).
    pub outputs: &'static [&'static str],
    /// An action that takes time: its `then` runs when it's over, in a later
    /// step ([`resume`](crate::resume)). An exec wire may go back through it.
    pub waits: bool,
    /// What it does, for a menu's tip.
    pub doc: &'static str,
    /// Where a menu groups it.
    pub group: &'static str,
}

/// A value input.
pub const fn data(name: &'static str) -> PinInfo {
    PinInfo { name, kind: PinKind::Data, optional: false }
}
/// A value input that may be left out.
pub const fn maybe(name: &'static str) -> PinInfo {
    PinInfo { name, kind: PinKind::Data, optional: true }
}
/// A name written in the file.
pub const fn text(name: &'static str) -> PinInfo {
    PinInfo { name, kind: PinKind::Text, optional: false }
}
/// One of the game's signals.
pub const fn signal(name: &'static str) -> PinInfo {
    PinInfo { name, kind: PinKind::Signal, optional: false }
}
/// One of `T`'s variants, written in the file; a Rust block reads it back
/// as a `T`.
pub const fn choice<T: BehaviourEnum>(name: &'static str) -> PinInfo {
    PinInfo { name, kind: PinKind::Enum(T::CHOICES), optional: false }
}

/// [`choice`], which may be left out: what then, the node says.
pub const fn maybe_choice<T: BehaviourEnum>(name: &'static str) -> PinInfo {
    PinInfo { name, kind: PinKind::Enum(T::CHOICES), optional: true }
}
/// A word of the enum the game defines for `what`. It may be left out: what then, the node says.
pub const fn game_enum(name: &'static str, what: &'static str) -> PinInfo {
    PinInfo { name, kind: PinKind::GameEnum(what), optional: true }
}

/// What `get` reads: the component, its field.
const READ: PinInfo = PinInfo {
    name: "component",
    kind: PinKind::Enum(&[
        Choice { name: "Transform", doc: "Relative to its parent." },
        Choice { name: "WorldTransform", doc: "In the world." },
    ]),
    optional: false,
};
const READ_FIELD: PinInfo = PinInfo {
    name: "field",
    kind: PinKind::Enum(&[
        Choice { name: "translation", doc: "Where it is." },
        Choice { name: "rotation_degrees", doc: "How it's turned: degrees about x, y, z." },
        Choice { name: "scale", doc: "Its size." },
    ]),
    optional: false,
};

const AB: &[PinInfo] = &[data("a"), data("b")];
const X: &[PinInfo] = &[data("x")];
const VALUE: &[&str] = &["value"];
const THEN: &[&str] = &["then"];

const fn pure(op: &'static str, inputs: &'static [PinInfo], group: &'static str, doc: &'static str) -> OpInfo {
    OpInfo { op, kind: NodeKind::Pure, inputs, exec_outputs: &[], outputs: VALUE, waits: false, doc, group }
}
const fn action(op: &'static str, inputs: &'static [PinInfo], doc: &'static str) -> OpInfo {
    OpInfo { op, kind: NodeKind::Action, inputs, exec_outputs: THEN, outputs: &[], waits: false, doc, group: "Actions" }
}

/// Every node, grouped as a menu shows them.
pub const OPS: &[OpInfo] = &[
    OpInfo { op: "on_tick", kind: NodeKind::Event, inputs: &[], exec_outputs: THEN, outputs: &["dt", "time", "step"], waits: false, doc: "Every step: its length, the scene's time (seconds), its number.", group: "Events" },
    OpInfo { op: "on_start", kind: NodeKind::Event, inputs: &[], exec_outputs: THEN, outputs: &[], waits: false, doc: "Once, the first step the entity has its behaviour.", group: "Events" },
    OpInfo { op: "on", kind: NodeKind::Event, inputs: &[signal("signal")], exec_outputs: THEN, outputs: &["value", "from"], waits: false, doc: "A signal another behaviour sent: its value, who sent it.", group: "Events" },
    OpInfo { op: "on_click", kind: NodeKind::Event, inputs: &[choice::<Button>("button")], exec_outputs: THEN, outputs: &["origin", "direction"], waits: false, doc: "The mouse (left, middle or right button) clicked: the ray from the scene's camera through it.", group: "Events" },
    OpInfo { op: "on_mouse_move", kind: NodeKind::Event, inputs: &[], exec_outputs: THEN, outputs: &["origin", "direction"], waits: false, doc: "What the mouse points at may have changed (it moved, or the camera did): the ray from the scene's camera through it. None once it leaves the window, so a raycast misses.", group: "Events" },
    OpInfo { op: "on_key", kind: NodeKind::Event, inputs: &[choice::<Key>("key")], exec_outputs: THEN, outputs: &[], waits: false, doc: "A key pressed (once, however long it's held), by its place on a US keyboard: KeyA is the key left of S's place, whatever the layout prints on it.", group: "Events" },
    OpInfo { op: "on_text", kind: NodeKind::Event, inputs: &[], exec_outputs: THEN, outputs: &["text"], waits: false, doc: "Text typed: what the keys print, whatever the keyboard's layout, a held key's repeats too. Not keys that print nothing (Backspace, Enter): on_key has those.", group: "Events" },
    OpInfo { op: "on_collision", kind: NodeKind::Event, inputs: &[], exec_outputs: THEN, outputs: &["other"], waits: false, doc: "It began to touch another entity, once each time: a moving body (KinematicBody) met this entity's Collider, or this body met another's; on a trigger (a Collider with `trigger = true`), something moved into it. `other`: who.", group: "Events" },
    action("set", &[maybe("of"), text("component"), text("field"), data("value")], "Set a component's field (of `of`, itself if not given), at the end of the step."),
    action("set_var", &[text("var"), data("value")], "Set one of the behaviour's variables, at the end of the step."),
    action("play", &[text("animation")], "Play one of the scene's animations."),
    action("stop", &[text("animation")], "Stop one of the scene's animations where it is."),
    action("fire", &[text("machine"), text("trigger")], "Fire a trigger in one of the scene's state machines."),
    action("send", &[signal("signal"), data("to"), maybe("value")], "Send a signal to an entity (or `children`): it runs next wave."),
    action("load_scene", &[data("scene")], "Play another scene instead, from its start: its content path (scenes/menu.scene.toml), or a variable holding one. This one goes on until that one has loaded."),
    action("set_camera", &[maybe("camera")], "Show the game through this entity's Camera from now on, instead of the scene's own (a cutscene's: an animated one is followed). Without one, through the scene's own again. On this program's screen only, when several play."),
    action("host_game", &[], "Let others join this game over the network, and play as player 1. Leaves a game that was joined. The game's steps are timed by the clock from then on, as a client's are."),
    action("join_game", &[data("address")], "Join the game hosted at an address (192.168.0.5, or with a port, 192.168.0.5:7777), asking until it answers. Stops hosting. The host's scene is played from then on."),
    action("leave_game", &[], "Play alone: stop hosting, or leave the game that was joined. The game steps once a frame again, which has the least lag."),
    OpInfo { op: "branch", kind: NodeKind::Action, inputs: &[data("if")], exec_outputs: &["then", "else"], outputs: &[], waits: false, doc: "`then` if true, `else` otherwise.", group: "Flow" },
    OpInfo { op: "sequence", kind: NodeKind::Action, inputs: &[], exec_outputs: THEN, outputs: &[], waits: false, doc: "Runs what it's wired to, in order.", group: "Flow" },
    pure("add", AB, "Maths", "a + b (a number with a vector: each part)."),
    pure("sub", AB, "Maths", "a − b."),
    pure("mul", AB, "Maths", "a × b."),
    pure("div", AB, "Maths", "a ÷ b."),
    pure("min", AB, "Maths", "The smaller."),
    pure("max", AB, "Maths", "The larger."),
    pure("mod", AB, "Maths", "a modulo b (never negative)."),
    pure("neg", X, "Maths", "−x."),
    pure("abs", X, "Maths", "|x|."),
    pure("sin", X, "Maths", "sin x (radians)."),
    pure("cos", X, "Maths", "cos x (radians)."),
    pure("floor", X, "Maths", "x rounded down."),
    pure("fract", X, "Maths", "x − floor x."),
    pure("lt", AB, "Logic", "a < b."),
    pure("le", AB, "Logic", "a ≤ b."),
    pure("gt", AB, "Logic", "a > b."),
    pure("ge", AB, "Logic", "a ≥ b."),
    pure("equals", AB, "Logic", "a equals b (numbers, vectors, entities, bools)."),
    pure("ne", AB, "Logic", "a differs from b."),
    pure("and", AB, "Logic", "Both true."),
    pure("or", AB, "Logic", "Either true."),
    pure("not", X, "Logic", "Not x."),
    pure("select", &[data("if"), data("a"), data("b")], "Logic", "a if true, b otherwise."),
    pure("vec3", &[data("x"), data("y"), data("z")], "Vectors", "A vector of three numbers."),
    pure("vec4", &[data("x"), data("y"), data("z"), data("w")], "Vectors", "A vector of four numbers (a colour)."),
    pure("x", &[data("of")], "Vectors", "A vector's x."),
    pure("y", &[data("of")], "Vectors", "A vector's y."),
    pure("z", &[data("of")], "Vectors", "A vector's z."),
    pure("w", &[data("of")], "Vectors", "A vector's w."),
    pure("get", &[maybe("of"), READ, READ_FIELD], "Entities", "A Transform's translation, rotation_degrees or scale (or a WorldTransform's: in the world)."),
    pure("parent", &[maybe("of")], "Entities", "An entity's parent."),
    pure("entity", &[text("name")], "Entities", "The entity of this scene with that name."),
    pure("child", &[maybe("of"), text("tag")], "Entities", "The child of an entity with that tag (the first, if several)."),
    pure("in_state", &[text("machine"), text("state")], "Logic", "Whether one of the scene's state machines is in a state, or on its way to it."),
    OpInfo { op: "mouse_ray", kind: NodeKind::Pure, inputs: &[], exec_outputs: &[], outputs: &["origin", "direction"], waits: false, doc: "What the mouse points at now, whatever the event: the ray from the scene's camera through it, as on_mouse_move's. None while it's outside the window, so a raycast misses.", group: "Entities" },
    OpInfo { op: "view_ray", kind: NodeKind::Pure, inputs: &[data("x"), data("y")], exec_outputs: &[], outputs: &["origin", "direction"], waits: false, doc: "The ray from the scene's camera through a place in the window: x and y from 0 to 1, from its top left. In a 2D scene its origin is what's seen there, so something can be kept in a corner whatever the window's shape.", group: "Entities" },
    OpInfo { op: "own_player", kind: NodeKind::Pure, inputs: &[], exec_outputs: &[], outputs: &["player"], waits: false, doc: "This scene's player that's played here (PlayedBy): among several playing together, the one this program's keys and mouse are for. None: it's only watching. For entities that aren't shared: it's another in each program.", group: "Entities" },
    OpInfo { op: "raycast", kind: NodeKind::Pure, inputs: &[data("origin"), data("direction")], exec_outputs: &[], outputs: &["hit", "point", "normal", "entity", "distance"], waits: false, doc: "The first Collider a ray meets: whether one, where, its face's normal, whose, how far.", group: "Entities" },
    OpInfo { op: "find_path", kind: NodeKind::Pure, inputs: &[data("graph"), data("from"), data("to"), maybe("mover"), game_enum("costs", "costs"), maybe_choice::<crate::NavAlgorithm>("algorithm")], exec_outputs: &[], outputs: &["found", "path", "cost"], waits: false, doc: "The cheapest way through an entity's NavGraph, from the node nearest a place to the node nearest another: whether there is one, its nodes' places (both ends too), what it costs (0: already there). `costs`, one of the rules in the game's enum, says what each edge costs `mover` (this entity, if left out), infinity if it can't go there; without one, the edges' own costs. `algorithm`: `a_star` if left out; `dijkstra` for `costs` lower than the edges' own.", group: "Entities" },
    pure("text", &[text("text")], "Text", "These words."),
    pure("join_text", AB, "Text", "a, then b: texts, or numbers as they're written (2, 0.5)."),
    pure("drop_last", &[data("text")], "Text", "A text without its last character."),
    pure("text_length", &[data("text")], "Text", "How many characters a text has."),
    OpInfo { op: "multiplayer", kind: NodeKind::Pure, inputs: &[], exec_outputs: &[], outputs: &["available", "on", "hosting", "joined", "address", "players", "problem", "limit"], waits: false, doc: "Whether others can play along: whether this program can at all (a web page can't), whether it hosts or has asked to join (on), whether it hosts, whether it's in another's game; the address others join it at, or the host's; how many play; what's wrong, in words (empty: nothing).", group: "Multiplayer" },
    pure("get_var", &[text("var")], "Variables", "One of the behaviour's variables (set_var sets one)."),
];

/// The engine's blocks: described here, done by the sim (`okami_sim`'s
/// `blocks`), not by the interpreter.
const ENGINE_BLOCKS: &[&str] = &[
    "mouse_ray", "view_ray", "own_player", "raycast", "find_path", "load_scene", "set_camera", "text", "join_text", "drop_last", "text_length", "multiplayer", "host_game", "join_game",
    "leave_game",
];

/// A game's own blocks, as registered.
static GAME: RwLock<Vec<&'static OpInfo>> = RwLock::new(Vec::new());

fn game() -> Vec<&'static OpInfo> {
    GAME.read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Add a game's own block, for graphs to use by its `op`: before a scene
/// using it loads. One registered already is replaced. An error if it's the
/// engine's name, or isn't a pure block or an action (made by
/// [`OpInfo::pure`], [`OpInfo::action`]).
pub fn register(info: &'static OpInfo) -> Result<(), String> {
    let op = info.op;
    if OPS.iter().any(|o| o.op == op) || op == "eq" {
        return Err(format!("behaviour block `{op}`: the engine has a node called that"));
    }
    let fits = match info.kind {
        NodeKind::Pure => info.exec_outputs.is_empty() && !info.outputs.is_empty(),
        NodeKind::Action => info.exec_outputs == THEN && info.outputs.is_empty(),
        NodeKind::Event => false,
    };
    if !fits {
        return Err(format!("behaviour block `{op}`: a pure block has outputs; an action, `then`"));
    }
    let mut game = GAME.write().unwrap_or_else(|p| p.into_inner());
    game.retain(|o| o.op != op);
    game.push(info);
    Ok(())
}

/// Every node: the engine's, then the game's.
pub fn all() -> Vec<&'static OpInfo> {
    OPS.iter().chain(game()).collect()
}

/// The game's own blocks.
pub fn registered() -> Vec<&'static OpInfo> {
    game()
}

/// The block `op` is, if it's one the interpreter leaves to the program.
pub fn block(op: &str) -> Option<&'static OpInfo> {
    if ENGINE_BLOCKS.contains(&op) {
        return self::op(op);
    }
    GAME.read().unwrap_or_else(|p| p.into_inner()).iter().copied().find(|o| o.op == op)
}

/// The node `op` does, if any: the engine's, or the game's.
pub fn op(op: &str) -> Option<&'static OpInfo> {
    // Old names, still read.
    let op = match op {
        "eq" => "equals",
        op => op,
    };
    let game = || GAME.read().unwrap_or_else(|p| p.into_inner()).iter().copied().find(|o| o.op == op);
    OPS.iter().find(|o| o.op == op).or_else(game)
}

impl OpInfo {
    /// A game's block computing `outputs` of its inputs.
    pub const fn pure(op: &'static str, inputs: &'static [PinInfo], outputs: &'static [&'static str], doc: &'static str) -> Self {
        Self { op, kind: NodeKind::Pure, inputs, exec_outputs: &[], outputs, waits: false, doc, group: "Game" }
    }

    /// A game's block doing something, in an exec wire.
    pub const fn action(op: &'static str, inputs: &'static [PinInfo], doc: &'static str) -> Self {
        Self { op, kind: NodeKind::Action, inputs, exec_outputs: THEN, outputs: &[], waits: false, doc, group: "Game" }
    }

    /// A game's block making a timeline: an action whose `then` runs once
    /// the timeline is over ([`waits`](Self::waits)).
    pub const fn timeline(op: &'static str, inputs: &'static [PinInfo], doc: &'static str) -> Self {
        Self { waits: true, ..Self::action(op, inputs, doc) }
    }

    /// What an editor calls it: maths and comparisons as they're written,
    /// by their pins' names (`a > b`); the rest by their `op`, which is
    /// what the file says for all of them.
    pub fn label(&self) -> &'static str {
        match self.op {
            "add" => "a + b",
            "sub" => "a − b",
            "mul" => "a × b",
            "div" => "a ÷ b",
            "min" => "min(a, b)",
            "max" => "max(a, b)",
            "mod" => "a mod b",
            "neg" => "−x",
            "abs" => "|x|",
            "sin" => "sin(x)",
            "cos" => "cos(x)",
            "floor" => "floor(x)",
            "fract" => "fract(x)",
            "lt" => "a < b",
            "le" => "a ≤ b",
            "gt" => "a > b",
            "ge" => "a ≥ b",
            "equals" => "a = b",
            "ne" => "a ≠ b",
            "and" => "a and b",
            "or" => "a or b",
            "not" => "not x",
            op => op,
        }
    }

    /// Whether a wire names which of its outputs it takes (`tick.time`,
    /// `ray.point`), rather than the node alone (its only one).
    pub fn named_outputs(&self) -> bool {
        self.kind == NodeKind::Event || self.outputs.len() > 1
    }

    /// A new node's table: its op and each pin it needs, with a value that
    /// reads (`0`, `true` for a branch, a name to change).
    pub fn new_table(&self) -> toml::Table {
        let mut table = toml::Table::new();
        table.insert("op".into(), toml::Value::String(self.op.into()));
        for pin in self.inputs.iter().filter(|p| !p.optional) {
            let value = match (pin.kind, self.op, pin.name) {
                (PinKind::Enum(_), "on_key", _) => Key::Space.name().into(),
                (PinKind::Enum(choices), _, name) => choices.first().map_or(name, |c| c.name).into(),
                (PinKind::Text, "set", "component") => "Transform".into(),
                (PinKind::Text, "set", "field") => "translation".into(),
                (PinKind::Text | PinKind::Signal | PinKind::GameEnum(_), _, name) => toml::Value::String(name.into()),
                (PinKind::Data, "send", "to") => "self".into(),
                (PinKind::Data, "load_scene", _) => "scenes/main.scene.toml".into(),
                (PinKind::Data, "branch" | "select", "if") => toml::Value::Boolean(true),
                (PinKind::Data, _, _) => toml::Value::Integer(0),
            };
            table.insert(pin.name.into(), value);
        }
        table
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Graph;

    #[test]
    fn every_op_reads_and_takes_only_its_pins() {
        for info in OPS {
            // A new node reads (a `set_var` needs its variable).
            let mut nodes = toml::Table::new();
            nodes.insert("n".into(), toml::Value::Table(info.new_table()));
            let mut table = toml::Table::new();
            table.insert("nodes".into(), toml::Value::Table(nodes.clone()));
            let mut variables = toml::Table::new();
            variables.insert("var".into(), toml::Value::Integer(0));
            table.insert("variables".into(), toml::Value::Table(variables));
            Graph::read(&table).unwrap_or_else(|err| panic!("{}: {err}", info.op));
            // Every input it lists is a pin the reader takes (given one).
            for pin in info.inputs {
                let mut node = info.new_table();
                node.entry(pin.name).or_insert(match pin.kind {
                    kind if kind.is_name() => "x".into(),
                    _ => toml::Value::Integer(1),
                });
                if info.op == "set" && pin.name == "of" {
                    node.insert("of".into(), "self".into());
                }
                let mut nodes = toml::Table::new();
                nodes.insert("n".into(), toml::Value::Table(node));
                table.insert("nodes".into(), toml::Value::Table(nodes));
                if let Err(err) = Graph::read(&table) {
                    assert!(!err.contains("no pin"), "{} `{}`: {err}", info.op, pin.name);
                }
            }
            // And the outputs it lists, where there are several to name, are the reader's.
            for out in info.outputs.iter().filter(|_| info.named_outputs()) {
                let mut nodes = toml::Table::new();
                nodes.insert("n".into(), toml::Value::Table(info.new_table()));
                let use_it: toml::Table = format!("op = \"add\"\na = \"n.{out}\"\nb = 1").parse().unwrap();
                nodes.insert("u".into(), toml::Value::Table(use_it));
                table.insert("nodes".into(), toml::Value::Table(nodes));
                Graph::read(&table).unwrap_or_else(|err| panic!("{}.{out}: {err}", info.op));
            }
        }
    }
}
