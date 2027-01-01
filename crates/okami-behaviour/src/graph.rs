//! A behaviour as the scene file writes it, read and checked into a
//! [`Graph`] (docs/design/behaviours.md §1, §3).

use std::sync::Arc;

use okami_core::Key;

use crate::{
    BehaviourEnum,
    catalogue::{self, NodeKind, PinKind},
    value::{BinOp, UnOp, Value},
};

/// The `Transform` fields `get` reads and `set` writes (step 1).
pub const TRANSFORM_FIELDS: [&str; 3] = ["translation", "rotation_degrees", "scale"];

/// Names a node or variable can't have: they mean something in a pin.
pub const RESERVED: [&str; 3] = ["self", "parent", "children"];

/// One behaviour (`[behaviours.<name>]`), checked: its nodes, wired.
#[derive(Debug, Clone, PartialEq)]
pub struct Graph {
    pub(crate) nodes: Vec<Node>,
    /// Each node's name: the file's, or `owner.pin` for one written inline.
    pub(crate) names: Vec<String>,
    /// Each variable's name and starting value.
    pub(crate) variables: Vec<(String, Value<()>)>,
    /// The event nodes, in name order.
    pub(crate) events: Vec<usize>,
    /// Every signal pin: its node's name, the signal.
    signals: Vec<(String, Arc<str>)>,
    /// The words its pins have of the game's enums, each with its node and what it's for.
    game_enums: Vec<(String, &'static str, Arc<str>)>,
    /// Nodes nobody here knows how to do ([`Graph::unknown`]).
    unknown: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Node {
    pub kind: Kind,
    /// The actions run next, in order (`then`).
    pub then: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Kind {
    Event(Event),
    Pure(Pure),
    Set { of: Expr, component: Arc<str>, field: Arc<str>, value: Expr },
    SetVar { var: usize, value: Expr },
    Play { animation: Arc<str>, stop: bool },
    Fire { machine: Arc<str>, trigger: Arc<str> },
    Send { signal: Arc<str>, to: Target, value: Option<Expr> },
    /// An action block's: what it does is the program's ([`catalogue::block`]).
    Block { op: &'static str, args: Vec<ArgExpr>, waits: bool },
    /// `then` if true, these otherwise (`else`).
    Branch { cond: Expr, otherwise: Vec<usize> },
    Sequence,
}

/// An input of a block ([`catalogue::OpInfo`]'s `inputs`, in their order).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ArgExpr {
    Text(Arc<str>),
    /// `None`: left out.
    Data(Option<Expr>),
}

/// A mouse button, as `on_click` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, BehaviourEnum, serde::Serialize, serde::Deserialize)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// How `find_path` searches. Both find the cheapest way by the edges' own costs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, BehaviourEnum)]
pub enum NavAlgorithm {
    /// Towards the end first, so it looks at fewer places. If `costs` says less than the edges' own costs, the way it finds may not be the cheapest.
    #[default]
    AStar,
    /// The cheapest to reach first, in every direction: the cheapest way, whatever `costs` says.
    Dijkstra,
}

/// What starts a run.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Tick,
    Start,
    Signal(Arc<str>),
    Click(Button),
    MouseMove,
    /// A key going down (not its repeats, held).
    Key(Key),
    /// Text typed.
    Text,
    /// It began to touch another entity (a trigger: what's moved into it).
    Collision,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Target {
    Children,
    Entity(Expr),
}

/// Where a data pin's value comes from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Expr {
    Const(Value<()>),
    Me,
    Var(usize),
    /// An event node's output.
    Pin(usize, EventPin),
    /// A pure node's value.
    Pure(usize),
    /// One of a pure block's outputs.
    Output(usize, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventPin {
    Dt,
    Time,
    Step,
    Value,
    From,
    Origin,
    Direction,
    Text,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Pure {
    Binary(BinOp, Expr, Expr),
    Unary(UnOp, Expr),
    Select(Expr, Expr, Expr),
    Vec3([Expr; 3]),
    Vec4([Expr; 4]),
    /// Component `0..4` of a vector.
    Part(usize, Expr),
    /// A field of an entity's `Transform` (`world`: its `WorldTransform`).
    Get { of: Expr, world: bool, field: TransformField },
    Parent(Expr),
    Named(Arc<str>),
    /// The entity under `of` at a path of names (`a/b`).
    Child { of: Expr, tag: Arc<str> },
    /// A pure block ([`catalogue::block`]).
    Block { op: &'static str, args: Vec<ArgExpr> },
    /// One of the behaviour's variables (a `get_var` node).
    Var(usize),
    /// Whether the scene's machine is in a state.
    InState { machine: Arc<str>, state: Arc<str> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransformField {
    Translation,
    RotationDegrees,
    Scale,
}

impl TransformField {
    fn by_name(field: &str) -> Option<Self> {
        Some(match field {
            "translation" => Self::Translation,
            "rotation_degrees" => Self::RotationDegrees,
            "scale" => Self::Scale,
            _ => return None,
        })
    }
}

impl Graph {
    /// A behaviour from its table in the scene file (`[behaviours.<name>]`:
    /// `nodes`, `variables`; anything else, like a comment table, is left
    /// for the editor). An error says which node and pin.
    pub fn read(table: &toml::Table) -> Result<Graph, String> {
        let graph = Self::read_open(table)?;
        match graph.unknown.first() {
            Some((node, op)) => Err(format!("node `{node}`: no node does `{op}`")),
            None => Ok(graph),
        }
    }

    /// [`read`](Self::read), but nodes whose `op` nobody knows are listed
    /// ([`unknown`](Self::unknown)) and do nothing, rather than an error: a
    /// scene is also read by programs without the game's own blocks (the
    /// content builder).
    pub fn read_open(table: &toml::Table) -> Result<Graph, String> {
        if let Some((key, _)) = table.iter().find(|(k, v)| !matches!(k.as_str(), "nodes" | "variables") && !v.is_table()) {
            return Err(format!("`{key}`: a behaviour has [nodes] and [variables] tables"));
        }
        let empty = toml::Table::new();
        let section = |key: &str| match table.get(key) {
            None => Ok(&empty),
            Some(toml::Value::Table(t)) => Ok(t),
            Some(_) => Err(format!("`{key}` is a table")),
        };
        let (nodes, variables) = (section("nodes")?, section("variables")?);

        let mut reader = Reader { graph: Graph { nodes: Vec::new(), names: Vec::new(), variables: Vec::new(), events: Vec::new(), signals: Vec::new(), game_enums: Vec::new(), unknown: Vec::new() }, tables: Vec::new() };
        for (name, value) in variables {
            check_name(name, "variable")?;
            let value = Value::from_toml(value)
                .ok_or_else(|| format!("variable `{name}`: a number, true/false, 3 or 4 numbers, or text"))?;
            reader.graph.variables.push((name.clone(), value));
        }
        // Every node gets its index first, so a pin may name a node written later.
        for (name, value) in nodes {
            check_name(name, "node")?;
            if reader.variable(name).is_some() {
                return Err(format!("node `{name}`: a variable has that name"));
            }
            let toml::Value::Table(table) = value else { return Err(format!("node `{name}`: write it as {{ op = ... }}")) };
            reader.graph.names.push(name.clone());
            reader.graph.nodes.push(Node { kind: Kind::Sequence, then: Vec::new() });
            reader.tables.push(table.clone());
        }
        for i in 0..reader.tables.len() {
            reader.node(i)?;
        }
        reader.graph.events = (0..reader.graph.nodes.len()).filter(|&i| matches!(reader.graph.nodes[i].kind, Kind::Event(_))).collect();
        let graph = reader.graph;
        graph.check_loops()?;
        Ok(graph)
    }

    /// Exec wires and data wires never loop, so every run ends. But for exec
    /// wires through a block that takes time (or one nobody here knows, which
    /// may): a run ends there, and what follows is a run of its own.
    fn check_loops(&self) -> Result<(), String> {
        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            New,
            Open,
            Done,
        }
        fn visit(graph: &Graph, i: usize, marks: &mut [Mark], data: bool) -> Result<(), String> {
            match marks[i] {
                Mark::Done => return Ok(()),
                Mark::Open => {
                    let wire = if data { "its value depends on itself" } else { "its `then` comes back to it" };
                    return Err(format!("node `{}`: {wire}", graph.names[i]));
                }
                Mark::New => {}
            }
            marks[i] = Mark::Open;
            let next: Vec<usize> = if data { graph.nodes[i].inputs().into_iter().collect() } else { graph.nodes[i].next().filter(|_| !graph.pauses(i)).collect() };
            for n in next {
                visit(graph, n, marks, data)?;
            }
            marks[i] = Mark::Done;
            Ok(())
        }
        for data in [false, true] {
            let mut marks = vec![Mark::New; self.nodes.len()];
            for i in 0..self.nodes.len() {
                visit(self, i, &mut marks, data)?;
            }
        }
        Ok(())
    }

    /// Whether a run may end at node `i`, to go on later.
    fn pauses(&self, i: usize) -> bool {
        self.nodes[i].waits() || self.unknown.iter().any(|(name, _)| *name == self.names[i])
    }

    /// The signals it handles (its `on` nodes), each once, in name order.
    pub fn inputs(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for &i in &self.events {
            if let Kind::Event(Event::Signal(s)) = &self.nodes[i].kind
                && !out.contains(&&**s)
            {
                out.push(s);
            }
        }
        out
    }

    /// The signals it sends (its `send` nodes), each once.
    pub fn outputs(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for node in &self.nodes {
            if let Kind::Send { signal, .. } = &node.kind
                && !out.contains(&&**signal)
            {
                out.push(signal);
            }
        }
        out
    }

    /// Whether it has an event node for `event`.
    pub fn handles(&self, event: &Event) -> bool {
        self.events.iter().any(|&i| matches!(&self.nodes[i].kind, Kind::Event(e) if e == event))
    }

    /// Its variables' names and starting values, in name order (a variable's
    /// index is its place here).
    pub fn variables(&self) -> &[(String, Value<()>)] {
        &self.variables
    }

    /// The components its `set` nodes write, each once.
    pub fn fields_set(&self) -> Vec<(&str, &str)> {
        let mut out: Vec<(&str, &str)> = Vec::new();
        for node in &self.nodes {
            if let Kind::Set { component, field, .. } = &node.kind
                && !out.contains(&(&**component, &**field))
            {
                out.push((component, field));
            }
        }
        out
    }

    /// The entity names its `entity` nodes look up, each once.
    pub fn names_used(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for node in &self.nodes {
            if let Kind::Pure(Pure::Named(name)) = &node.kind
                && !out.contains(&&**name)
            {
                out.push(name);
            }
        }
        out
    }

    /// The first signal it names that isn't one of `known`, said as an
    /// error: what its `on`, `send` and blocks' signal pins say.
    pub fn check_signals(&self, known: &[&str]) -> Result<(), String> {
        let Some((node, signal)) = self.signals.iter().find(|(_, s)| !known.contains(&&**s)) else { return Ok(()) };
        Err(if known.is_empty() {
            format!("node `{node}`: there's no signal `{signal}`: the game has none yet (an enum given to `Game::signals`)")
        } else {
            format!("node `{node}`: there's no signal `{signal}`: the game's are {}", known.join(", "))
        })
    }

    /// The first word it has of a game's enum that isn't one of `known` (each what it's for, and the word), said as an error.
    pub fn check_game_enums(&self, known: &[(&str, &str)]) -> Result<(), String> {
        let missing = self.game_enums.iter().find(|(_, what, name)| !known.contains(&(*what, name)));
        let Some((node, what, name)) = missing else { return Ok(()) };
        let there: Vec<&str> = known.iter().filter(|(w, _)| w == what).map(|(_, name)| *name).collect();
        let there = if there.is_empty() { "the game has none yet".into() } else { format!("the game's are {}", there.join(", ")) };
        Err(format!("node `{node}`: `{name}` isn't one of the game's for `{what}`: {there}"))
    }

    /// The tags its `child` nodes look for, each once.
    pub fn tags_used(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for node in &self.nodes {
            if let Kind::Pure(Pure::Child { tag, .. }) = &node.kind
                && !out.contains(&&**tag)
            {
                out.push(tag);
            }
        }
        out
    }

    /// Its nodes nobody here knows how to do (a name, its `op`): a game's
    /// own blocks, read outside the game ([`read_open`](Self::read_open)).
    pub fn unknown(&self) -> &[(String, String)] {
        &self.unknown
    }

    /// The blocks it uses (an engine's or a game's: [`catalogue::block`]),
    /// each once.
    pub fn blocks_used(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        for node in &self.nodes {
            if let Kind::Block { op, .. } | Kind::Pure(Pure::Block { op, .. }) = &node.kind
                && !out.contains(op)
            {
                out.push(op);
            }
        }
        out
    }

    /// The animations its `play`/`stop` nodes name, and the machines and
    /// triggers its `fire` nodes do.
    pub fn animations_used(&self) -> (Vec<&str>, Vec<(&str, &str)>) {
        let (mut animations, mut triggers) = (Vec::new(), Vec::new());
        for node in &self.nodes {
            match &node.kind {
                Kind::Play { animation, .. } if !animations.contains(&&**animation) => animations.push(&**animation),
                Kind::Fire { machine, trigger } => triggers.push((&**machine, &**trigger)),
                _ => {}
            }
        }
        (animations, triggers)
    }

    /// The machines its `in_state` nodes ask about, each with the state.
    pub fn states_used(&self) -> Vec<(&str, &str)> {
        let asked = |node| match node {
            &Node { kind: Kind::Pure(Pure::InState { ref machine, ref state }), .. } => Some((&**machine, &**state)),
            _ => None,
        };
        self.nodes.iter().filter_map(asked).collect()
    }
}

impl Node {
    /// Whether it takes time ([`catalogue::OpInfo::waits`]): what follows it
    /// runs once it's over.
    pub(crate) fn waits(&self) -> bool {
        matches!(&self.kind, Kind::Block { waits: true, .. })
    }

    /// The nodes run after it: `then`, and a branch's `else`.
    fn next(&self) -> impl Iterator<Item = usize> + '_ {
        let otherwise = match &self.kind {
            Kind::Branch { otherwise, .. } => otherwise.as_slice(),
            _ => &[],
        };
        self.then.iter().chain(otherwise).copied()
    }

    /// The pure nodes its pins read.
    fn inputs(&self) -> Vec<usize> {
        fn data(args: &[ArgExpr]) -> impl Iterator<Item = &Expr> {
            args.iter().filter_map(|a| if let ArgExpr::Data(Some(e)) = a { Some(e) } else { None })
        }
        let mut exprs: Vec<&Expr> = Vec::new();
        match &self.kind {
            Kind::Event(_) | Kind::Play { .. } | Kind::Fire { .. } | Kind::Sequence => {}
            Kind::Set { of, value, .. } => exprs.extend([of, value]),
            Kind::SetVar { value, .. } => exprs.push(value),
            Kind::Send { to, value, .. } => {
                if let Target::Entity(to) = to {
                    exprs.push(to);
                }
                exprs.extend(value);
            }
            Kind::Branch { cond, .. } => exprs.push(cond),
            Kind::Block { args, .. } => exprs.extend(data(args)),
            Kind::Pure(pure) => match pure {
                Pure::Binary(_, a, b) => exprs.extend([a, b]),
                Pure::Unary(_, x) | Pure::Part(_, x) | Pure::Parent(x) | Pure::Get { of: x, .. } => exprs.push(x),
                Pure::Select(c, a, b) => exprs.extend([c, a, b]),
                Pure::Vec3(xs) => exprs.extend(xs),
                Pure::Vec4(xs) => exprs.extend(xs),
                Pure::Child { of, .. } => exprs.push(of),
                Pure::Block { args, .. } => exprs.extend(data(args)),
                Pure::Named(_) | Pure::Var(_) | Pure::InState { .. } => {}
            },
        }
        exprs.into_iter().filter_map(|e| if let Expr::Pure(i) | Expr::Output(i, _) = e { Some(*i) } else { None }).collect()
    }
}

/// Whether text in a value pin can be a content path
/// (`scenes/menu.scene.toml`), if no node or variable is called that.
pub fn is_path(s: &str) -> bool {
    s.contains('/')
}

fn check_name(name: &str, what: &str) -> Result<(), String> {
    if name.is_empty() || name.contains('.') || RESERVED.contains(&name) {
        return Err(format!("{what} `{name}`: a name has no dots and isn't self, parent or children"));
    }
    Ok(())
}

struct Reader {
    graph: Graph,
    /// The file's table of each named node (inline ones come after).
    tables: Vec<toml::Table>,
}

impl Reader {
    fn variable(&self, name: &str) -> Option<usize> {
        self.graph.variables.iter().position(|(n, _)| n == name)
    }

    /// A variable a `get_var`/`set_var` node names: a node naming one
    /// defines it (owner: a variable block in the graph is the variable);
    /// one `[variables]` doesn't list starts with no value.
    fn named_variable(&mut self, name: &str, at: &str) -> Result<usize, String> {
        if let Some(i) = self.variable(name) {
            return Ok(i);
        }
        check_name(name, "variable").map_err(|e| format!("{at}: {e}"))?;
        if self.node_named(name).is_some() {
            return Err(format!("{at}: `{name}` is a node's name"));
        }
        self.graph.variables.push((name.to_owned(), Value::None));
        Ok(self.graph.variables.len() - 1)
    }

    fn node_named(&self, name: &str) -> Option<usize> {
        self.graph.names.iter().position(|n| n == name)
    }

    /// The named node `i`, read from its table.
    fn node(&mut self, i: usize) -> Result<(), String> {
        let table = self.tables[i].clone();
        let name = self.graph.names[i].clone();
        let (kind, then) = self.kind(&name, &table, false)?;
        self.graph.nodes[i] = Node { kind, then };
        Ok(())
    }

    /// A node's kind and `then`, from its table; `inline`: written inside a
    /// pin, so only a pure node.
    fn kind(&mut self, here: &str, table: &toml::Table, inline: bool) -> Result<(Kind, Vec<usize>), String> {
        let op = match table.get("op") {
            Some(toml::Value::String(op)) => op.clone(),
            _ => return Err(format!("node `{here}`: `op` names what it does")),
        };
        let at = |pin: &str| format!("node `{here}` ({op}) `{pin}`");
        let mut pins = Pins { here: here.to_owned(), op: op.clone(), table, used: vec!["op"] };
        let kind = if let Some(bin) = BinOp::by_name(&op) {
            Kind::Pure(Pure::Binary(bin, self.expr(&mut pins, "a")?, self.expr(&mut pins, "b")?))
        } else if let Some(un) = UnOp::by_name(&op) {
            Kind::Pure(Pure::Unary(un, self.expr(&mut pins, "x")?))
        } else {
            match op.as_str() {
                "select" => Kind::Pure(Pure::Select(self.expr(&mut pins, "if")?, self.expr(&mut pins, "a")?, self.expr(&mut pins, "b")?)),
                "vec3" => Kind::Pure(Pure::Vec3([self.expr(&mut pins, "x")?, self.expr(&mut pins, "y")?, self.expr(&mut pins, "z")?])),
                "vec4" => Kind::Pure(Pure::Vec4([
                    self.expr(&mut pins, "x")?,
                    self.expr(&mut pins, "y")?,
                    self.expr(&mut pins, "z")?,
                    self.expr(&mut pins, "w")?,
                ])),
                "x" | "y" | "z" | "w" => {
                    let part = ["x", "y", "z", "w"].iter().position(|p| *p == op).expect("matched");
                    Kind::Pure(Pure::Part(part, self.expr(&mut pins, "of")?))
                }
                "get" => {
                    let of = self.of(&mut pins)?;
                    let component = pins.text("component")?;
                    let field = pins.text("field")?;
                    let field = match (component.as_str(), TransformField::by_name(&field)) {
                        ("Transform" | "WorldTransform", Some(field)) => field,
                        _ => {
                            return Err(format!(
                                "{}: `get` reads a Transform's (or WorldTransform's) translation, rotation_degrees or scale",
                                at("field")
                            ));
                        }
                    };
                    Kind::Pure(Pure::Get { of, world: component == "WorldTransform", field })
                }
                "parent" => Kind::Pure(Pure::Parent(self.of(&mut pins)?)),
                "entity" => Kind::Pure(Pure::Named(pins.text("name")?.into())),
                "child" => Kind::Pure(Pure::Child { of: self.of(&mut pins)?, tag: pins.text("tag")?.into() }),
                "in_state" => {
                    Kind::Pure(Pure::InState { machine: pins.text("machine")?.into(), state: pins.text("state")?.into() })
                }
                "get_var" => {
                    let var = self.named_variable(&pins.text("var")?, &at("var"))?;
                    Kind::Pure(Pure::Var(var))
                }
                _ if catalogue::block(&op).is_some() => {
                    let info = catalogue::block(&op).expect("matched");
                    if inline && info.kind != NodeKind::Pure {
                        return Err(format!("node `{here}`: `{op}` isn't a pure node (only those can be written inside a pin)"));
                    }
                    if inline && info.outputs.len() > 1 {
                        return Err(format!("node `{here}`: `{op}` has several outputs: write it as a node of its own, and name one"));
                    }
                    let mut args = Vec::with_capacity(info.inputs.len());
                    for pin in info.inputs {
                        args.push(match pin.kind {
                            kind if kind.is_name() && pin.optional && !table.contains_key(pin.name) => ArgExpr::Data(None),
                            PinKind::Text if op == "text" => ArgExpr::Text(pins.words(pin.name)?.into()),
                            PinKind::Text => ArgExpr::Text(pins.text(pin.name)?.into()),
                            PinKind::Signal => ArgExpr::Text(self.signal(&mut pins, pin.name)?),
                            PinKind::GameEnum(what) => {
                                let name: Arc<str> = pins.text(pin.name)?.into();
                                self.graph.game_enums.push((here.to_owned(), what, name.clone()));
                                ArgExpr::Text(name)
                            }
                            PinKind::Enum(choices) => {
                                let word = pins.text(pin.name)?;
                                if !choices.iter().any(|c| c.name == word) {
                                    let names: Vec<&str> = choices.iter().map(|c| c.name).collect();
                                    return Err(format!("{}: `{word}` isn't one of {}", at(pin.name), names.join(", ")));
                                }
                                ArgExpr::Text(word.into())
                            }
                            PinKind::Data if pin.optional => ArgExpr::Data(self.maybe(&mut pins, pin.name)?),
                            PinKind::Data => ArgExpr::Data(Some(self.expr(&mut pins, pin.name)?)),
                        });
                    }
                    match info.kind {
                        NodeKind::Pure => Kind::Pure(Pure::Block { op: info.op, args }),
                        _ => Kind::Block { op: info.op, args, waits: info.waits },
                    }
                }
                _ if catalogue::op(&op).is_none() => {
                    self.graph.unknown.push((here.to_owned(), op.clone()));
                    // Its pins can't be checked; where it leads is still an exec wire.
                    let then = if table.contains_key("then") { self.then(&mut pins, "then")? } else { Vec::new() };
                    return Ok((Kind::Sequence, then));
                }
                _ if inline => return Err(format!("node `{here}`: `{op}` isn't a pure node (only those can be written inside a pin)")),
                "on_tick" => Kind::Event(Event::Tick),
                "on_start" => Kind::Event(Event::Start),
                "on" => Kind::Event(Event::Signal(self.signal(&mut pins, "signal")?)),
                "on_click" => {
                    let button = pins.text("button")?;
                    let button = Button::by_name(&button).ok_or_else(|| format!("{}: left, middle or right", at("button")))?;
                    Kind::Event(Event::Click(button))
                }
                "on_mouse_move" => Kind::Event(Event::MouseMove),
                "on_text" => Kind::Event(Event::Text),
                "on_collision" => Kind::Event(Event::Collision),
                "on_key" => {
                    let name = pins.text("key")?;
                    let key = Key::from_name(&name)
                        .ok_or_else(|| format!("{}: no key is named `{name}` (they're like KeyA, Digit1, ArrowLeft, Space)", at("key")))?;
                    Kind::Event(Event::Key(key))
                }
                "set" => {
                    let of = self.of(&mut pins)?;
                    let component = pins.text("component")?;
                    let field = pins.text("field")?;
                    if component == "Transform" && !TRANSFORM_FIELDS.contains(&field.as_str()) {
                        return Err(format!("{}: a Transform's translation, rotation_degrees or scale", at("field")));
                    }
                    let value = self.expr(&mut pins, "value")?;
                    Kind::Set { of, component: component.into(), field: field.into(), value }
                }
                "set_var" => {
                    let var = self.named_variable(&pins.text("var")?, &at("var"))?;
                    Kind::SetVar { var, value: self.expr(&mut pins, "value")? }
                }
                "play" | "stop" => Kind::Play { animation: pins.text("animation")?.into(), stop: op == "stop" },
                "fire" => Kind::Fire { machine: pins.text("machine")?.into(), trigger: pins.text("trigger")?.into() },
                "send" => {
                    let signal = self.signal(&mut pins, "signal")?;
                    let to = match table.get("to") {
                        Some(toml::Value::String(s)) if s == "children" => {
                            pins.used.push("to");
                            Target::Children
                        }
                        _ => Target::Entity(self.expr(&mut pins, "to")?),
                    };
                    let value = if table.contains_key("value") { Some(self.expr(&mut pins, "value")?) } else { None };
                    Kind::Send { signal, to, value }
                }
                "branch" => {
                    let cond = self.expr(&mut pins, "if")?;
                    let otherwise = self.then(&mut pins, "else")?;
                    Kind::Branch { cond, otherwise }
                }
                "sequence" => Kind::Sequence,
                _ => return Err(format!("node `{here}`: no node does `{op}`")),
            }
        };
        let then = match kind {
            Kind::Pure(_) => Vec::new(),
            _ => self.then(&mut pins, "then")?,
        };
        // `comment`: the author's note on the node, for the editor only.
        if let Some(key) = table.keys().find(|k| !pins.used.contains(&k.as_str()) && *k != "comment") {
            return Err(format!("node `{here}` ({op}): no pin `{key}`"));
        }
        Ok((kind, then))
    }

    /// A signal pin: whether the game has it is checked once the graph is
    /// read ([`Graph::check_signals`]).
    fn signal(&mut self, pins: &mut Pins<'_>, pin: &'static str) -> Result<Arc<str>, String> {
        let signal: Arc<str> = pins.text(pin)?.into();
        self.graph.signals.push((pins.here.clone(), signal.clone()));
        Ok(signal)
    }

    /// `of`: an entity, `self` if not given.
    fn of(&mut self, pins: &mut Pins<'_>) -> Result<Expr, String> {
        if pins.table.contains_key("of") { self.expr(pins, "of") } else { Ok(Expr::Me) }
    }

    /// A pin that may be left out.
    fn maybe(&mut self, pins: &mut Pins<'_>, pin: &'static str) -> Result<Option<Expr>, String> {
        if pins.table.contains_key(pin) { self.expr(pins, pin).map(Some) } else { Ok(None) }
    }

    /// The actions a `then` (or `else`) names: one, or a list.
    fn then(&mut self, pins: &mut Pins<'_>, pin: &'static str) -> Result<Vec<usize>, String> {
        pins.used.push(pin);
        let names: Vec<&str> = match pins.table.get(pin) {
            None => return Ok(Vec::new()),
            Some(toml::Value::String(s)) => vec![s.as_str()],
            Some(toml::Value::Array(list)) => {
                list.iter().map(|v| v.as_str().ok_or_else(|| format!("{}: names of nodes", pins.at(pin)))).collect::<Result<_, _>>()?
            }
            Some(_) => return Err(format!("{}: a node's name, or a list of them", pins.at(pin))),
        };
        names
            .into_iter()
            .map(|name| {
                let i = self.node_named(name).ok_or_else(|| format!("{}: no node is named `{name}`", pins.at(pin)))?;
                // Only actions: a pure node runs when asked for, an event when its signal comes.
                match self.class(i) {
                    Class::Action | Class::Unknown => Ok(i),
                    _ => Err(format!("{}: `{name}` isn't an action", pins.at(pin))),
                }
            })
            .collect()
    }

    /// What node `i` is, from its `op` (it may not have been read yet). A
    /// node written inline is pure; one whose op is unknown fails when read.
    fn class(&self, i: usize) -> Class {
        let Some(table) = self.tables.get(i) else { return Class::Pure };
        let op = table.get("op").and_then(|op| op.as_str()).unwrap_or("");
        if BinOp::by_name(op).is_some() || UnOp::by_name(op).is_some() {
            return Class::Pure;
        }
        match op {
            "select" | "vec3" | "vec4" | "x" | "y" | "z" | "w" | "get" | "parent" | "entity" | "child" | "in_state" | "get_var" => Class::Pure,
            "on_tick" | "on_start" | "on" | "on_click" | "on_mouse_move" | "on_key" | "on_text" | "on_collision" => Class::Event,
            _ => match catalogue::op(op).map(|info| info.kind) {
                Some(NodeKind::Pure) => Class::Pure,
                Some(NodeKind::Event) => Class::Event,
                Some(NodeKind::Action) => Class::Action,
                None => Class::Unknown,
            },
        }
    }

    /// A data pin's source.
    fn expr(&mut self, pins: &mut Pins<'_>, pin: &'static str) -> Result<Expr, String> {
        pins.used.push(pin);
        let at = pins.at(pin);
        let value = pins.table.get(pin).ok_or_else(|| format!("{at}: not given"))?;
        match value {
            toml::Value::String(s) => self.reference(s, &at),
            toml::Value::Table(table) => {
                let name = format!("{}.{pin}", pins.here);
                let index = self.graph.nodes.len();
                self.graph.names.push(name.clone());
                self.graph.nodes.push(Node { kind: Kind::Sequence, then: Vec::new() });
                let (kind, _) = self.kind(&name, table, true)?;
                self.graph.nodes[index].kind = kind;
                Ok(Expr::Pure(index))
            }
            other => Value::from_toml(other).map(Expr::Const).ok_or_else(|| format!("{at}: a number, true/false, 3 or 4 numbers, or a node")),
        }
    }

    /// A pin naming something: `self`, `parent`, a variable, a pure node, or
    /// an event's output (`tick.time`). Else, with a `/` in it, a content
    /// path: text.
    fn reference(&mut self, s: &str, at: &str) -> Result<Expr, String> {
        match s {
            "self" => return Ok(Expr::Me),
            "parent" => {
                let index = self.graph.nodes.len();
                self.graph.names.push(format!("{at}.parent"));
                self.graph.nodes.push(Node { kind: Kind::Pure(Pure::Parent(Expr::Me)), then: Vec::new() });
                return Ok(Expr::Pure(index));
            }
            "children" => return Err(format!("{at}: `children` is many entities: only `send` takes it")),
            _ => {}
        }
        if is_path(s) && self.variable(s).is_none() && self.node_named(s.split_once('.').map_or(s, |(n, _)| n)).is_none() {
            return Ok(Expr::Const(Value::Text(s.into())));
        }
        if let Some((node, pin)) = s.split_once('.') {
            let i = self.node_named(node).ok_or_else(|| format!("{at}: no node is named `{node}`"))?;
            let event = self.tables.get(i).and_then(|t| t.get("op")).and_then(|op| op.as_str()).unwrap_or("");
            if self.class(i) == Class::Unknown {
                return Ok(Expr::Const(Value::None));
            }
            if let Some(info) = catalogue::block(event).filter(|b| b.outputs.len() > 1) {
                let at_pin = info.outputs.iter().position(|o| *o == pin);
                let names = info.outputs.join(", ");
                let out = at_pin.ok_or_else(|| format!("{at}: `{node}` ({event}) has no output `{pin}` (it has: {names})"))?;
                return Ok(Expr::Output(i, out));
            }
            let pins: &[(&str, EventPin)] = match event {
                "on_tick" => &[("dt", EventPin::Dt), ("time", EventPin::Time), ("step", EventPin::Step)],
                "on" => &[("value", EventPin::Value), ("from", EventPin::From)],
                "on_click" | "on_mouse_move" => &[("origin", EventPin::Origin), ("direction", EventPin::Direction)],
                "on_text" => &[("text", EventPin::Text)],
                "on_collision" => &[("other", EventPin::Other)],
                "on_start" | "on_key" => &[],
                _ => return Err(format!("{at}: `{node}` has one output: write `{node}`")),
            };
            let (_, pin) = pins.iter().find(|(n, _)| *n == pin).ok_or_else(|| {
                let names: Vec<&str> = pins.iter().map(|(n, _)| *n).collect();
                format!("{at}: `{node}` ({event}) has no output `{pin}` (it has: {})", if names.is_empty() { "none".into() } else { names.join(", ") })
            })?;
            return Ok(Expr::Pin(i, *pin));
        }
        if let Some(var) = self.variable(s) {
            return Ok(Expr::Var(var));
        }
        let i = self.node_named(s).ok_or_else(|| format!("{at}: no node or variable is named `{s}`"))?;
        let op = self.tables.get(i).and_then(|t| t.get("op")).and_then(|op| op.as_str()).unwrap_or("");
        if let Some(info) = catalogue::block(op).filter(|b| b.outputs.len() > 1) {
            return Err(format!("{at}: name one of `{s}`'s outputs, as `{s}.{}`", info.outputs[0]));
        }
        match self.class(i) {
            Class::Pure => Ok(Expr::Pure(i)),
            Class::Unknown => Ok(Expr::Const(Value::None)),
            Class::Event => Err(format!("{at}: name one of `{s}`'s outputs, as `{s}.<output>`")),
            Class::Action => Err(format!("{at}: `{s}` is an action: it has no value")),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Event,
    Pure,
    Action,
    /// Nobody here knows its `op`.
    Unknown,
}

/// A node's table being read: which keys were pins.
struct Pins<'a> {
    here: String,
    op: String,
    table: &'a toml::Table,
    used: Vec<&'static str>,
}

impl Pins<'_> {
    fn at(&self, pin: &str) -> String {
        format!("node `{}` ({}) `{pin}`", self.here, self.op)
    }

    /// A pin that's a name written in the file (a signal, a component).
    fn text(&mut self, pin: &'static str) -> Result<String, String> {
        self.used.push(pin);
        match self.table.get(pin) {
            Some(toml::Value::String(s)) if !s.is_empty() => Ok(s.clone()),
            _ => Err(format!("{}: a name, in quotes", self.at(pin))),
        }
    }

    /// A pin that's any text, no text too: nothing's named by it.
    fn words(&mut self, pin: &'static str) -> Result<String, String> {
        self.used.push(pin);
        let value = self.table.get(pin).and_then(|v| v.as_str());
        value.map(str::to_owned).ok_or_else(|| format!("{}: a text, in quotes", self.at(pin)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Graph, String> {
        Graph::read(&text.parse::<toml::Table>().unwrap())
    }

    #[test]
    fn reads_nodes_inline_nodes_and_variables() {
        let graph = read(
            r#"
            [variables]
            open = false
            [nodes]
            asked = { op = "on", signal = "open", then = "check" }
            check = { op = "branch", if = { op = "not", x = "open" }, then = ["swing", "mark", "reply"] }
            swing = { op = "fire", machine = "door", trigger = "open" }
            mark = { op = "set_var", var = "open", value = true }
            reply = { op = "send", signal = "opened", to = "asked.from" }
            "#,
        )
        .unwrap();
        assert_eq!(graph.inputs(), ["open"]);
        assert_eq!(graph.outputs(), ["opened"]);
        assert_eq!(graph.variables(), [("open".to_owned(), Value::Bool(false))]);
        assert!(graph.names.iter().any(|n| n == "check.if"), "the inline `not` is a node of its own");
        assert!(graph.handles(&Event::Signal("open".into())));
        assert!(!graph.handles(&Event::Tick));
    }

    /// A variable node is its variable: one `[variables]` doesn't list
    /// starts with no value.
    #[test]
    fn a_variable_node_defines_its_variable() {
        let graph = read("[nodes]\na = { op = \"get_var\", var = \"x\" }\nb = { op = \"on_tick\", then = \"c\" }\nc = { op = \"set_var\", var = \"x\", value = 1 }").unwrap();
        assert_eq!(graph.variables(), [("x".to_owned(), Value::None)]);
    }

    #[test]
    fn a_node_may_have_a_comment() {
        read("[nodes]\na = { op = \"on_tick\", comment = \"every step\" }").unwrap();
    }

    #[test]
    fn mistakes_say_where() {
        let err = |text: &str| read(text).unwrap_err();
        assert!(err("[nodes]\na = { op = \"spin\" }").contains("no node does `spin`"));
        assert!(err("[nodes]\na = { op = \"get_var\", var = \"a\" }").contains("`a` is a node's name"));
        assert!(err("[nodes]\na = { op = \"on_tick\", then = \"b\" }").contains("no node is named `b`"));
        assert!(err("[nodes]\na = { op = \"add\", a = 1, b = 2, c = 3 }").contains("no pin `c`"));
        assert!(err("[nodes]\na = { op = \"add\", a = 1 }").contains("`b`: not given"));
        assert!(err("[nodes]\nt = { op = \"on_tick\" }\na = { op = \"add\", a = \"t.speed\", b = 1 }").contains("no output `speed`"));
        assert!(err("[nodes]\nt = { op = \"on_tick\" }\na = { op = \"add\", a = \"t\", b = 1 }").contains("`t.<output>`"));
        assert!(err("[nodes]\nt = { op = \"on_tick\", then = \"a\" }\na = { op = \"add\", a = 1, b = 1 }").contains("isn't an action"));
        assert!(err("[nodes]\na = { op = \"add\", a = { op = \"play\", animation = \"x\" }, b = 1 }").contains("isn't a pure node"));
        assert!(err("[nodes]\na = { op = \"set\", component = \"Transform\", field = \"colour\", value = 1 }").contains("translation"));
        assert!(err("[nodes]\nself = { op = \"on_tick\" }").contains("isn't self"));
    }

    #[test]
    fn a_raycast_is_read_by_its_outputs() {
        let with = |pin: &str| read(&format!(
            "[nodes]\nc = {{ op = \"on_click\", button = \"left\", then = \"b\" }}\nr = {{ op = \"raycast\", origin = \"c.origin\", direction = \"c.direction\" }}\nb = {{ op = \"branch\", if = \"{pin}\" }}"
        ));
        assert!(with("r.hit").unwrap().handles(&Event::Click(Button::Left)));
        assert!(with("r").unwrap_err().contains("r.hit"));
        assert!(with("r.colour").unwrap_err().contains("no output `colour`"));
        assert!(read("[nodes]\nc = { op = \"on_click\", button = \"top\" }").unwrap_err().contains("left, middle or right"));
        // Wires through a ray's outputs are data wires too.
        let looped = read("[nodes]\nr = { op = \"raycast\", origin = \"r.point\", direction = [0, 1, 0] }").unwrap_err();
        assert!(looped.contains("depends on itself"), "{looped}");
    }

    #[test]
    fn a_games_own_block_is_read_by_its_description() {
        use catalogue::{data, maybe, text};
        static ROUTE: catalogue::OpInfo = catalogue::OpInfo::pure("test_route", &[data("from"), maybe("to")], &["found", "next"], "");
        static DRIVE: catalogue::OpInfo = catalogue::OpInfo::action("test_drive", &[data("to"), text("signal")], "");
        let nodes = r#"[nodes]
            start = { op = "on_start", then = "go" }
            route = { op = "test_route", from = [0, 0, 0] }
            go = { op = "test_drive", to = "route.next", signal = "there", then = "more" }
            more = { op = "sequence" }"#;
        // Outside the game nobody knows them: named, not an error.
        let table: toml::Table = nodes.parse().unwrap();
        let open = Graph::read_open(&table).unwrap();
        let unknown: Vec<&str> = open.unknown().iter().map(|(_, op)| op.as_str()).collect();
        assert_eq!(unknown, ["test_drive", "test_route"]);
        assert!(read(nodes).unwrap_err().contains("no node does `test_drive`"));
        catalogue::register(&ROUTE).unwrap();
        catalogue::register(&DRIVE).unwrap();
        let graph = read(nodes).unwrap();
        assert_eq!(graph.blocks_used(), ["test_drive", "test_route"]);
        assert!(read(&nodes.replace("route.next", "route.way")).unwrap_err().contains("no output `way`"));
        assert!(read(&nodes.replace("signal = ", "sign = ")).unwrap_err().contains("`signal`"));
        static TAKEN: catalogue::OpInfo = catalogue::OpInfo::pure("set", &[], &["value"], "");
        assert!(catalogue::register(&TAKEN).is_err(), "the engine's name");
    }

    #[test]
    fn loops_are_refused() {
        let exec = read("[nodes]\na = { op = \"sequence\", then = \"b\" }\nb = { op = \"sequence\", then = \"a\" }").unwrap_err();
        assert!(exec.contains("comes back"), "{exec}");
        let data = read("[nodes]\na = { op = \"add\", a = \"b\", b = 1 }\nb = { op = \"add\", a = \"a\", b = 1 }").unwrap_err();
        assert!(data.contains("depends on itself"), "{data}");
        // A diamond isn't a loop.
        read("[nodes]\na = { op = \"sequence\", then = [\"b\", \"c\"] }\nb = { op = \"sequence\", then = \"c\" }\nc = { op = \"sequence\" }").unwrap();
    }

    /// A signal nobody has is said with its node and those there are; a word
    /// an enum pin doesn't have, when it's read.
    #[test]
    fn signals_and_enum_words_are_checked() {
        let graph = read("[nodes]\nasked = { op = \"on\", signal = \"mvoe\", then = \"tell\" }\ntell = { op = \"send\", signal = \"arrived\", to = \"asked.from\" }").unwrap();
        let err = graph.check_signals(&["move", "arrived"]).unwrap_err();
        assert_eq!(err, "node `asked`: there's no signal `mvoe`: the game's are move, arrived");
        assert_eq!(graph.check_signals(&["mvoe", "arrived"]), Ok(()));
        assert!(graph.check_signals(&[]).unwrap_err().contains("has none yet"));

        static TURN: catalogue::OpInfo = catalogue::OpInfo::action("test_turn", &[catalogue::choice::<Button>("way"), catalogue::signal("signal")], "");
        catalogue::register(&TURN).unwrap();
        let turn = |way: &str| read(&format!("[nodes]\nt = {{ op = \"test_turn\", way = \"{way}\", signal = \"done\" }}"));
        assert!(turn("up").unwrap_err().contains("`up` isn't one of left, middle, right"));
        assert!(turn("left").unwrap().check_signals(&["open"]).is_err(), "a block's signal pin too");

        let way = |more: &str| read(&format!("[nodes]\nt = {{ op = \"on_tick\", then = \"k\" }}\nk = {{ op = \"set_var\", var = \"v\", value = \"w.cost\" }}\nw = {{ op = \"find_path\", graph = \"self\", from = 0, to = 0{more} }}")).unwrap();
        assert_eq!(way("").check_game_enums(&[]), Ok(()), "left out");
        assert_eq!(way(", algorithm = \"dijkstra\"").check_game_enums(&[]), Ok(()), "the engine's own");
        let open = way(", costs = \"open\"");
        assert_eq!(open.check_game_enums(&[("costs", "open")]), Ok(()));
        let err = open.check_game_enums(&[("other", "open"), ("costs", "dry")]).unwrap_err();
        assert_eq!(err, "node `w`: `open` isn't one of the game's for `costs`: the game's are dry");
    }
}
