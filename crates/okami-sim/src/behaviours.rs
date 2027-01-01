//! [`RunBehaviours`]: entities' behaviours, run in waves until no signal
//! is left (docs/design/behaviours.md §4).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use bumpalo::{
    Bump,
    collections::{CollectIn, Vec as BumpVec},
};
use glam::{EulerRot, Mat4, Quat, UVec2, Vec2, Vec3};
use okami_behaviour::{Arg, Effect, Event, Resume, Signal, SignalName, Value, World};
use okami_block::{Block, In, Inbox, Io, Out, Outbox, Ports};
use okami_ecs::{
    Animator, Behaviour, Children, Component, Despawn, DynamicStore, Entity, Parent, PlayedBy, Query, QueryView, Role, Spawn, SpawnedBy, Store,
    Tagged, TaggedView, TrackControl, WorldTransform,
};
use okami_core::{KeyEvent, TextEvent};
use okami_engine::input::{KEY_INPUT, TEXT_INPUT};
use okami_visual::{Camera, DebugDraw, PlacedCamera, Presented, Transform};
use rayon::prelude::*;

use crate::brush::{GRID_SIGNALS, GridSignals};
use crate::collisions::{COLLISIONS, Collisions};
use crate::{
    BodyCommands, CHANGE_SCENE, CLICKS, COLLISION_WORLD, ChangeScene, Click, Collision, MULTIPLAYER, MULTIPLAYER_REQUESTS, Messages, MOUSE_MOVE, MOUSE_RAY, SEEN_THROUGH, MouseMove, Multiplayer, MultiplayerRequest, NavIndex, PLAYER_INPUT, PlayerSignals, SIM_STEP, SignalMail, SimStep,
    behaviour_blocks::{BehaviourBlocks, BlockContext, BlockWrites, NewTimeline, TimelineSet},
    rust_behaviours::{Animate, Cx, Did, Held, Then, awaited},
    signals::{Delivered, ENTERED, EnteredIn},
};

/// At most this many waves a step: past it the signals still pending are
/// dropped (a behaviour that keeps signalling itself mustn't hang the sim).
pub const MAX_WAVES: usize = 64;

/// On a timeline a behaviour made ([`NewTimeline`]), beside its
/// [`Animator`]: what it moves and where that ends, and the run
/// that waits for it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TimelineEnd {
    pub target: Entity,
    pub pose: Transform,
    /// What it gives `target` on the way, by time.
    pub(crate) sets: Arc<[TimelineSet]>,
    /// Whose behaviour made it.
    pub owner: Entity,
    /// What goes on once it's over.
    pub then: Then,
}

impl TimelineEnd {
    /// What it gives `target` as it plays on from `before` to `now`
    /// (seconds; from 0: what's at 0 too), all that's left once `finished`.
    pub(crate) fn passed(&self, before: f32, now: f32, finished: bool) -> impl Iterator<Item = &TimelineSet> {
        let due = move |time: f32| (time > before || before == 0.0) && (time <= now || finished);
        self.sets.iter().filter(move |set| due(set.time))
    }
}

impl Component for TimelineEnd {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.target = map(self.target);
        self.owner = map(self.owner);
        if let Then::Graph { resume, .. } = &mut self.then {
            resume.map_entities(map);
        }
    }
}

/// On an entity whose behaviours have had `start` ([`RunBehaviours`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Started;

impl Component for Started {}

/// Runs every entity's [`Behaviour`]: the sim's one "dynamic" block, whose
/// work comes from the world rather than from its links.
///
/// - **Wave 0:** each behaviour with an `on_start` gets `start` the first
///   step it's seen; `click`s ([`CLICKS`]) go to each with an
///   `on_click`, the mouse's move ([`MOUSE_MOVE`]) to each with an
///   `on_mouse_move`, what it began to touch ([`Collisions`]) to each with an `on_collision`, a key pressed ([`KEY_INPUT`], not its repeats) to each
///   with an `on_key` for it, the text typed ([`TEXT_INPUT`], all of it together) to each with an `on_text`;
///   the signals from other workstreams ([`PLAYER_INPUT`])
///   and of the game's blocks ([`Messages`](crate::Messages)) go to whom
///   they're for; then each with an `on_tick` gets `tick` (the scene's
///   step: `dt`, `time`, `step`), after all of those, so that one acting every
///   step does so on what its player said in this one; and the runs waiting for a timeline that ended
///   ([`TimelineEnd`], then despawned) go on.
/// - **Each wave** runs the entities with signals pending **in parallel**
///   (rayon), each its signals in the order they came. A run reads only
///   the world as it was when the step began, and returns what it did;
///   the signals it sent are the next wave's (dropped if the receiver
///   doesn't handle them). Its own variables change at once: what it hears
///   later in the step finds them so.
/// - **Behaviours in Rust** ([`Game::behaviour`](crate::Game::behaviour)) hear the same, each
///   entity's after its graphs; what's left of those that wait is
///   kept beside them until it's due (docs/design/rust-behaviours.md).
/// - **Waves go on until no signal is pending** ([`MAX_WAVES`] at most).
/// - **A step stepped again** ([`World::is_again`](okami_ecs::World::is_again)) leaves
///   local entities (not [`Server`]) alone: they neither hear nor send. What they sent to a
///   predicted one the first time was recorded, with the wave it was heard in
///   ([`PlayerInput`](crate::PlayerInput)), and is heard in that wave again. In a wave,
///   what enters so is heard before what the shared entities sent, so that it comes
///   to the same without the ones who sent it (on a server).
/// - **Then** what they did is applied, in order (wave, entity, the order a
///   run did it; a later write of a field wins): `Transform` fields through
///   a typed store (so [`PropagateTransforms`](okami_ecs::PropagateTransforms)
///   places them this step), other components through a [`DynamicStore`]
///   (made over the file's value), animations and state machines through
///   [`TrackControl`] to [`Animate`](crate::Animate) (the behaviour's own
///   scene instance), the behaviours' variables, and the components the
///   game's own blocks give and the timelines they make ([`BehaviourBlocks`]).
#[derive(Ports, Default)]
pub struct RunBehaviours {
    #[input(requests = SIM_STEP)]
    pub step: In<SimStep>,
    #[input]
    pub behaviours: In<Query<(Behaviour,)>>,
    #[input]
    pub transforms: In<Query<(Transform,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub children: In<Query<(Children,)>>,
    #[input]
    pub worlds: In<Query<(WorldTransform,)>>,
    #[input]
    pub tagged: In<Tagged>,
    /// What `raycast` (and the game's blocks) meet.
    #[input(requests = COLLISION_WORLD)]
    pub collision: In<Collision>,
    #[input(requests = CLICKS)]
    pub clicks: In<Vec<Click>>,
    #[input(requests = MOUSE_MOVE)]
    pub mouse_move: In<Option<MouseMove>>,
    /// Who began to touch whom.
    #[input(requests = COLLISIONS)]
    pub collisions: In<Collisions>,
    /// What `mouse_ray` gives.
    #[input(requests = MOUSE_RAY)]
    pub mouse_ray: In<Option<(Vec3, Vec3)>>,
    /// What `view_ray` goes by.
    #[input(requests = SEEN_THROUGH)]
    pub seen_through: In<Option<(PlacedCamera, UVec2)>>,
    /// The window's keys (or the scene editor's, while it plays the scene).
    #[inbox(capacity = 256, requests = KEY_INPUT)]
    pub keys: Inbox<KeyEvent>,
    /// What's typed.
    #[inbox(capacity = 256, requests = TEXT_INPUT)]
    pub text: Inbox<TextEvent>,
    /// How playing with others goes, from whatever does it.
    #[inbox(capacity = 16, provides = MULTIPLAYER)]
    pub multiplayer: Inbox<Multiplayer>,
    /// What it's asked to do. (It *provides* its tag: with nothing that asks for it, nothing's wrong.)
    #[outbox(provides = MULTIPLAYER_REQUESTS)]
    pub ask: Outbox<MultiplayerRequest>,
    /// The last heard. It's what happened outside the game, no state of it.
    #[state]
    others: Multiplayer,
    /// What enters from outside, each in its wave.
    #[input(requests = PLAYER_INPUT)]
    pub input: In<PlayerSignals>,
    /// To the record: what this client's own entities sent the predicted ones.
    #[outbox(requests = ENTERED)]
    pub(crate) entered: Outbox<EnteredIn>,
    /// Signals the game's blocks send this step.
    #[input(merge = Drain)]
    pub sent: In<Messages<SignalMail>>,
    /// Those of the step's signals that are for grids, to [`PaintGrids`](crate::brush::PaintGrids).
    #[output(provides = GRID_SIGNALS)]
    pub(crate) to_grids: Out<GridSignals>,
    /// What `find_path` goes through.
    #[input]
    pub nav_graphs: In<Query<(NavIndex,)>>,
    /// Who plays what (`own_player`).
    #[input]
    pub players: In<Query<(PlayedBy,)>>,
    /// The scenes' animations: which state their machines are in.
    #[input]
    pub animations: In<Query<(Animator,)>>,
    /// The timelines behaviours made.
    #[input]
    pub timelines: In<Query<(Animator, TimelineEnd)>>,
    /// The `Transform`s behaviours set. Named like the input it updates.
    #[output(name = "transforms")]
    pub set_transforms: Out<Store<Transform>>,
    /// Every other component behaviours set, and those the game's blocks give.
    #[output]
    pub components: Out<DynamicStore>,
    /// Animations played and triggers fired, linked to `animate` by
    /// [`TrackControlLinks`](okami_ecs::TrackControlLinks).
    #[output]
    pub control: Out<TrackControl>,
    /// The behaviours whose variables changed.
    #[output(name = "behaviours")]
    pub set_behaviours: Out<Store<Behaviour>>,
    /// New timelines: an entity each, its animator, what waits for it, its place.
    #[output]
    pub spawn: Out<Spawn>,
    #[output]
    pub animators: Out<Store<Animator>>,
    #[output]
    pub ends: Out<Store<TimelineEnd>>,
    #[output(name = "parents")]
    pub set_parents: Out<Store<Parent>>,
    /// The timelines that ended.
    #[output]
    pub despawn: Out<Despawn>,
    /// A timeline is its owner's: shared or not, as that is, and called by when it made it.
    #[output]
    pub made_by: Out<Store<SpawnedBy>>,
    /// What behaviours tell kinematic bodies, linked to their solver by
    /// [`BodyCommandLinks`](crate::BodyCommandLinks): it runs after them.
    #[output]
    pub bodies: Out<BodyCommands>,
    /// What behaviours draw for this step.
    #[output]
    pub draw: Out<DebugDraw>,
    /// The scene a `load_scene` asked for, to `DefaultScene`.
    #[outbox(requests = CHANGE_SCENE)]
    pub change_scene: Outbox<ChangeScene>,
    /// The cameras `set_camera` chose, and those it can.
    #[input]
    pub presented: In<Query<(Presented,)>>,
    #[input]
    pub cameras: In<Query<(Camera,)>>,
    #[output(name = "presented")]
    pub set_presented: Out<Store<Presented>>,
    /// What the engine's and the game's blocks do.
    pub(crate) blocks: BehaviourBlocks,
    /// The entities that have had `start`.
    #[input]
    pub started: In<Query<(Started,)>>,
    #[output(name = "started")]
    pub set_started: Out<Store<Started>>,
    /// What the pool's threads run them with. No state of the game: empty between steps.
    #[state]
    runners: Vec<Runner>,
    /// Whether it said that a step ran out of waves.
    #[state]
    warned: bool,
}

/// Fields set on one component of one entity: the entity, the component,
/// the behaviour that set it last (whose scene's file value it's made
/// over), the fields in order.
type ComponentSets = (Entity, Arc<str>, Entity, Vec<(Arc<str>, Value<Entity>)>);

/// The start-of-step world, as behaviours read it.
pub(crate) struct View<'a> {
    pub(crate) behaviours: &'a QueryView<'a, (Behaviour,)>,
    transforms: &'a QueryView<'a, (Transform,)>,
    parents: &'a QueryView<'a, (Parent,)>,
    children: &'a QueryView<'a, (Children,)>,
    worlds: &'a QueryView<'a, (WorldTransform,)>,
    tagged: &'a TaggedView<'a>,
    animations: &'a QueryView<'a, (Animator,)>,
    nav_graphs: &'a QueryView<'a, (NavIndex,)>,
    players: &'a QueryView<'a, (PlayedBy,)>,
    pub(crate) collision: &'a Collision,
    pub(crate) mouse_ray: Option<(Vec3, Vec3)>,
    seen_through: Option<(PlacedCamera, UVec2)>,
    pub(crate) blocks: &'a BehaviourBlocks,
    /// What the `multiplayer` node gives.
    pub(crate) multiplayer: &'a Multiplayer,
    step: SimStep,
}

impl<'a> View<'a> {
    /// `entity` isn't stepped now: it's local, and the step is stepped again; or it's as
    /// the host says.
    fn left_alone(&self, entity: Entity) -> bool {
        self.behaviours.world().is_some_and(|w| w.is_left_alone(entity) || w.is_followed(entity))
    }

    /// The ray through a place in the window: 0, 0 its top left, 1, 1 its bottom right.
    pub(crate) fn view_ray(&self, at: Vec2) -> Option<(Vec3, Vec3)> {
        let (camera, size) = self.seen_through?;
        crate::clicks::ray_through(&camera, at * size.as_vec2(), size)
    }

    /// This program is in another's game.
    pub(crate) fn is_client(&self) -> bool {
        self.behaviours.world().is_some_and(|w| matches!(w.role(), Role::Client { .. }))
    }

    /// `entity` is switched off (`Disabled`), or in a scene left out.
    fn is_left_out(&self, entity: Entity) -> bool {
        self.behaviours.world().is_some_and(|w| w.is_left_out(entity))
    }

    fn enters(&self, signal: &Delivered) -> bool {
        self.behaviours.world().is_some_and(|w| signal.enters(w))
    }

    /// Whether what it's for doesn't hear it: that isn't stepped now, or it's another player stepped ahead here
    /// too, told something by a local entity. The host never hears of that, so it doesn't happen.
    fn is_unheard(&self, signal: &Delivered) -> bool {
        let says = |w: &okami_ecs::World| signal.from.is_some_and(|from| w.is_local(from)) && w.is_predicted(signal.to) && !w.is_own(signal.to);
        self.left_alone(signal.to) || self.behaviours.world().is_some_and(says)
    }

    /// (An entity with no place of its own is at the world's origin.)
    pub(crate) fn nav_graph(&self, entity: Entity) -> Option<(&'a NavIndex, Mat4)> {
        let (graph,) = self.nav_graphs.get(entity)?;
        Some((graph, self.world(entity).unwrap_or(Mat4::IDENTITY)))
    }

    pub(crate) fn world(&self, entity: Entity) -> Option<Mat4> {
        self.worlds.get(entity).map(|(w,)| w.matrix())
    }

    pub(crate) fn child(&self, entity: Entity, tag: &str) -> Option<Entity> {
        let (children,) = self.children.get(entity)?;
        children.iter().find(|&c| self.tagged.has(c, tag))
    }

    pub(crate) fn transform(&self, entity: Entity) -> Option<(Vec3, Quat, Vec3)> {
        self.transforms.get(entity).map(|(t,)| (t.translation, t.rotation, t.scale))
    }

    pub(crate) fn parent(&self, entity: Entity) -> Option<Entity> {
        self.parents.get(entity).map(|(p,)| p.get())
    }

    /// The player of the scene on `scene` that's played here.
    pub(crate) fn own_player(&self, scene: Entity) -> Option<Entity> {
        let world = self.players.world()?;
        self.players.in_scene(scene).map(|(e, _)| e).find(|&e| world.is_controlled_here(e))
    }

    pub(crate) fn scene_of(&self, entity: Entity) -> Entity {
        self.parents.scene_of(entity)
    }

    pub(crate) fn get<T: Component>(&self, entity: Entity) -> Option<&'a T> {
        self.behaviours.world()?.get(entity)
    }

    fn children(&self, entity: Entity, each: &mut dyn FnMut(Entity)) {
        if let Some((children,)) = self.children.get(entity) {
            children.iter().for_each(each);
        }
    }

    /// A scene's animator is a child of the entity placing it.
    fn in_state(&self, me: Entity, machine: &str, state: &str) -> Option<bool> {
        let (children,) = self.children.get(instance(self, me)?)?;
        children.iter().filter_map(|c| self.animations.get(c)).find_map(|(a,)| a.in_state(machine, state))
    }

    fn named(&self, me: Entity, name: &str) -> Option<Entity> {
        self.behaviours.get(me)?.0.named(name)
    }

    /// `entity`, its parent, and so on up.
    fn outwards(&self, entity: Entity) -> impl Iterator<Item = Entity> {
        std::iter::successors(Some(entity), |&e| self.parent(e))
    }

    /// The nearest entity called `name`: under `me`, else under its parent, and so on.
    pub(crate) fn nearest_named(&self, me: Entity, name: &str) -> Option<Entity> {
        let is = |e: Entity| self.get::<okami_ecs::Name>(e).is_some_and(|n| n.as_str() == name);
        self.outwards(me).find_map(|top| {
            let mut level = vec![top];
            while !level.is_empty() {
                if let Some(&found) = level.iter().find(|&&e| is(e)) {
                    return Some(found);
                }
                let mut below = Vec::new();
                level.iter().for_each(|&e| self.children(e, &mut |c| below.push(c)));
                level = below;
            }
            None
        })
    }

    /// The nearest scene around `me` whose animator `has` something, and what it says of it.
    fn nearest_scene<T>(&self, me: Entity, has: impl Fn(&Animator) -> Option<T>) -> Option<(Entity, T)> {
        self.outwards(me).find_map(|scene| {
            let (children,) = self.children.get(scene)?;
            let found = children.iter().filter_map(|c| self.animations.get(c)).find_map(|(a,)| has(a))?;
            Some((scene, found))
        })
    }

    /// Whether the nearest state machine called `machine` is in `state`, or on its way to it.
    pub(crate) fn nearest_in_state(&self, me: Entity, machine: &str, state: &str) -> Option<bool> {
        self.nearest_scene(me, |a| a.in_state(machine, state)).map(|(_, is)| is)
    }

    /// Whether one of `entity`'s behaviours handles `event`.
    fn handles(&self, entity: Entity, event: &Event) -> bool {
        let rust = || {
            let world = self.behaviours.world();
            world.is_some_and(|w| self.blocks.rust.iter().any(|kind| kind.handles(event) && kind.has(w, entity)))
        };
        self.behaviours.get(entity).is_some_and(|(b,)| b.handles(event)) || rust()
    }
}

/// An entity's behaviours in the middle of a step: what has changed in them.
#[derive(Default)]
struct Working {
    /// The graphs' variables that were set: by the behaviour's place in the entity's list, and the variable's.
    variables: RefCell<HashMap<(usize, usize), Value<Entity>>>,
    /// Those in Rust that heard something, by their type's place among all.
    rust: BTreeMap<usize, Box<dyn Held>>,
}

impl Working {
    fn is_empty(&self) -> bool {
        self.variables.borrow().is_empty() && self.rust.is_empty()
    }

    /// The behaviour of type `kind`, if `entity` has one.
    fn rust(&mut self, world: &View<'_>, entity: Entity, kind: usize) -> Option<&mut Box<dyn Held>> {
        use std::collections::btree_map::Entry;
        match self.rust.entry(kind) {
            Entry::Occupied(held) => Some(held.into_mut()),
            Entry::Vacant(free) => Some(free.insert(world.blocks.rust[kind].hold(world.behaviours.world()?, entity)?)),
        }
    }
}

/// The world as one of an entity's behaviours (`run`, its place in the
/// entity's list) reads it: its own variables.
struct RunView<'a> {
    world: &'a View<'a>,
    run: usize,
    set: &'a RefCell<HashMap<(usize, usize), Value<Entity>>>,
}

impl World for RunView<'_> {
    type Entity = Entity;

    fn transform(&self, entity: Entity) -> Option<(Vec3, Quat, Vec3)> {
        self.world.transform(entity)
    }

    fn parent(&self, entity: Entity) -> Option<Entity> {
        self.world.parent(entity)
    }

    fn children(&self, entity: Entity, each: &mut dyn FnMut(Entity)) {
        self.world.children(entity, each)
    }

    fn named(&self, me: Entity, name: &str) -> Option<Entity> {
        self.world.named(me, name)
    }

    fn set_variable(&self, _: Entity, var: usize, value: Value<Entity>) {
        self.set.borrow_mut().insert((self.run, var), value);
    }

    fn variable(&self, me: Entity, var: usize) -> Value<Entity> {
        if let Some(value) = self.set.borrow().get(&(self.run, var)) {
            return value.clone();
        }
        self.world.behaviours.get(me).map(|(b,)| b.variable(self.run, var)).unwrap_or_default()
    }

    fn world_transform(&self, entity: Entity) -> Option<(Vec3, Quat, Vec3)> {
        let (scale, rotation, translation) = self.world.world(entity)?.to_scale_rotation_translation();
        Some((translation, rotation, scale))
    }

    fn child(&self, entity: Entity, tag: &str) -> Option<Entity> {
        self.world.child(entity, tag)
    }

    fn in_state(&self, me: Entity, machine: &str, state: &str) -> Option<bool> {
        self.world.in_state(me, machine, state)
    }

    fn block(&self, me: Entity, op: &'static str, args: &[Arg<Entity>]) -> Vec<Value<Entity>> {
        self.world.blocks.value(op, &BlockContext::new(self.world, me), args)
    }
}

/// What an entity has to do in a wave.
enum Pending {
    /// For each of its behaviours handling it.
    Signal(Signal<Entity>),
    /// A run of its behaviour `0` (its place in the entity's list) that
    /// waited.
    Resume(usize, Resume<Entity>),
    /// One of its behaviours in Rust, by its type's place among all: one of its
    /// waits is over (`lost`: for nothing).
    GoOn { kind: usize, wait: u32, lost: bool },
}

/// What entities have to do in a wave, each with when it came: a flat list,
/// sorted by entity once the wave begins ([`waves`]), in the step's scratch memory.
struct Todo<'s>(BumpVec<'s, (Entity, u32, Pending)>);

impl Todo<'_> {
    fn push(&mut self, entity: Entity, pending: Pending) {
        self.0.push((entity, self.0.len() as u32, pending));
    }
}

/// What one entity does in a wave: its place in the sorted [`Todo`].
struct Work {
    entity: Entity,
    todo: std::ops::Range<usize>,
    working: Working,
}

/// What a share of a wave's entities is run with, on whichever pool thread: kept
/// from wave to wave and step to step, so running them allocates nothing once
/// they've grown. (The step's own scratch memory is for one thread.)
#[derive(Default)]
struct Runner {
    scratch: Bump,
    effects: Vec<Effect<Entity>>,
    /// What its entities' behaviours did: each effect with the entity and which of
    /// its behaviours (its place in the entity's list) did it.
    did: Vec<(Entity, usize, Did)>,
}

/// What a step's behaviours did: each effect with the entity that did it
/// and which of its behaviours, in order.
struct Waves<'s> {
    effects: BumpVec<'s, (Entity, usize, Did)>,
    /// How the behaviours that ran are now, those anything changed in.
    working: BTreeMap<Entity, Working>,
    /// Signals still pending when [`MAX_WAVES`] ran out.
    dropped: usize,
    /// What `Client` entities sent the predicted ones.
    entered: Vec<Delivered>,
}

/// Adds `signal` to what its entity has to do, if one of its behaviours handles it.
fn hear(world: &View<'_>, working: &BTreeMap<Entity, Working>, pending: &mut Todo<'_>, signal: Delivered) {
    let Delivered { to, signal, value, from, .. } = signal;
    let name: Arc<str> = signal.into();
    // Switched off (`Disabled`), or in a scene left out.
    if world.is_left_out(to) {
        return;
    }
    // One that has run in this step waits for what it does now, any other for what it did.
    let waits = || {
        let held = working.get(&to);
        world.blocks.rust.iter().enumerate().any(|(i, kind)| match held.and_then(|w| w.rust.get(&i)) {
            Some(held) => held.waits_for(&name),
            None => world.behaviours.world().is_some_and(|w| kind.waits_for(w, to, &name)),
        })
    };
    if world.handles(to, &Event::Signal(name.clone())) || waits() {
        pending.push(to, Pending::Signal(Signal::Named { name, value, from }));
    }
}

/// Run the step's waves: `first`, what each entity has in wave 0, then what
/// they send and what's `entering` in later ones, until nothing is pending. A
/// pure function of the world.
fn waves<'s>(
    world: &View<'_>,
    first: Todo<'s>,
    entering: &[Delivered],
    to_grids: &mut GridSignals,
    runners: &mut Vec<Runner>,
    scratch: &'s Bump,
) -> Waves<'s> {
    let mut hear = |working: &_, pending: &mut _, signal: Delivered| {
        to_grids.hear(&signal);
        hear(world, working, pending, signal);
    };
    let mut working: BTreeMap<Entity, Working> = BTreeMap::new();
    let mut pending = first;
    let mut effects = BumpVec::new_in(scratch);
    let mut entered = Vec::new();
    let mut work: BumpVec<Work> = BumpVec::new_in(scratch);
    let (mut enters, mut sent) = (BumpVec::new_in(scratch), BumpVec::new_in(scratch));
    let mut wave = 0;
    let last = entering.iter().map(|s| s.wave).max().unwrap_or(0);
    while (!pending.0.is_empty() || wave <= last) && wave < MAX_WAVES {
        wave += 1;
        // By entity, each one's in the order they came.
        pending.0.sort_unstable_by_key(|&(entity, came, _)| (entity, came));
        let mut start = 0;
        for all in pending.0.chunk_by(|a, b| a.0 == b.0) {
            let entity = all[0].0;
            work.push(Work { entity, todo: start..start + all.len(), working: working.remove(&entity).unwrap_or_default() });
            start += all.len();
        }
        // In shares of neighbours, more than there are threads (some take
        // longer), each with a runner of its own. Read back in order: the same
        // result however the work was split.
        let shares = work.len().min(4 * rayon::current_num_threads()).max(1);
        if runners.len() < shares {
            runners.resize_with(shares, Runner::default);
        }
        let todo = &pending.0[..];
        let each = work.len().div_ceil(shares).max(1);
        work.par_chunks_mut(each).zip(&mut *runners).for_each(|(share, runner)| {
            for Work { entity, todo: at, working } in share {
                runner.scratch.reset();
                todo[at.clone()].iter().for_each(|(_, _, signal)| run_one(world, *entity, signal, working, runner));
            }
        });
        pending.0.clear();
        working.extend(work.drain(..).filter(|w| !w.working.is_empty()).map(|w| (w.entity, w.working)));
        // The next wave: what enters the predicted entities, then the rest.
        for (from, run, effect) in runners.iter_mut().flat_map(|runner| runner.did.drain(..)) {
            match effect {
                Did::Effect(Effect::Send { to, signal, value }) => {
                    let signal = Delivered { wave, to, signal: SignalName::from_file(signal), value, from: Some(from) };
                    if world.enters(&signal) { enters.push(signal) } else { sent.push(signal) }
                }
                other => effects.push((from, run, other)),
            }
        }
        entering.iter().filter(|s| s.wave == wave).for_each(|s| hear(&working, &mut pending, s.clone()));
        enters.iter().for_each(|s: &Delivered| hear(&working, &mut pending, s.clone()));
        entered.extend(enters.drain(..));
        sent.drain(..).filter(|s| !world.is_unheard(s)).for_each(|s| hear(&working, &mut pending, s));
    }
    Waves { effects, working, dropped: pending.0.len(), entered }
}

/// One thing `entity` has to do in a wave: its graphs, in order, then its behaviours in Rust (one not handling it does nothing).
fn run_one(world: &View<'_>, entity: Entity, signal: &Pending, working: &mut Working, runner: &mut Runner) {
    let Runner { scratch, effects, did: out } = runner;
    type Out = Vec<(Entity, usize, Did)>;
    let behaviour = world.behaviours.get(entity).map(|(b,)| b);
    let act = |out: &mut Out, held: &mut Box<dyn Held>, act: &dyn Fn(&mut dyn Held, &mut Cx<'_>)| {
        let mut cx = Cx::new(BlockContext::new(world, entity), world.step);
        act(&mut **held, &mut cx);
        // (`0`: only a graph's effects say which it was.)
        out.extend(cx.did.into_iter().map(|did| (entity, 0, did)));
        if !cx.drawn.is_empty() {
            out.push((entity, 0, Did::Draw(cx.drawn)));
        }
    };
    match signal {
        Pending::Signal(signal) => {
            for (run, graph) in behaviour.iter().flat_map(|b| b.graphs()).enumerate() {
                okami_behaviour::run(graph, &RunView { world, run, set: &working.variables }, entity, signal, scratch, effects);
                out.extend(effects.drain(..).map(|e| (entity, run, Did::Effect(e))));
            }
            for kind in 0..world.blocks.rust.len() {
                if let Some(held) = working.rust(world, entity, kind) {
                    act(out, held, &|held, cx| held.hear(cx, signal));
                }
            }
        }
        Pending::Resume(run, at) => {
            if let Some(graph) = behaviour.and_then(|b| b.graphs().nth(*run)) {
                okami_behaviour::resume(graph, &RunView { world, run: *run, set: &working.variables }, entity, at, scratch, effects);
                out.extend(effects.drain(..).map(|e| (entity, *run, Did::Effect(e))));
            }
        }
        &Pending::GoOn { kind, wait, lost } => {
            if let Some(held) = working.rust(world, entity, kind) {
                act(out, held, &|held, cx| held.go_on(cx, wait, lost));
            }
        }
    }
}

impl RunBehaviours {
    /// With what behaviours' blocks do (the engine's alone by `default`).
    pub fn with_blocks(blocks: BehaviourBlocks) -> Self {
        Self { blocks, ..Self::default() }
    }
}

#[okami_block::block]
impl Block for RunBehaviours {
    fn process(&mut self, io: &Io) {
        let scratch = io.scratch();
        let step = io.read(self.step);
        let (behaviours, transforms) = (io.read(self.behaviours), io.read(self.transforms));
        let (parents, children) = (io.read(self.parents), io.read(self.children));
        let (behaviours, transforms, parents, children) =
            (behaviours.view(), transforms.view(), parents.view(), children.view());
        let (worlds, tagged, collision) = (io.read(self.worlds), io.read(self.tagged), io.read(self.collision));
        let (worlds, tagged) = (worlds.view(), tagged.view());
        let animations = io.read(self.animations);
        let animations = animations.view();
        let nav_graphs = io.read(self.nav_graphs);
        let nav_graphs = nav_graphs.view();
        let players = io.read(self.players);
        let players = players.view();
        if let Some(now) = io.receive(self.multiplayer).last() {
            self.others = now;
        }
        let world = View {
            behaviours: &behaviours,
            transforms: &transforms,
            parents: &parents,
            children: &children,
            worlds: &worlds,
            tagged: &tagged,
            animations: &animations,
            nav_graphs: &nav_graphs,
            players: &players,
            collision: &collision,
            mouse_ray: *io.read(self.mouse_ray),
            seen_through: *io.read(self.seen_through),
            blocks: &self.blocks,
            multiplayer: &self.others,
            step: *step,
        };

        // Wave 0: start, clicks, the mouse's move, keys, the signals from outside, tick, then the
        // runs whose timelines ended.
        let clicks = io.read(self.clicks);
        let collisions = io.read(self.collisions);
        let mouse_move = *io.read(self.mouse_move);
        // (Stepped again: what's pressed meanwhile waits for the next new step.)
        let again = behaviours.world().is_some_and(|w| w.is_again());
        let mut keys = BumpVec::new_in(scratch);
        if !again {
            keys.extend(io.receive(self.keys).filter(|k| k.pressed && !k.repeat).map(|k| k.key));
        }
        let typed: String = match again {
            true => String::new(),
            false => io.receive(self.text).flat_map(|t| t.text.chars().filter(|c| !c.is_control()).collect::<Vec<_>>()).collect(),
        };
        let typed: Option<Arc<str>> = (!typed.is_empty()).then(|| typed.into());
        let tick = Signal::Tick { dt: step.dt, time: step.time as f32, step: step.index };
        let mut first = Todo(BumpVec::new_in(scratch));
        let started = io.read(self.started);
        let started = started.view();
        let mut set_started = io.write(self.set_started);
        let rust = behaviours.world().into_iter().flat_map(|w| {
            let each = self.blocks.rust.iter().flat_map(move |kind| kind.entities(w));
            each.filter(move |&e| !w.is_left_out(e))
        });
        let mut all: BumpVec<Entity> = behaviours.iter().map(|(e, _)| e).chain(rust).collect_in(scratch);
        all.sort_unstable();
        all.dedup();
        for &entity in all.iter().filter(|&&e| !world.left_alone(e)) {
            let mut hears = |signal| first.push(entity, Pending::Signal(signal));
            if started.get(entity).is_none() {
                set_started.set(entity, Started);
                if world.handles(entity, &Event::Start) {
                    hears(Signal::Start);
                }
            }
            for &Click { button, origin, direction } in clicks.iter() {
                if world.handles(entity, &Event::Click(button)) {
                    hears(Signal::Click { button, origin, direction });
                }
            }
            if let Some(MouseMove { ray }) = mouse_move
                && world.handles(entity, &Event::MouseMove)
            {
                hears(Signal::MouseMove { ray });
            }
            if world.handles(entity, &Event::Collision) {
                collisions.of(entity).for_each(|other| hears(Signal::Collision { other }));
            }
            for &key in &keys {
                if world.handles(entity, &Event::Key(key)) {
                    hears(Signal::Key { key });
                }
            }
            if let Some(text) = typed.clone().filter(|_| world.handles(entity, &Event::Text)) {
                hears(Signal::Text { text });
            }
        }
        // Its behaviours taken away: any given later start.
        for (entity, _) in started.iter().filter(|(e, _)| all.binary_search(e).is_err()) {
            set_started.remove(entity);
        }
        let sent = io.read(self.sent);
        let sent = behaviours.world().into_iter().flat_map(|w| sent.iter().flat_map(|mail| mail.delivered(w)));
        let (mut entered, sent): (Vec<_>, Vec<_>) = sent.partition(|s| world.enters(s));
        if again {
            // Recorded: in `input`.
            entered.clear();
        }
        let input = io.read(self.input);
        let now = input.0.iter().filter(|s| s.wave == 0).chain(&entered).chain(&sent);
        let mut to_grids = io.write(self.to_grids);
        to_grids.clear();
        for signal in now.filter(|s| !world.is_unheard(s)) {
            to_grids.hear(signal);
            hear(&world, &BTreeMap::new(), &mut first, signal.clone());
        }
        // After what its player said, to act on it in this step.
        let ticked = all.iter().filter(|&&e| !world.left_alone(e) && world.handles(e, &Event::Tick));
        ticked.for_each(|&entity| first.push(entity, Pending::Signal(tick.clone())));
        if let Some(w) = behaviours.world().filter(|_| !self.blocks.rust.is_empty()) {
            let awaited = awaited(w);
            for (kind, of) in self.blocks.rust.iter().enumerate() {
                let due = of.due(w, step.time, &awaited).into_iter();
                for due in due.filter(|due| !world.left_alone(due.entity) && !world.is_left_out(due.entity)) {
                    first.push(due.entity, Pending::GoOn { kind, wait: due.wait, lost: due.lost });
                }
            }
        }
        let timelines = io.read(self.timelines);
        for (timeline, (animator, end)) in timelines.view().iter() {
            // Whose it was is gone: nobody waits for it, or says whose it is.
            if !behaviours.world().is_none_or(|w| w.contains(end.owner)) {
                io.write(self.despawn).despawn(timeline);
                continue;
            }
            // Its last pose was written the step it ended.
            if animator.finished() && !world.left_alone(timeline) {
                io.write(self.despawn).despawn(timeline);
                let next = match &end.then {
                    Then::Nothing => continue,
                    Then::Graph { run, resume } => Pending::Resume(*run, resume.clone()),
                    Then::Rust { behaviour, wait } => match self.blocks.rust.iter().position(|k| k.name() == behaviour) {
                        Some(kind) => Pending::GoOn { kind, wait: *wait, lost: false },
                        None => continue,
                    },
                };
                first.push(end.owner, next);
            }
        }
        let entering: BumpVec<Delivered> = input.0.iter().filter(|s| s.wave > 0).cloned().collect_in(scratch);
        if first.0.is_empty() && entering.is_empty() {
            return;
        }

        let done = waves(&world, first, &entering, &mut to_grids, &mut self.runners, scratch);
        entered.extend(done.entered);
        if let Some(frame) = behaviours.world().and_then(|w| w.frame())
            && !entered.is_empty()
        {
            io.send(self.entered, EnteredIn { frame, signals: entered });
        }
        if done.dropped > 0 && !self.warned {
            self.warned = true;
            log::warn!(
                "sim: behaviours still sent signals after {MAX_WAVES} waves in one step; {} dropped (a behaviour signalling itself forever?)",
                done.dropped
            );
        }

        // Applied in order: a later write of a field wins.
        let mut set_transforms: BumpVec<(Entity, Transform)> = BumpVec::new_in(scratch);
        let mut components: BumpVec<ComponentSets> = BumpVec::new_in(scratch);
        let mut variables: BumpVec<(Entity, Behaviour)> = BumpVec::new_in(scratch);
        let mut made: BumpVec<(Entity, Then, NewTimeline)> = BumpVec::new_in(scratch);
        let mut given = BlockWrites::default();
        let mut control = io.write(self.control);
        for (from, run, did) in done.effects {
            let effect = match did {
                Did::Effect(effect) => effect,
                Did::Set(entity, value) => {
                    match value.as_any().downcast_ref::<Transform>() {
                        Some(&all) => {
                            set_transforms.retain(|(e, _)| *e != entity);
                            set_transforms.push((entity, all));
                        }
                        None => given.components.push((entity, value)),
                    }
                    continue;
                }
                Did::Timeline { timeline, then } => {
                    made.push((from, then, timeline));
                    continue;
                }
                Did::Animate(what) => {
                    let has = |a: &Animator| match &what {
                        Animate::Play(name) | Animate::Stop(name) => a.animation_index(name).map(drop),
                        Animate::Fire(machine, _) => a.machines().iter().any(|m| *m.name == **machine).then_some(()),
                    };
                    // (No scene around it has one: nothing.)
                    if let Some((scene, ())) = world.nearest_scene(from, has) {
                        match &what {
                            Animate::Play(name) => drop(control.on(scene).play(name)),
                            Animate::Stop(name) => drop(control.on(scene).stop(name)),
                            Animate::Fire(machine, trigger) => drop(control.on(scene).fire(machine, trigger)),
                        }
                    }
                    continue;
                }
                Did::Scene(path) => {
                    given.scene = Some(path);
                    continue;
                }
                Did::Camera(camera) => {
                    given.set_camera(world.scene_of(from), camera);
                    continue;
                }
                Did::Multiplayer(asked) => {
                    given.multiplayer = Some(asked);
                    continue;
                }
                Did::Body(body, command) => {
                    io.write(self.bodies).push(body, command);
                    continue;
                }
                Did::Draw(mut drawn) => {
                    io.write(self.draw).append(&mut drawn);
                    continue;
                }
            };
            match effect {
                Effect::Set { entity, component, field, value } if &*component == "Transform" => {
                    let at = match set_transforms.iter().position(|(e, _)| *e == entity) {
                        Some(at) => at,
                        None => {
                            let start = transforms.get(entity).map(|(t,)| *t).unwrap_or_default();
                            set_transforms.push((entity, start));
                            set_transforms.len() - 1
                        }
                    };
                    let t = &mut set_transforms[at].1;
                    match (&*field, value.as_vec3()) {
                        ("translation", Some(v)) => t.translation = v,
                        ("scale", Some(v)) => t.scale = v,
                        ("rotation_degrees", Some(d)) => {
                            t.rotation = Quat::from_euler(EulerRot::XYZ, d.x.to_radians(), d.y.to_radians(), d.z.to_radians())
                        }
                        _ => {}
                    }
                }
                Effect::Set { entity, component, field, value } => {
                    match components.iter_mut().find(|(e, c, ..)| *e == entity && *c == component) {
                        Some((_, _, by, fields)) => {
                            *by = from;
                            fields.push((field, value));
                        }
                        None => components.push((entity, component, from, vec![(field, value)])),
                    }
                }
                Effect::SetVar { var, value } => {
                    let at = match variables.iter().position(|(e, _)| *e == from) {
                        Some(at) => at,
                        None => match behaviours.get(from) {
                            Some((b,)) => {
                                variables.push((from, b.clone()));
                                variables.len() - 1
                            }
                            None => continue,
                        },
                    };
                    variables[at].1.set_variable(run, var, value);
                }
                Effect::Play { animation } => match instance(&world, from) {
                    Some(i) => drop(control.on(i).play(&animation)),
                    None => drop(control.play(&animation)),
                },
                Effect::Stop { animation } => match instance(&world, from) {
                    Some(i) => drop(control.on(i).stop(&animation)),
                    None => drop(control.stop(&animation)),
                },
                Effect::Fire { machine, trigger } => match instance(&world, from) {
                    Some(i) => drop(control.on(i).fire(&machine, &trigger)),
                    None => drop(control.fire(&machine, &trigger)),
                },
                Effect::Send { .. } => {} // delivered by `waves`
                Effect::Block { op, args, resume: None } => {
                    self.blocks.act(op, &BlockContext::new(&world, from), &args, &mut given)
                }
                Effect::Block { op, args, resume: Some(resume) } => {
                    match self.blocks.timeline(op, &BlockContext::new(&world, from), &args) {
                        Some(timeline) => made.push((from, Then::Graph { run, resume }, timeline)),
                        None => log::warn!("sim: a behaviour's `{op}` made no timeline: nothing after it runs"),
                    }
                }
            }
        }
        let mut of_owner: HashMap<Entity, u32> = HashMap::new();
        for (owner, then, NewTimeline { entity, within, poses, mut sets }) in made {
            let nth = *of_owner.entry(owner).and_modify(|n| *n += 1).or_default();
            // From the world's space to its parent's.
            let scale = transforms.get(entity).map_or(Vec3::ONE, |(t,)| t.scale);
            let above = world.parent(entity).and_then(|p| world.world(p)).unwrap_or(Mat4::IDENTITY);
            let (to_local, turn_back) = (above.inverse(), above.to_scale_rotation_translation().1.inverse());
            let poses: Vec<(f32, Vec3, Quat)> = poses
                .into_iter()
                .map(|(time, at, turned)| (time, to_local.transform_point3(at), (turn_back * turned).normalize()))
                .collect();
            sets.sort_by(|a, b| a.time.total_cmp(&b.time));
            // Those of its start are given now, as it's made.
            let at_start = sets.iter().take_while(|set| set.time == 0.0).count();
            let at_start: Vec<TimelineSet> = sets.drain(..at_start).collect();
            let length = poses.last().map_or(0.0, |p| p.0);
            let timed = sets.iter().all(|set| (0.0..=length).contains(&set.time));
            let Some((animator, &(_, translation, rotation))) =
                Animator::through(entity, &poses, scale).filter(|_| timed).zip(poses.last())
            else {
                log::warn!(
                    "sim: a behaviour's timeline wasn't made, and nothing after it runs: its poses must be finite, their times increasing from 0, and what it sets within them"
                );
                continue;
            };
            for value in at_start.iter().filter_map(|set| (set.make)()) {
                io.write(self.components).set(entity, value);
            }
            let at = io.write(self.spawn).spawn();
            io.write(self.set_parents).set(at, Parent::new(within));
            io.write(self.animators).set(at, animator);
            io.write(self.made_by).set(at, SpawnedBy { by: owner, key: format!("timeline {} {nth}", step.index).into() });
            let pose = Transform { translation, rotation, scale };
            io.write(self.ends).set(at, TimelineEnd { target: entity, pose, sets: sets.into(), owner, then });
        }
        let mut store = io.write(self.set_transforms);
        for (entity, transform) in set_transforms {
            store.set(entity, transform);
        }
        let mut store = io.write(self.components);
        for (entity, component, by, fields) in components {
            let Some((behaviour,)) = behaviours.get(by) else {
                continue;
            };
            // Not an entity of its scene: skipped.
            if let Some(edit) = behaviour.edit(entity, &component, fields) {
                store.edit(entity, edit);
            }
        }
        // Once: not again when its step is.
        if let Some(scene) = given.scene.filter(|_| !again) {
            io.send(self.change_scene, ChangeScene::to(&*scene));
        }
        if let Some(asked) = given.multiplayer.filter(|_| !again) {
            io.send(self.ask, asked);
        }
        for (entity, value) in given.components {
            store.set(entity, value);
        }
        if !given.cameras.is_empty() {
            let (presented, cameras) = (io.read(self.presented), io.read(self.cameras));
            let mut store = io.write(self.set_presented);
            for (scene, camera) in given.cameras {
                if camera.is_some_and(|c| cameras.view().get(c).is_none()) {
                    log::warn!("sim: set_camera was given an entity with no Camera: nothing changes");
                    continue;
                }
                let now: Option<Entity> = camera;
                for (old, _) in presented.view().in_scene(scene).filter(|(e, _)| Some(*e) != now) {
                    store.remove(old);
                }
                if let Some(camera) = now {
                    store.set(camera, Presented);
                }
            }
        }
        for (entity, held) in done.working.into_iter().flat_map(|(e, w)| w.rust.into_values().map(move |held| (e, held))) {
            held.keep(entity, &mut store);
        }
        let mut store = io.write(self.set_behaviours);
        for (entity, behaviour) in variables {
            store.set(entity, behaviour);
        }
    }
}

/// The scene instance `entity`'s behaviour belongs to. None only for a
/// scene's entities made without one: then every instance hears it.
fn instance(world: &View<'_>, entity: Entity) -> Option<Entity> {
    world.behaviours.get(entity)?.0.instance()
}
