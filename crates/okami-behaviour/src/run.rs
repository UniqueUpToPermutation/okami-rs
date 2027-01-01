//! Running a behaviour: one signal reaching one entity (docs/design/behaviours.md §4).

use std::sync::Arc;

use bumpalo::{Bump, collections::Vec as BumpVec};
use glam::{EulerRot, Quat, Vec3};
use okami_core::Key;

use crate::graph::{ArgExpr, Button, Event, EventPin, Expr, Graph, Kind, Pure, Target, TransformField};
use crate::value::Value;

/// At most this many actions in one run (exec wires don't loop, but a
/// graph of many diamonds could still run a lot): the rest are skipped.
pub const MAX_ACTIONS: usize = 10_000;

/// What a behaviour reads: the world as it was when the step began.
pub trait World {
    type Entity: Copy + PartialEq;
    /// An entity's `Transform`: translation, rotation, scale.
    fn transform(&self, entity: Self::Entity) -> Option<(Vec3, Quat, Vec3)>;
    fn parent(&self, entity: Self::Entity) -> Option<Self::Entity>;
    fn children(&self, entity: Self::Entity, each: &mut dyn FnMut(Self::Entity));
    /// The entity of `me`'s scene (instance) called `name`.
    fn named(&self, me: Self::Entity, name: &str) -> Option<Self::Entity>;
    /// `me`'s variable `var` (its index in [`Graph::variables`]).
    fn variable(&self, me: Self::Entity, var: usize) -> Value<Self::Entity>;
    /// Set it: from here on [`variable`](Self::variable) gives this. (The program keeps
    /// it for good by the run's [`Effect::SetVar`].)
    fn set_variable(&self, me: Self::Entity, var: usize, value: Value<Self::Entity>);
    /// Where an entity is in the world: translation, rotation, scale.
    fn world_transform(&self, entity: Self::Entity) -> Option<(Vec3, Quat, Vec3)>;
    /// The first child of `entity` tagged `tag`.
    fn child(&self, entity: Self::Entity, tag: &str) -> Option<Self::Entity>;
    /// Whether the state machine `machine` of `me`'s scene (instance) is in
    /// `state`, or on its way to it. `None`: it has no such machine.
    fn in_state(&self, me: Self::Entity, machine: &str, state: &str) -> Option<bool>;
    /// What a pure block ([`catalogue::block`](crate::catalogue::block))
    /// gives: its outputs, in their order (short or empty: the rest none).
    fn block(&self, me: Self::Entity, op: &'static str, args: &[Arg<Self::Entity>]) -> Vec<Value<Self::Entity>>;
}

/// What a block is given for one of its inputs.
#[derive(Debug, Clone, PartialEq)]
pub enum Arg<E> {
    Text(Arc<str>),
    /// `Value::None`: left out, or nothing there.
    Value(Value<E>),
}

/// What reaches an entity.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Signal<E> {
    /// Every step: the step's length and the scene's time, in seconds, and
    /// its number.
    Tick { dt: f32, time: f32, step: u64 },
    /// The first step the entity has its behaviour.
    Start,
    /// Sent with a value, by an entity (`from`) or by none (a controller).
    Named { name: Arc<str>, value: Value<E>, from: Option<E> },
    /// The mouse was clicked: the ray from the camera through it.
    Click { button: Button, origin: Vec3, direction: Vec3 },
    /// The mouse, or the camera, moved: the ray from the camera through it,
    /// its origin and direction. `None`: it left the window.
    MouseMove { ray: Option<(Vec3, Vec3)> },
    /// A key went down.
    Key {
        #[serde(with = "key_name")]
        key: Key,
    },
    /// Text was typed: all of a step's together.
    Text { text: Arc<str> },
    /// It began to touch `other`, or `other` it.
    Collision { other: E },
}

/// A key by its name.
mod key_name {
    use okami_core::Key;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(key: &Key, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(key.name())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Key, D::Error> {
        Ok(Key::from_name(&String::deserialize(deserializer)?).unwrap_or(Key::Unknown))
    }
}

impl<E> Signal<E> {
    /// What hears it.
    pub fn event(&self) -> Event {
        match self {
            Signal::Tick { .. } => Event::Tick,
            Signal::Start => Event::Start,
            Signal::Named { name, .. } => Event::Signal(name.clone()),
            Signal::Click { button, .. } => Event::Click(*button),
            Signal::MouseMove { .. } => Event::MouseMove,
            Signal::Key { key } => Event::Key(*key),
            Signal::Text { .. } => Event::Text,
            Signal::Collision { .. } => Event::Collision,
        }
    }
}

/// What a run did, applied after the step's last wave (or, for `Send`,
/// delivered in the next wave).
#[derive(Debug, Clone, PartialEq)]
pub enum Effect<E> {
    Set { entity: E, component: Arc<str>, field: Arc<str>, value: Value<E> },
    SetVar { var: usize, value: Value<E> },
    Play { animation: Arc<str> },
    Stop { animation: Arc<str> },
    Fire { machine: Arc<str>, trigger: Arc<str> },
    Send { to: E, signal: Arc<str>, value: Value<E> },
    /// An action block's: the program does it ([`catalogue::block`](crate::catalogue::block)).
    /// One that takes time ([`OpInfo::waits`](crate::catalogue::OpInfo::waits))
    /// says where to go on from ([`resume`]) once it's over.
    Block { op: &'static str, args: Vec<Arg<E>>, resume: Option<Resume<E>> },
}

/// A run waiting at a node that takes time: what's after it runs when the
/// program says ([`resume`]).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Resume<E> {
    /// The node's index in the graph.
    node: usize,
    /// What started the run: its outputs (`asked.from`) still read as they
    /// did.
    signal: Signal<E>,
}

impl<E: Copy> Resume<E> {
    /// Its entities through `map`.
    pub fn map_entities(&mut self, map: &mut dyn FnMut(E) -> E) {
        if let Signal::Named { value, from, .. } = &mut self.signal {
            *value = std::mem::take(value).map_entity(map);
            *from = from.map(map);
        }
    }
}

/// Run `graph` for `signal` reaching `me`: every event node waiting for it
/// (in name order), each down its exec wires. What it does is pushed on
/// `effects`; nothing else changes. What it works out on the way is in
/// `scratch`, for the caller to reset.
pub fn run<W: World>(
    graph: &Graph,
    world: &W,
    me: W::Entity,
    signal: &Signal<W::Entity>,
    scratch: &Bump,
    effects: &mut Vec<Effect<W::Entity>>,
) {
    let event = signal.event();
    let mut run = Run::new(graph, world, me, signal, scratch, effects);
    let mut budget = MAX_ACTIONS;
    for &start in &graph.events {
        if matches!(&graph.nodes[start].kind, Kind::Event(e) if *e == event) {
            run.exec(&graph.nodes[start].then, &mut budget);
        }
    }
}

/// Go on with a run that waited: what follows its node, in `then` order.
/// The event's outputs are as they were; everything else (variables,
/// transforms, blocks) is read as it is now.
pub fn resume<W: World>(
    graph: &Graph,
    world: &W,
    me: W::Entity,
    at: &Resume<W::Entity>,
    scratch: &Bump,
    effects: &mut Vec<Effect<W::Entity>>,
) {
    // (The graph changed since, when its scene was loaded again: nothing.)
    let Some(node) = graph.nodes.get(at.node).filter(|n| n.waits()) else { return };
    Run::new(graph, world, me, &at.signal, scratch, effects).exec(&node.then, &mut MAX_ACTIONS.clone());
}

struct Run<'a, W: World> {
    graph: &'a Graph,
    world: &'a W,
    me: W::Entity,
    signal: &'a Signal<W::Entity>,
    /// Each pure node's value, once asked for: the same until a variable is set.
    cache: BumpVec<'a, Option<Value<W::Entity>>>,
    /// Each pure block's outputs, once asked for.
    outputs: BumpVec<'a, (usize, Vec<Value<W::Entity>>)>,
    effects: &'a mut Vec<Effect<W::Entity>>,
}

impl<'a, W: World> Run<'a, W> {
    fn new(
        graph: &'a Graph,
        world: &'a W,
        me: W::Entity,
        signal: &'a Signal<W::Entity>,
        scratch: &'a Bump,
        effects: &'a mut Vec<Effect<W::Entity>>,
    ) -> Self {
        let cache = bumpalo::vec![in scratch; None; graph.nodes.len()];
        Self { graph, world, me, signal, cache, outputs: BumpVec::new_in(scratch), effects }
    }

    /// Run `actions` in order, each followed by what it leads to (depth
    /// first: a sequence's first wire runs to its end before its second).
    fn exec(&mut self, actions: &[usize], budget: &mut usize) {
        for &i in actions {
            if *budget == 0 {
                return;
            }
            *budget -= 1;
            let node = &self.graph.nodes[i];
            let mut next = node.then.as_slice();
            match &node.kind {
                Kind::Set { of, component, field, value } => {
                    if let (Some(entity), value) = (self.eval(of).as_entity(), self.eval(value))
                        && value != Value::None
                    {
                        self.effects.push(Effect::Set { entity, component: component.clone(), field: field.clone(), value });
                    }
                }
                Kind::SetVar { var, value } => {
                    let value = self.eval(value);
                    self.world.set_variable(self.me, *var, value.clone());
                    // What was worked out may have been from what it was.
                    self.cache.fill(None);
                    self.outputs.clear();
                    self.effects.push(Effect::SetVar { var: *var, value });
                }
                Kind::Play { animation, stop: false } => self.effects.push(Effect::Play { animation: animation.clone() }),
                Kind::Play { animation, stop: true } => self.effects.push(Effect::Stop { animation: animation.clone() }),
                Kind::Fire { machine, trigger } => {
                    self.effects.push(Effect::Fire { machine: machine.clone(), trigger: trigger.clone() })
                }
                Kind::Send { signal, to, value } => {
                    let value = value.as_ref().map_or(Value::None, |v| self.eval(v));
                    match to {
                        Target::Children => {
                            let effects = &mut *self.effects;
                            self.world.children(self.me, &mut |to| {
                                effects.push(Effect::Send { to, signal: signal.clone(), value: value.clone() });
                            });
                        }
                        Target::Entity(to) => {
                            if let Some(to) = self.eval(to).as_entity() {
                                self.effects.push(Effect::Send { to, signal: signal.clone(), value });
                            }
                        }
                    }
                }
                Kind::Branch { cond, otherwise } => {
                    // Anything but `true` goes the `else` way.
                    if self.eval(cond).as_bool() != Some(true) {
                        next = otherwise.as_slice();
                    }
                }
                Kind::Block { op, args, .. } => {
                    let args = self.args(args);
                    let mut resume = None;
                    if node.waits() {
                        next = &[]; // when it's over
                        resume = Some(Resume { node: i, signal: self.signal.clone() });
                    }
                    self.effects.push(Effect::Block { op, args, resume });
                }
                Kind::Sequence => {}
                Kind::Event(_) | Kind::Pure(_) => {} // never in an exec wire (checked when read)
            }
            self.exec(next, budget);
        }
    }

    fn eval(&mut self, expr: &Expr) -> Value<W::Entity> {
        match *expr {
            Expr::Const(ref c) => c.constant(),
            Expr::Me => Value::Entity(self.me),
            Expr::Var(var) => self.world.variable(self.me, var),
            Expr::Pin(_, pin) => self.pin(pin),
            Expr::Output(i, out) => self.output(i, out),
            Expr::Pure(i) => {
                if let Some(value) = self.cache[i].clone() {
                    return value;
                }
                let value = self.pure(i);
                self.cache[i] = Some(value.clone());
                value
            }
        }
    }

    fn args(&mut self, args: &[ArgExpr]) -> Vec<Arg<W::Entity>> {
        args.iter()
            .map(|arg| match arg {
                ArgExpr::Text(text) => Arg::Text(text.clone()),
                ArgExpr::Data(expr) => Arg::Value(expr.as_ref().map_or(Value::None, |e| self.eval(e))),
            })
            .collect()
    }

    /// Output `out` of pure block `i`, run once however many are read.
    fn output(&mut self, i: usize, out: usize) -> Value<W::Entity> {
        if !self.outputs.iter().any(|(at, _)| *at == i) {
            let graph = self.graph;
            let Kind::Pure(Pure::Block { op, args }) = &graph.nodes[i].kind else { return Value::None };
            let args = self.args(args);
            let values = self.world.block(self.me, op, &args);
            self.outputs.push((i, values));
        }
        let values = self.outputs.iter().find(|(at, _)| *at == i).map(|(_, values)| values);
        values.and_then(|v| v.get(out)).cloned().unwrap_or_default()
    }

    /// An event's output, from the signal that started the run. (Only the
    /// event that started it can be wired to what it runs; any other reads
    /// as what this signal has.)
    fn pin(&self, pin: EventPin) -> Value<W::Entity> {
        match (pin, self.signal) {
            (EventPin::Dt, Signal::Tick { dt, .. }) => Value::Number(*dt),
            (EventPin::Time, Signal::Tick { time, .. }) => Value::Number(*time),
            (EventPin::Step, Signal::Tick { step, .. }) => Value::Number(*step as f32),
            (EventPin::Value, Signal::Named { value, .. }) => value.clone(),
            (EventPin::From, Signal::Named { from: Some(from), .. }) => Value::Entity(*from),
            (EventPin::Other, Signal::Collision { other }) => Value::Entity(*other),
            (EventPin::Text, Signal::Text { text }) => Value::Text(text.clone()),
            (EventPin::Origin, Signal::Click { origin, .. }) => Value::Vec3(*origin),
            (EventPin::Direction, Signal::Click { direction, .. }) => Value::Vec3(*direction),
            (EventPin::Origin, Signal::MouseMove { ray: Some((origin, _)) }) => Value::Vec3(*origin),
            (EventPin::Direction, Signal::MouseMove { ray: Some((_, direction)) }) => Value::Vec3(*direction),
            _ => Value::None,
        }
    }

    fn pure(&mut self, i: usize) -> Value<W::Entity> {
        let graph = self.graph;
        let Kind::Pure(pure) = &graph.nodes[i].kind else { return Value::None };
        match pure {
            Pure::Binary(op, a, b) => {
                let (a, b) = (self.eval(a), self.eval(b));
                op.apply(a, b)
            }
            Pure::Unary(op, x) => op.apply(self.eval(x)),
            Pure::Select(c, a, b) => match self.eval(c).as_bool() {
                Some(true) => self.eval(a),
                Some(false) => self.eval(b),
                None => Value::None,
            },
            Pure::Vec3(xs) => {
                let xs = [self.eval(&xs[0]), self.eval(&xs[1]), self.eval(&xs[2])];
                match xs.map(|x| x.as_number()) {
                    [Some(x), Some(y), Some(z)] => Value::Vec3(Vec3::new(x, y, z)),
                    _ => Value::None,
                }
            }
            Pure::Vec4(xs) => {
                let xs = [self.eval(&xs[0]), self.eval(&xs[1]), self.eval(&xs[2]), self.eval(&xs[3])];
                match xs.map(|x| x.as_number()) {
                    [Some(x), Some(y), Some(z), Some(w)] => Value::Vec4(glam::Vec4::new(x, y, z, w)),
                    _ => Value::None,
                }
            }
            Pure::Part(part, of) => {
                let parts: Option<[f32; 4]> = match self.eval(of) {
                    Value::Vec3(v) => Some(v.extend(f32::NAN).to_array()),
                    Value::Vec4(v) => Some(v.to_array()),
                    _ => None,
                };
                match parts.map(|p| p[*part]) {
                    Some(x) if !x.is_nan() || *part < 3 => Value::Number(x),
                    _ => Value::None,
                }
            }
            Pure::Get { of, world, field } => {
                let entity = self.eval(of).as_entity();
                let placed = entity.and_then(|e| if *world { self.world.world_transform(e) } else { self.world.transform(e) });
                let Some((t, r, s)) = placed else { return Value::None };
                Value::Vec3(match field {
                    TransformField::Translation => t,
                    TransformField::Scale => s,
                    TransformField::RotationDegrees => {
                        let (x, y, z) = r.to_euler(EulerRot::XYZ);
                        Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
                    }
                })
            }
            Pure::Parent(of) => match self.eval(of).as_entity().and_then(|e| self.world.parent(e)) {
                Some(parent) => Value::Entity(parent),
                None => Value::None,
            },
            Pure::Child { of, tag } => match self.eval(of).as_entity().and_then(|e| self.world.child(e, tag)) {
                Some(child) => Value::Entity(child),
                None => Value::None,
            },
            Pure::Block { .. } => self.output(i, 0),
            Pure::InState { machine, state } => {
                self.world.in_state(self.me, machine, state).map_or(Value::None, Value::Bool)
            }
            Pure::Var(var) => self.world.variable(self.me, *var),
            Pure::Named(name) => match self.world.named(self.me, name) {
                Some(entity) => Value::Entity(entity),
                None => Value::None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Entities 0..n: 0 the parent of the rest, each at x = its number.
    struct Fake {
        names: Vec<&'static str>,
        vars: Vec<Value<usize>>,
    }

    impl World for Fake {
        type Entity = usize;
        fn transform(&self, e: usize) -> Option<(Vec3, Quat, Vec3)> {
            (e < self.names.len()).then(|| (Vec3::new(e as f32, 0.0, 0.0), Quat::from_rotation_y(90f32.to_radians()), Vec3::ONE))
        }
        fn parent(&self, e: usize) -> Option<usize> {
            (e > 0).then_some(0)
        }
        fn children(&self, e: usize, each: &mut dyn FnMut(usize)) {
            if e == 0 {
                (1..self.names.len()).for_each(each);
            }
        }
        fn named(&self, _: usize, name: &str) -> Option<usize> {
            self.names.iter().position(|n| *n == name)
        }
        fn variable(&self, _: usize, var: usize) -> Value<usize> {
            self.vars.get(var).cloned().unwrap_or_default()
        }
        fn set_variable(&self, _: usize, _: usize, _: Value<usize>) {}
        fn world_transform(&self, e: usize) -> Option<(Vec3, Quat, Vec3)> {
            self.transform(e).map(|(t, r, s)| (t + Vec3::Y, r, s))
        }
        fn child(&self, e: usize, name: &str) -> Option<usize> {
            self.names.iter().position(|n| *n == name).filter(|&c| c > 0 && e == 0)
        }
        /// One machine, `door`, `shut`.
        fn in_state(&self, _: usize, machine: &str, state: &str) -> Option<bool> {
            (machine == "door").then_some(state == "shut")
        }
        /// `raycast`: a floor at y = 0.
        fn block(&self, _: usize, op: &'static str, args: &[Arg<usize>]) -> Vec<Value<usize>> {
            let [Arg::Value(Value::Vec3(origin)), Arg::Value(Value::Vec3(direction))] = args else {
                assert!(matches!(args, [Arg::Value(Value::None), Arg::Value(Value::None)]), "{op}: {args:?}");
                return vec![Value::Bool(false)];
            };
            let distance = -origin.y / direction.y;
            if distance <= 0.0 {
                return vec![Value::Bool(false)];
            }
            vec![Value::Bool(true), Value::Vec3(*origin + *direction * distance), Value::Vec3(Vec3::Y)]
        }
    }

    fn graph(text: &str) -> Graph {
        Graph::read(&text.parse::<toml::Table>().unwrap()).unwrap()
    }

    fn effects(graph: &Graph, world: &Fake, me: usize, signal: Signal<usize>) -> Vec<Effect<usize>> {
        let mut out = Vec::new();
        run(graph, world, me, &signal, &Bump::new(), &mut out);
        out
    }

    fn world() -> Fake {
        Fake { names: vec!["root", "a", "b"], vars: vec![Value::Bool(false)] }
    }

    const TICK: Signal<usize> = Signal::Tick { dt: 0.5, time: 2.0, step: 4 };

    #[test]
    fn a_tick_sets_a_field_from_its_time() {
        let g = graph(
            r#"[nodes]
            tick = { op = "on_tick", then = "spin" }
            spin = { op = "set", component = "Transform", field = "rotation_degrees", value = { op = "vec3", x = 0, y = { op = "mul", a = "tick.time", b = 90 }, z = 0 } }
            "#,
        );
        let out = effects(&g, &world(), 1, TICK);
        assert_eq!(
            out,
            [Effect::Set { entity: 1, component: "Transform".into(), field: "rotation_degrees".into(), value: Value::Vec3(Vec3::new(0.0, 180.0, 0.0)) }]
        );
        // Only its signal starts it.
        assert!(effects(&g, &world(), 1, Signal::Start).is_empty());
    }

    #[test]
    fn asks_which_state_a_machine_is_in() {
        let sent = |machine: &str, state: &str| {
            let g = graph(&format!(
                r#"[nodes]
                tick = {{ op = "on_tick", then = "say" }}
                say = {{ op = "send", signal = "x", to = "self", value = {{ op = "in_state", machine = "{machine}", state = "{state}" }} }}
                "#
            ));
            assert_eq!(g.states_used(), [(machine, state)]);
            match effects(&g, &world(), 1, TICK).remove(0) {
                Effect::Send { value, .. } => value,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(sent("door", "shut"), Value::Bool(true));
        assert_eq!(sent("door", "open"), Value::Bool(false));
        assert_eq!(sent("gate", "shut"), Value::None, "no such machine");
    }

    #[test]
    fn branches_sequences_and_sends() {
        let g = graph(
            r#"[variables]
            open = false
            [nodes]
            asked = { op = "on", signal = "open", then = "check" }
            check = { op = "branch", if = { op = "not", x = "open" }, then = ["swing", "mark", "reply"], else = "again" }
            swing = { op = "fire", machine = "door", trigger = "open" }
            mark = { op = "set_var", var = "open", value = true }
            reply = { op = "send", signal = "opened", to = "asked.from", value = { op = "get", of = "self", component = "Transform", field = "translation" } }
            again = { op = "send", signal = "already", to = "children" }
            "#,
        );
        let ask = Signal::Named { name: "open".into(), value: Value::None, from: Some(2) };
        let out = effects(&g, &world(), 0, ask.clone());
        assert_eq!(
            out,
            [
                Effect::Fire { machine: "door".into(), trigger: "open".into() },
                Effect::SetVar { var: 0, value: Value::Bool(true) },
                Effect::Send { to: 2, signal: "opened".into(), value: Value::Vec3(Vec3::ZERO) },
            ]
        );
        // Open already: the `else` way, to each child.
        let opened = Fake { vars: vec![Value::Bool(true)], ..world() };
        let out = effects(&g, &opened, 0, ask.clone());
        let to: Vec<usize> = out.iter().map(|e| if let Effect::Send { to, .. } = e { *to } else { 99 }).collect();
        assert_eq!(to, [1, 2]);
        // A `get_var` node reads the variable as its bare name does.
        let g = graph(
            r#"[variables]
            open = false
            [nodes]
            asked = { op = "on", signal = "open", then = "check" }
            open_now = { op = "get_var", var = "open" }
            check = { op = "branch", if = "open_now", then = "mark" }
            mark = { op = "set_var", var = "open", value = false }
            "#,
        );
        assert!(effects(&g, &world(), 0, ask.clone()).is_empty());
        assert_eq!(effects(&g, &opened, 0, ask), [Effect::SetVar { var: 0, value: Value::Bool(false) }]);
    }

    #[test]
    fn entities_by_name_parents_and_reading_a_transform() {
        let g = graph(
            r#"[nodes]
            tick = { op = "on_tick", then = ["tell", "nobody", "up"] }
            tell = { op = "send", signal = "hi", to = { op = "entity", name = "b" }, value = { op = "y", of = { op = "get", component = "Transform", field = "rotation_degrees" } } }
            nobody = { op = "send", signal = "hi", to = { op = "entity", name = "nobody" } }
            up = { op = "send", signal = "up", to = "parent", value = { op = "x", of = { op = "get", of = { op = "entity", name = "b" }, component = "Transform", field = "translation" } } }
            "#,
        );
        let out = effects(&g, &world(), 1, TICK);
        assert_eq!(out.len(), 2, "no entity is called `nobody`: nothing sent");
        let Effect::Send { to: 2, value: Value::Number(y), .. } = out[0] else { panic!("{out:?}") };
        assert!((y - 90.0).abs() < 1e-3);
        assert_eq!(out[1], Effect::Send { to: 0, signal: "up".into(), value: Value::Number(2.0) });
    }

    #[test]
    fn a_click_casts_a_ray_and_sends_where_it_met() {
        let g = graph(
            r#"[nodes]
            click = { op = "on_click", button = "left", then = "check" }
            ray = { op = "raycast", origin = "click.origin", direction = "click.direction" }
            check = { op = "branch", if = "ray.hit", then = "go" }
            go = { op = "send", signal = "go", to = { op = "child", of = "parent", tag = "b" }, value = { op = "add", a = "ray.point", b = "ray.normal" } }
            "#,
        );
        let click = |button, direction| Signal::Click { button, origin: Vec3::new(1.0, 4.0, 0.0), direction };
        assert_eq!(
            effects(&g, &world(), 1, click(Button::Left, Vec3::NEG_Y)),
            [Effect::Send { to: 2, signal: "go".into(), value: Value::Vec3(Vec3::new(1.0, 1.0, 0.0)) }]
        );
        assert!(effects(&g, &world(), 1, click(Button::Left, Vec3::Y)).is_empty(), "missed");
        assert!(effects(&g, &world(), 1, click(Button::Right, Vec3::NEG_Y)).is_empty(), "another button");
    }

    #[test]
    fn a_mouse_move_casts_a_ray_and_leaving_misses() {
        let g = graph(
            r#"[nodes]
            move = { op = "on_mouse_move", then = "keep" }
            ray = { op = "raycast", origin = "move.origin", direction = "move.direction" }
            keep = { op = "set_var", var = "over", value = "ray.hit" }
            "#,
        );
        assert!(g.handles(&Event::MouseMove) && !g.handles(&Event::Click(Button::Left)));
        let over = |ray| effects(&g, &world(), 1, Signal::MouseMove { ray });
        assert_eq!(over(Some((Vec3::new(1.0, 4.0, 0.0), Vec3::NEG_Y))), [Effect::SetVar { var: 0, value: Value::Bool(true) }]);
        assert_eq!(over(None), [Effect::SetVar { var: 0, value: Value::Bool(false) }], "it left the window");
    }

    #[test]
    fn an_action_block_is_an_effect_with_its_inputs() {
        use crate::catalogue::{self, OpInfo, data, maybe, text};
        static HOP: OpInfo = OpInfo::action("test_hop", &[data("to"), maybe("time"), text("signal")], "");
        catalogue::register(&HOP).unwrap();
        let g = graph("[nodes]\ns = { op = \"on_start\", then = \"h\" }\nh = { op = \"test_hop\", to = \"parent\", signal = \"done\" }");
        assert_eq!(
            effects(&g, &world(), 1, Signal::Start),
            [Effect::Block { op: "test_hop", args: vec![Arg::Value(Value::Entity(0)), Arg::Value(Value::None), Arg::Text("done".into())], resume: None }]
        );
    }

    /// What follows a block that takes time runs when it's over, the event's
    /// outputs kept; and it may lead back to it.
    #[test]
    fn a_run_waits_at_a_block_that_takes_time_and_goes_on() {
        use crate::catalogue::{self, OpInfo, data};
        static WALK: OpInfo = OpInfo::timeline("test_walk", &[data("to")], "");
        catalogue::register(&WALK).unwrap();
        let text = r#"[variables]
            there = false
            [nodes]
            asked = { op = "on", signal = "go", then = "walk" }
            walk = { op = "test_walk", to = "asked.value", then = "check" }
            check = { op = "branch", if = "there", then = "tell", else = "walk" }
            tell = { op = "send", signal = "arrived", to = "asked.from" }
            "#;
        let g = graph(text);
        let ask = Signal::Named { name: "go".into(), value: Value::Number(3.0), from: Some(2) };
        let walked = |out: Vec<Effect<usize>>| match out.as_slice() {
            [Effect::Block { op: "test_walk", args, resume: Some(resume) }] => {
                assert_eq!(args, &[Arg::Value(Value::Number(3.0))]);
                resume.clone()
            }
            _ => panic!("only the walk: {out:?}"),
        };
        let go_on = |world: &Fake, at: &Resume<usize>| {
            let mut out = Vec::new();
            resume(&g, world, 0, at, &Bump::new(), &mut out);
            out
        };
        let mut at = walked(effects(&g, &world(), 0, ask));
        at = walked(go_on(&world(), &at)); // round again, to the same place
        at.map_entities(&mut |e| e + 5);
        let there = Fake { vars: vec![Value::Bool(true)], ..world() };
        assert_eq!(go_on(&there, &at), [Effect::Send { to: 7, signal: "arrived".into(), value: Value::None }]);
        // A loop that takes no time is still refused.
        let quick = text.replace(r#"else = "walk""#, r#"else = "check""#);
        assert!(Graph::read(&quick.parse().unwrap()).unwrap_err().contains("comes back"));
    }

    #[test]
    fn the_wrong_type_does_nothing() {
        let g = graph(
            r#"[nodes]
            tick = { op = "on_tick", then = ["bad", "odd"] }
            bad = { op = "set", component = "Transform", field = "scale", value = { op = "add", a = true, b = 1 } }
            odd = { op = "branch", if = 3, then = "bad", else = "fine" }
            fine = { op = "play", animation = "spin" }
            "#,
        );
        assert_eq!(effects(&g, &world(), 1, TICK), [Effect::Play { animation: "spin".into() }]);
    }

    #[test]
    fn a_runaway_graph_stops() {
        // 2^20 paths through a chain of diamonds: cut off.
        let mut text = String::from("[nodes]\ntick = { op = \"on_tick\", then = \"n0\" }\n");
        for i in 0..20 {
            text += &format!("n{i} = {{ op = \"sequence\", then = [\"n{0}\", \"n{0}\"] }}\n", i + 1);
        }
        text += "n20 = { op = \"play\", animation = \"x\" }\n";
        let out = effects(&graph(&text), &world(), 1, TICK);
        assert!(out.len() < MAX_ACTIONS, "{}", out.len());
    }
}
