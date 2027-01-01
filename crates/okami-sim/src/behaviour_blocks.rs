//! Blocks behaviours use that the interpreter doesn't do itself
//! (docs/design/behaviours.md §8): the engine's (`mouse_ray`, `own_player`, `raycast`, `find_path`, `load_scene`, `set_camera`), and a game's
//! own, described by an [`OpInfo`] and done by a Rust function
//! ([`Game::behaviour_value`](crate::Game::behaviour_value),
//! [`Game::behaviour_action`](crate::Game::behaviour_action),
//! [`Game::behaviour_timeline`](crate::Game::behaviour_timeline)).

use std::{collections::HashMap, sync::Arc};

use glam::{Mat4, Quat, Vec2, Vec3};
use okami_behaviour::{
    Arg, BehaviourEnum, SignalName, Value,
    catalogue::{self, NodeKind, OpInfo},
};
use okami_ecs::{Children, Component, ComponentRegistry, DynamicValue, Entity};
use okami_geometry::Ray;

use crate::{ALL_LAYERS, Click, MultiplayerMode, MultiplayerRequest, Collision, NavIndex, NavAlgorithm, NavCosts, NavSearch, NavStep, RayHit, SceneCollision, navigation::NavCostsFn, behaviours::View, Multiplayer, rust_behaviours::{self, Kind, Of, RustBehaviour}};

/// How far `raycast` looks.
const FAR: f32 = 1.0e6;

/// The start-of-step world, and whose behaviour the block is in.
#[derive(Clone, Copy)]
pub struct BlockContext<'a> {
    world: &'a View<'a>,
    me: Entity,
}

impl<'a> BlockContext<'a> {
    pub(crate) fn new(world: &'a View<'a>, me: Entity) -> Self {
        Self { world, me }
    }

    /// The entity whose behaviour it is.
    pub fn me(&self) -> Entity {
        self.me
    }

    pub fn parent(&self, entity: Entity) -> Option<Entity> {
        self.world.parent(entity)
    }

    /// Its children, those that are disabled too.
    pub fn children(&self, entity: Entity) -> impl Iterator<Item = Entity> + 'a {
        self.get::<Children>(entity).into_iter().flat_map(|children| children.iter())
    }

    /// The first child of `entity` tagged `tag`.
    pub fn child(&self, entity: Entity, tag: &str) -> Option<Entity> {
        self.world.child(entity, tag)
    }

    /// The nearest entity called `name`: under this one, else under its parent, and so on outwards.
    pub fn named(&self, name: &str) -> Option<Entity> {
        self.world.nearest_named(self.me, name)
    }

    /// Whether the state machine `machine` of the nearest scene having one, from this entity's outwards, is in
    /// `state`, or on its way to it. `None`: there's no such machine.
    pub fn in_state(&self, machine: &str, state: &str) -> Option<bool> {
        self.world.nearest_in_state(self.me, machine, state)
    }

    /// How playing with others goes.
    pub fn multiplayer(&self) -> &'a Multiplayer {
        self.world.multiplayer
    }

    /// This program is in another's game: the host's, who chooses the scene.
    pub fn joined(&self) -> bool {
        self.world.is_client()
    }

    /// What's clicked: the first collider of this entity's scene that `click` meets, whose it is.
    pub fn clicked(&self, click: &Click) -> Option<Entity> {
        self.raycast(click.origin, click.direction).map(|hit| hit.entity)
    }

    /// The first collider of this entity's scene that a ray meets, however far.
    pub fn raycast(&self, origin: Vec3, direction: Vec3) -> Option<RayHit> {
        self.scene_collision().raycast(Ray::new(origin, direction), FAR, ALL_LAYERS)
    }

    /// An entity's `Transform`: translation, rotation, scale.
    pub fn transform(&self, entity: Entity) -> Option<(Vec3, Quat, Vec3)> {
        self.world.transform(entity)
    }

    /// Where an entity is in the world.
    pub fn world(&self, entity: Entity) -> Option<Mat4> {
        self.world.world(entity)
    }

    /// Any component of an entity's, a game's too, as the step began.
    pub fn get<T: Component>(&self, entity: Entity) -> Option<&'a T> {
        self.world.get(entity)
    }

    /// Every entity of this one's scene with a `T`, but those that are disabled.
    pub fn in_scene<T: Component>(&self) -> impl Iterator<Item = (Entity, &'a T)> + 'a {
        let (world, scene) = (self.world.behaviours.world(), self.scene_of(self.me));
        let all = world.and_then(|w| Some((w, w.storage::<T>()?)));
        all.into_iter().flat_map(move |(w, all)| all.iter().filter(move |(e, _)| !w.is_left_out(*e) && w.scene_of(*e) == scene))
    }

    /// The ways through an entity's [`NavGraph`](crate::NavGraph), and where the entity is in the world.
    pub fn nav_graph(&self, entity: Entity) -> Option<(&'a NavIndex, Mat4)> {
        self.world.nav_graph(entity)
    }

    /// The cheapest way through `graph`'s [`NavGraph`](crate::NavGraph), from its node nearest `from` to its node
    /// nearest `to` (places in the world): the places it goes by, both ends too, and what it costs. Each step costs
    /// what `cost` says: `|step| step.cost`, or one of the game's rules
    /// ([`NavCosts::begin`](crate::NavCosts::begin)). `None`: there's no way.
    pub fn find_path(
        &self,
        graph: Entity,
        from: Vec3,
        to: Vec3,
        algorithm: NavAlgorithm,
        cost: impl FnMut(&NavStep) -> f32,
    ) -> Option<(Vec<Vec3>, f32)> {
        let (graph, placed) = self.nav_graph(graph)?;
        let way = graph.find_path(placed, from, to, algorithm, cost)?;
        Some((way.nodes.iter().map(|&n| placed.transform_point3(graph.nodes()[n].1)).collect(), way.cost))
    }

    /// Where the mouse points: the ray from the scene's camera through it, its
    /// origin and direction. `None`: it isn't over the window.
    pub fn mouse_ray(&self) -> Option<(Vec3, Vec3)> {
        self.world.mouse_ray
    }

    /// The ray from the scene's camera through a place in the window, its origin and
    /// direction: (0, 0) is the window's top left, (1, 1) its bottom right.
    pub fn view_ray(&self, at: Vec2) -> Option<(Vec3, Vec3)> {
        self.world.view_ray(at)
    }

    /// The player of this entity's scene that's played here
    /// ([`World::is_controlled_here`](okami_ecs::World::is_controlled_here)). `None`: this
    /// program only watches.
    pub fn own_player(&self) -> Option<Entity> {
        self.world.own_player(self.scene_of(self.me))
    }

    /// Whether the keys and mouse here reach `entity`
    /// ([`World::is_controlled_here`](okami_ecs::World::is_controlled_here)): alone, always; among
    /// several players, not what's another's.
    pub fn is_controlled_here(&self, entity: Entity) -> bool {
        self.world.behaviours.world().is_some_and(|w| w.is_controlled_here(entity))
    }

    /// The collision world, to ask what's where, every scene's.
    pub fn collision(&self) -> &'a Collision {
        self.world.collision
    }

    /// The scene `entity` is in: its root.
    pub fn scene_of(&self, entity: Entity) -> Entity {
        self.world.scene_of(entity)
    }

    /// The collision world of this entity's scene alone: what a behaviour
    /// asks (docs/design/scene-forest.md step 4).
    pub fn scene_collision(&self) -> SceneCollision<'a> {
        self.world.collision.in_scene(self.scene_of(self.me))
    }
}

/// What a block is given, by its pins' names. A pin left out, or given
/// another type, is `None`.
pub struct BlockArgs<'a> {
    info: &'static OpInfo,
    args: &'a [Arg<Entity>],
}

impl BlockArgs<'_> {
    fn get(&self, pin: &str) -> Option<&Arg<Entity>> {
        self.args.get(self.info.inputs.iter().position(|p| p.name == pin)?)
    }

    pub fn value(&self, pin: &str) -> Value<Entity> {
        match self.get(pin) {
            Some(Arg::Value(value)) => value.clone(),
            _ => Value::None,
        }
    }

    pub fn bool(&self, pin: &str) -> Option<bool> {
        self.value(pin).as_bool()
    }

    pub fn number(&self, pin: &str) -> Option<f32> {
        self.value(pin).as_number()
    }

    pub fn vec3(&self, pin: &str) -> Option<Vec3> {
        self.value(pin).as_vec3()
    }

    pub fn entity(&self, pin: &str) -> Option<Entity> {
        self.value(pin).as_entity()
    }

    /// A path's places ([`Value::Points`]), in order.
    pub fn points(&self, pin: &str) -> Option<Arc<[Vec3]>> {
        self.value(pin).as_points().cloned()
    }

    /// A signal pin's ([`catalogue::signal`]).
    pub fn signal(&self, pin: &str) -> Option<SignalName> {
        self.text(pin).map(SignalName::from_file)
    }

    /// An enum pin's ([`catalogue::choice`]), as the enum.
    pub fn choice<T: BehaviourEnum>(&self, pin: &str) -> Option<T> {
        T::by_name(&self.text(pin)?)
    }

    /// A name pin's, or a value pin's given text.
    pub fn text(&self, pin: &str) -> Option<Arc<str>> {
        match self.get(pin) {
            Some(Arg::Text(text) | Arg::Value(Value::Text(text))) => Some(text.clone()),
            _ => None,
        }
    }
}

/// A timeline a block makes ([`Game::behaviour_timeline`](crate::Game::behaviour_timeline)):
/// an entity of its own, with an `Animator`, as a scene's animations have.
/// It plays from the next step, once; then it's gone, and what follows the
/// block runs.
pub struct NewTimeline {
    /// What it moves (its `Transform`).
    pub entity: Entity,
    /// Where it's made: its parent (gone with it).
    pub within: Entity,
    /// Seconds from its start, where the entity is then and how it's
    /// turned, in the world; straight from each to the next.
    pub poses: Vec<(f32, Vec3, Quat)>,
    /// What else happens on the way ([`NewTimeline::set`]).
    pub(crate) sets: Vec<TimelineSet>,
}

impl NewTimeline {
    /// One moving `entity` through `poses`, made under `within`.
    pub fn new(entity: Entity, within: Entity, poses: Vec<(f32, Vec3, Quat)>) -> Self {
        Self { entity, within, poses, sets: Vec::new() }
    }

    /// At `time` (seconds from its start, at most its last pose's), give
    /// the entity `component`: how a game's block hears how far it is. Each
    /// is given once, in order of time. Several of one type reached in the
    /// same step: the last is what's there, so a component that mustn't
    /// miss one says all there has been so far.
    ///
    /// One at 0 is given as the timeline is made, in the same step.
    ///
    /// The timeline goes to others playing with these in it, if `T` is registered (as any
    /// component of a shared entity must be to be sent:
    /// [`ComponentRegistry::add_state`](okami_ecs::ComponentRegistry::add_state)); it mustn't refer to entities.
    pub fn set<T: Component + Clone>(mut self, time: f32, component: T) -> Self {
        self.sets.push(TimelineSet { time, make: Arc::new(move || Some(Box::new(component.clone()))) });
        self
    }
}

/// A component a timeline gives what it moves, and when.
#[derive(Clone)]
pub(crate) struct TimelineSet {
    pub time: f32,
    /// A copy of it. (A function, as components of any type are kept here,
    /// and only `T` itself knows how to copy a `T`.)
    /// (`None`: another program sent it, and it can't be read. Never, of the same build.)
    pub make: Arc<dyn Fn() -> Option<Box<dyn DynamicValue>> + Send + Sync>,
}

/// As others playing are sent it: its time, the component's registered name, and its value. One that
/// isn't registered is written without either: that component is each program's own.
impl serde::Serialize for TimelineSet {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = (self.make)().and_then(|value| ComponentRegistry::sent_value(&*value));
        (self.time, Vec::from_iter(value)).serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for TimelineSet {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (time, value) = <(f32, Vec<(String, toml::Value)>)>::deserialize(deserializer)?;
        let made = value.into_iter().next().and_then(|(name, value)| Some((ComponentRegistry::sent_maker(&name)?, value)));
        Ok(Self { time, make: Arc::new(move || made.as_ref().and_then(|(make, value)| make(value.clone()).ok())) })
    }
}

impl std::fmt::Debug for TimelineSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TimelineSet").field("time", &self.time).finish_non_exhaustive()
    }
}

/// What an action block does ([`Game::behaviour_action`](crate::Game::behaviour_action)),
/// at the end of the step.
#[derive(Default)]
pub struct BlockWrites {
    pub(crate) components: Vec<(Entity, Box<dyn DynamicValue>)>,
    /// The scene to play instead (`load_scene`; the last wins).
    pub(crate) scene: Option<Arc<str>>,
    /// Who to play with from now on (the last wins).
    pub(crate) multiplayer: Option<MultiplayerRequest>,
    /// The cameras scenes are seen through from now on (`None`: their own), by the scene's root.
    pub(crate) cameras: Vec<(Entity, Option<Entity>)>,
}

impl BlockWrites {
    /// Give `entity` this component (added, or replacing the one it has;
    /// the last given wins).
    pub fn set<T: Component>(&mut self, entity: Entity, component: T) {
        self.components.push((entity, Box::new(component)));
    }

    /// See `scene` (its root) through the `Camera` of `camera`, or through its own (`None`); the last wins.
    pub(crate) fn set_camera(&mut self, scene: Entity, camera: Option<Entity>) {
        self.cameras.retain(|(of, _)| *of != scene);
        self.cameras.push((scene, camera));
    }
}

type ActionFn = Arc<dyn Fn(&BlockContext<'_>, &BlockArgs<'_>, &mut BlockWrites) + Send + Sync>;
type ValueFn = Arc<dyn Fn(&BlockContext<'_>, &BlockArgs<'_>) -> Vec<Value<Entity>> + Send + Sync>;
type TimelineFn = Arc<dyn Fn(&BlockContext<'_>, &BlockArgs<'_>) -> Option<NewTimeline> + Send + Sync>;

#[derive(Clone)]
enum Run {
    Value(ValueFn),
    Action(ActionFn),
    Timeline(TimelineFn),
}

/// What each block does, by its `op`: the engine's, and the game's.
#[derive(Clone)]
pub struct BehaviourBlocks {
    blocks: HashMap<&'static str, (&'static OpInfo, Run)>,
    /// The behaviours written in Rust, in the order they were given: each entity's run in it.
    pub(crate) rust: Vec<Arc<dyn Kind>>,
    /// `find_path`'s rules, by the word the game's enum has for each.
    nav_costs: HashMap<&'static str, Arc<NavCostsFn>>,
}

impl Default for BehaviourBlocks {
    /// The engine's.
    fn default() -> Self {
        let mut blocks = Self { blocks: HashMap::new(), rust: Vec::new(), nav_costs: HashMap::new() };
        let engine: [(&str, ValueFn); 10] = [
            ("mouse_ray", Arc::new(mouse_ray)),
            ("view_ray", Arc::new(view_ray)),
            ("own_player", Arc::new(own_player)),
            ("raycast", Arc::new(raycast)),
            ("find_path", Arc::new(find_path)),
            ("text", Arc::new(|_, args| args.text("text").map(Value::Text).into_iter().collect())),
            ("join_text", Arc::new(join_text)),
            ("drop_last", Arc::new(drop_last)),
            ("text_length", Arc::new(|_, args| args.text("text").map(|t| Value::Number(t.chars().count() as f32)).into_iter().collect())),
            ("multiplayer", Arc::new(multiplayer)),
        ];
        for (op, run) in engine {
            if let Some(info) = catalogue::block(op) {
                blocks.blocks.insert(info.op, (info, Run::Value(run)));
            }
        }
        let engine: [(&str, ActionFn); 5] = [
            ("load_scene", Arc::new(load_scene)),
            ("set_camera", Arc::new(|cx, args, writes| writes.set_camera(cx.scene_of(cx.me), args.entity("camera")))),
            ("host_game", Arc::new(|_, _, writes| writes.multiplayer = Some(MultiplayerRequest::Host))),
            ("join_game", Arc::new(join_game)),
            ("leave_game", Arc::new(|_, _, writes| writes.multiplayer = Some(MultiplayerRequest::Leave))),
        ];
        for (op, run) in engine {
            if let Some(info) = catalogue::block(op) {
                blocks.blocks.insert(info.op, (info, Run::Action(run)));
            }
        }
        blocks
    }
}

impl BehaviourBlocks {
    /// [`Game::behaviour_value`](crate::Game::behaviour_value).
    pub fn add_value(
        &mut self,
        info: &'static OpInfo,
        run: impl Fn(&BlockContext<'_>, &BlockArgs<'_>) -> Vec<Value<Entity>> + Send + Sync + 'static,
    ) -> Result<(), String> {
        catalogue::register(info)?;
        self.blocks.insert(info.op, (info, Run::Value(Arc::new(run))));
        Ok(())
    }

    /// [`Game::behaviour_action`](crate::Game::behaviour_action).
    pub fn add_action(
        &mut self,
        info: &'static OpInfo,
        run: impl Fn(&BlockContext<'_>, &BlockArgs<'_>, &mut BlockWrites) + Send + Sync + 'static,
    ) -> Result<(), String> {
        if info.kind != NodeKind::Action || info.waits {
            return Err(format!("behaviour block `{}`: describe it by `OpInfo::action`", info.op));
        }
        catalogue::register(info)?;
        self.blocks.insert(info.op, (info, Run::Action(Arc::new(run))));
        Ok(())
    }

    /// [`Game::behaviour_timeline`](crate::Game::behaviour_timeline).
    pub fn add_timeline(
        &mut self,
        info: &'static OpInfo,
        run: impl Fn(&BlockContext<'_>, &BlockArgs<'_>) -> Option<NewTimeline> + Send + Sync + 'static,
    ) -> Result<(), String> {
        if !info.waits {
            return Err(format!("behaviour block `{}`: describe it by `OpInfo::timeline`", info.op));
        }
        catalogue::register(info)?;
        self.blocks.insert(info.op, (info, Run::Timeline(Arc::new(run))));
        Ok(())
    }

    /// [`Game::behaviour`](crate::Game::behaviour).
    pub fn add_behaviour<T: RustBehaviour>(&mut self, name: &str) -> Result<(), String> {
        rust_behaviours::register::<T>(name).map_err(|e| e.to_string())?;
        if self.rust.iter().any(|kind| **kind.name() == *name) {
            return Err(format!("behaviour `{name}` is given twice"));
        }
        self.rust.push(Arc::new(Of::<T>::new(name)));
        Ok(())
    }

    /// [`Game::nav_costs`](crate::Game::nav_costs).
    pub fn add_nav_costs<C: NavCosts>(&mut self) -> Result<(), String> {
        for word in C::CHOICES {
            let Some(rule) = C::by_name(word.name) else { continue };
            let begin: Arc<NavCostsFn> = Arc::new(move |cx, search| rule.begin(cx, search));
            if self.nav_costs.insert(word.name, begin).is_some() {
                return Err(format!("two enums have a `{}` for `costs`", word.name));
            }
        }
        Ok(())
    }

    pub(crate) fn value(&self, op: &str, cx: &BlockContext<'_>, args: &[Arg<Entity>]) -> Vec<Value<Entity>> {
        match self.blocks.get(op) {
            Some((info, Run::Value(run))) => run(cx, &BlockArgs { info, args }),
            _ => Vec::new(),
        }
    }

    /// Do what action block `op` does.
    pub(crate) fn act(&self, op: &str, cx: &BlockContext<'_>, args: &[Arg<Entity>], writes: &mut BlockWrites) {
        if let Some((info, Run::Action(run))) = self.blocks.get(op) {
            run(cx, &BlockArgs { info, args }, writes);
        }
    }

    /// The timeline block `op` makes, if it makes one.
    pub(crate) fn timeline(&self, op: &str, cx: &BlockContext<'_>, args: &[Arg<Entity>]) -> Option<NewTimeline> {
        match self.blocks.get(op) {
            Some((info, Run::Timeline(run))) => run(cx, &BlockArgs { info, args }),
            _ => None,
        }
    }
}

/// `load_scene`: `scene` instead of what's playing.
fn load_scene(_: &BlockContext<'_>, args: &BlockArgs<'_>, writes: &mut BlockWrites) {
    match args.text("scene") {
        Some(scene) => writes.scene = Some(scene),
        None => log::warn!("load_scene: `scene` must be a scene's content path, as scenes/menu.scene.toml"),
    }
}

/// `join_game`: the game hosted at `address`. (Spaces around it are a slip of the hand.)
fn join_game(_: &BlockContext<'_>, args: &BlockArgs<'_>, writes: &mut BlockWrites) {
    match args.text("address").map(|address| address.trim().to_owned()) {
        Some(address) if !address.is_empty() => writes.multiplayer = Some(MultiplayerRequest::Join(address)),
        _ => log::warn!("join_game: `address` must be a host's address, as 192.168.0.5"),
    }
}

/// `join_text`: `a`, then `b`. None unless each is a text or a number.
fn join_text(_: &BlockContext<'_>, args: &BlockArgs<'_>) -> Vec<Value<Entity>> {
    let words = |pin| args.text(pin).map(|text| text.to_string()).or_else(|| args.number(pin).map(|x| x.to_string()));
    words("a").zip(words("b")).map(|(a, b)| Value::Text((a + &b).into())).into_iter().collect()
}

/// `drop_last`: `text` without its last character. (Of nothing: nothing.)
fn drop_last(_: &BlockContext<'_>, args: &BlockArgs<'_>) -> Vec<Value<Entity>> {
    let shorter = |text: Arc<str>| {
        let mut left = text.chars();
        left.next_back();
        Value::Text(left.as_str().into())
    };
    args.text("text").map(shorter).into_iter().collect()
}

/// `multiplayer`: how playing with others goes.
fn multiplayer(cx: &BlockContext<'_>, _: &BlockArgs<'_>) -> Vec<Value<Entity>> {
    let now = cx.world.multiplayer;
    vec![
        Value::Bool(now.available),
        Value::Bool(now.doing != MultiplayerMode::Alone),
        Value::Bool(now.doing == MultiplayerMode::Hosting),
        Value::Bool(cx.world.is_client()),
        Value::Text(now.address.as_str().into()),
        Value::Number(now.players as f32),
        Value::Text(now.problem.as_str().into()),
        Value::Number(now.limit as f32),
    ]
}

/// `mouse_ray`: its origin and direction; none while the mouse isn't there.
fn mouse_ray(cx: &BlockContext<'_>, _: &BlockArgs<'_>) -> Vec<Value<Entity>> {
    cx.mouse_ray().map_or_else(Vec::new, |(origin, direction)| vec![Value::Vec3(origin), Value::Vec3(direction)])
}

/// `view_ray`: its origin and direction; none while there's no camera, or no window.
fn view_ray(cx: &BlockContext<'_>, args: &BlockArgs<'_>) -> Vec<Value<Entity>> {
    let at = args.number("x").zip(args.number("y")).map(|(x, y)| Vec2::new(x, y));
    at.and_then(|at| cx.view_ray(at)).map_or_else(Vec::new, |(origin, direction)| vec![Value::Vec3(origin), Value::Vec3(direction)])
}

/// `own_player`: the scene's player that's played here; none while watching.
fn own_player(cx: &BlockContext<'_>, _: &BlockArgs<'_>) -> Vec<Value<Entity>> {
    cx.own_player().map(Value::Entity).into_iter().collect()
}

/// `raycast`: the first collider of the entity's scene the ray meets. Missed: `hit` false, the
/// rest none.
fn raycast(cx: &BlockContext<'_>, args: &BlockArgs<'_>) -> Vec<Value<Entity>> {
    let ray = args.vec3("origin").zip(args.vec3("direction"));
    match ray.and_then(|(origin, direction)| cx.raycast(origin, direction)) {
        Some(hit) => vec![
            Value::Bool(true),
            Value::Vec3(hit.point),
            Value::Vec3(hit.normal),
            Value::Entity(hit.entity),
            Value::Number(hit.distance),
        ],
        None => vec![Value::Bool(false)],
    }
}

/// `find_path`: the cheapest way for `mover` through `graph`'s [`NavGraph`](crate::NavGraph). None (or
/// no graph there): `found` false, the rest none.
fn find_path(cx: &BlockContext<'_>, args: &BlockArgs<'_>) -> Vec<Value<Entity>> {
    let way = (|| {
        let graph = args.entity("graph")?;
        let (from, to) = (args.vec3("from")?, args.vec3("to")?);
        let search = NavSearch { mover: args.entity("mover").unwrap_or(cx.me()) };
        let algorithm = args.choice::<NavAlgorithm>("algorithm").unwrap_or_default();
        let (points, cost) = match args.text("costs") {
            // (A name nothing has: its scene didn't load, or nobody could tell. Then there's no way.)
            Some(name) => cx.find_path(graph, from, to, algorithm, cx.world.blocks.nav_costs.get(&*name)?(cx, &search))?,
            None => cx.find_path(graph, from, to, algorithm, |step| step.cost)?,
        };
        Some(vec![Value::Bool(true), Value::Points(points.into()), Value::Number(cost)])
    })();
    way.unwrap_or_else(|| vec![Value::Bool(false)])
}
