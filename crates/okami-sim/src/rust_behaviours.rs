//! Behaviours written in Rust (docs/design/rust-behaviours.md): a component
//! whose functions hear what a graph's events do, run by
//! [`RunBehaviours`](crate::RunBehaviours) in the same waves.
//!
//! - [`RustBehaviour`] is what `#[behaviour]` writes for one, [`Cx`] what its
//!   functions read and act through.
//! - A function that waits was cut into parts by the macro: what's left of it
//!   is one of [`RustBehaviour::Parts`], plain data, kept with what it waits
//!   for in a [`Waits`] component beside the behaviour. So a snapshot has it,
//!   a step gone back to finds it as it was, and others playing are sent it.
//! - `Of` runs one type of them for `RunBehaviours`, which knows them only as
//!   `Kind`s.

use std::{
    any::Any,
    collections::{BTreeMap, HashSet},
    marker::PhantomData,
    ops::Deref,
    sync::{Arc, RwLock},
};

use glam::{IVec2, IVec3, Quat, Vec2, Vec3, Vec4};
use okami_behaviour::{Button, Effect, Event, Key, Signal, SignalName, Value};
use okami_ecs::{Component, DynamicStore, DynamicValue, Entity, World};
use okami_visual::{DebugDraw, SceneDraw};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{BodyCommand, Click, MultiplayerRequest, SignalMail, SimStep, behaviour_blocks::{BlockContext, NewTimeline}, behaviours::TimelineEnd};

/// What a behaviour can keep: a field of its struct, or a variable needed after a wait.
///
/// It's copied, gone back to and sent to others playing with the rest of the
/// game's state, so it's plain data. For a type of the game's own that refers
/// to no entity: `impl Keep for Paint {}`.
#[diagnostic::on_unimplemented(
    message = "a behaviour can't keep a `{Self}`",
    label = "kept by a behaviour: in a field, or for after a wait",
    note = "if it's plain data (`Clone`, `Serialize`, `Deserialize`), say so: `impl okami_sim::Keep for {Self} {{}}`"
)]
pub trait Keep: Clone + Serialize + DeserializeOwned + Send + Sync + 'static {
    /// [`Component::map_entities`]: for a type that refers to entities.
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        let _ = map;
    }
}

macro_rules! keep {
    ($($ty:ty),*) => { $(impl Keep for $ty {})* };
}
keep!((), bool, u8, u16, u32, u64, usize, i8, i16, i32, i64, isize, f32, f64, char, String, Arc<str>, Vec2, Vec3, Vec4, Quat, IVec2, IVec3, Button, Click);

impl Keep for Entity {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        *self = map(*self);
    }
}

impl Keep for Sender {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.0 = map(self.0);
    }
}

impl Keep for Value<Entity> {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        *self = std::mem::take(self).map_entity(map);
    }
}

impl<T: Keep> Keep for Option<T> {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.iter_mut().for_each(|x| x.map_entities(map));
    }
}

impl<T: Keep> Keep for Vec<T> {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.iter_mut().for_each(|x| x.map_entities(map));
    }
}

impl<A: Keep, B: Keep> Keep for (A, B) {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.0.map_entities(map);
        self.1.map_entities(map);
    }
}

/// What a behaviour's function asks for, or a wait for a signal gives: read
/// from what was heard. If it isn't there, or is of another type, the function
/// isn't called, and the wait goes on.
///
/// - a signal's value: `bool`, `f32`, `Vec3`, `Entity`, `Arc<str>`, or `Value<Entity>`, whatever it is;
/// - who sent it: [`Sender`];
/// - `#[on(click)]`: [`Click`]; `#[on(mouse_move)]`: `Option<(Vec3, Vec3)>`, the ray through the mouse;
/// - `#[on(key)]`: [`Key`]; `#[on(text)]`: `Arc<str>`;
/// - `#[on(collision)]`: [`Collided`].
#[diagnostic::on_unimplemented(
    message = "nothing a behaviour hears gives a `{Self}`",
    note = "a signal's value is a `bool`, `f32`, `Vec3`, `Entity`, `Arc<str>` or `Value<Entity>`; who sent it, a `Sender`; and see `okami_sim::FromSignal`"
)]
pub trait FromSignal: Sized {
    fn from_signal(signal: &Signal<Entity>) -> Option<Self>;
}

/// Who sent a signal (none for a controller's: a function asking for it doesn't hear those).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sender(pub Entity);

/// Those of a signal's value, by what reads each.
macro_rules! from_value {
    ($($ty:ty: $read:expr),* $(,)?) => { $(
        impl FromSignal for $ty {
            fn from_signal(signal: &Signal<Entity>) -> Option<Self> {
                let read: fn(&Value<Entity>) -> Option<Self> = $read;
                match signal {
                    Signal::Named { value, .. } => read(value),
                    _ => None,
                }
            }
        }
    )* };
}
from_value! {
    bool: |v| v.as_bool(),
    f32: |v| v.as_number(),
    Vec3: |v| v.as_vec3(),
    Entity: |v| v.as_entity(),
    Value<Entity>: |v| Some(v.clone()),
}

impl FromSignal for () {
    fn from_signal(_: &Signal<Entity>) -> Option<Self> {
        Some(())
    }
}

impl FromSignal for Arc<str> {
    fn from_signal(signal: &Signal<Entity>) -> Option<Self> {
        match signal {
            Signal::Named { value, .. } => value.as_text().cloned(),
            Signal::Text { text } => Some(text.clone()),
            _ => None,
        }
    }
}

impl FromSignal for Sender {
    fn from_signal(signal: &Signal<Entity>) -> Option<Self> {
        match signal {
            Signal::Named { from, .. } => from.map(Sender),
            _ => None,
        }
    }
}

/// Who an entity began to touch (`#[on(collision)]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collided(pub Entity);

impl FromSignal for Collided {
    fn from_signal(signal: &Signal<Entity>) -> Option<Self> {
        match *signal {
            Signal::Collision { other } => Some(Self(other)),
            _ => None,
        }
    }
}

impl FromSignal for Click {
    fn from_signal(signal: &Signal<Entity>) -> Option<Self> {
        match *signal {
            Signal::Click { button, origin, direction } => Some(Self { button, origin, direction }),
            _ => None,
        }
    }
}

impl FromSignal for Key {
    fn from_signal(signal: &Signal<Entity>) -> Option<Self> {
        match *signal {
            Signal::Key { key } => Some(key),
            _ => None,
        }
    }
}

impl FromSignal for Option<(Vec3, Vec3)> {
    fn from_signal(signal: &Signal<Entity>) -> Option<Self> {
        match *signal {
            Signal::MouseMove { ray } => Some(ray),
            _ => None,
        }
    }
}

/// Both, from the same signal.
impl<A: FromSignal, B: FromSignal> FromSignal for (A, B) {
    fn from_signal(signal: &Signal<Entity>) -> Option<Self> {
        A::from_signal(signal).zip(B::from_signal(signal))
    }
}

/// What `#[behaviour]` writes for a behaviour's struct.
pub trait BehaviourData: Component {
    /// Its `#[state]` fields: what it remembers, not what a scene gives it. Editors don't show them.
    const STATE: &'static [&'static str];
    /// Its `#[range(0.0..=1.0)]` and `#[color]` fields: how editors show them (the Timeline's curves).
    const MARKS: &'static [(&'static str, okami_ecs::FieldMark)];
    /// Its doc comment: an editor's tip.
    const DOC: &'static str;
}

/// A behaviour written in Rust: what `#[behaviour]` writes for its struct and its `impl`.
#[diagnostic::on_unimplemented(message = "`{Self}` isn't a behaviour", note = "put `#[behaviour]` on its struct and on its `impl`")]
pub trait RustBehaviour: BehaviourData + PartialEq + Default + Serialize + DeserializeOwned {
    /// The rest of a function that waits: which part is next, and what it needs.
    type Parts: Keep;

    fn handles(event: &Event) -> bool;
    /// Call the functions that hear `signal`.
    fn hear(&mut self, cx: &mut Cx<'_>, signal: &Signal<Entity>);
    /// Go on from `part`, `signal` being what it waited for. `false`: it isn't; nothing was done.
    fn resume(&mut self, cx: &mut Cx<'_>, part: Self::Parts, signal: &Signal<Entity>) -> bool;
}

/// What a behaviour reads and acts through.
///
/// It reads the world as it was when the step began ([`BlockContext`]: all of
/// its functions are here too). What it does lands at the end of the step, but a signal,
/// which is heard in the step's next wave. The behaviour's own fields change at once.
pub struct Cx<'a> {
    world: BlockContext<'a>,
    step: SimStep,
    pub(crate) did: Vec<Did>,
    /// What it draws for this step.
    pub(crate) drawn: DebugDraw,
    /// What began to wait since the behaviour was called.
    parked: Vec<Parked>,
}

/// Something a behaviour did, for [`RunBehaviours`](crate::RunBehaviours) to do.
pub(crate) enum Did {
    /// A graph's, or a signal sent.
    Effect(Effect<Entity>),
    Set(Entity, Box<dyn DynamicValue>),
    Timeline { timeline: NewTimeline, then: Then },
    Animate(Animate),
    Scene(Arc<str>),
    /// Seen through this camera (none: the scene's own).
    Camera(Option<Entity>),
    Multiplayer(MultiplayerRequest),
    /// To the body solver, which carries it out this step.
    Body(Entity, BodyCommand),
    Draw(DebugDraw),
}

/// To the nearest scene having it, from the behaviour's outwards.
pub(crate) enum Animate {
    Play(Arc<str>),
    Stop(Arc<str>),
    Fire(Arc<str>, Arc<str>),
}

/// Who waits for a timeline's end.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Then {
    /// Nobody.
    Nothing,
    /// A graph: which of the entity's, and where it goes on.
    Graph { run: usize, resume: okami_behaviour::Resume<Entity> },
    /// A behaviour in Rust, by its registered name, and which of its [`Waits`].
    Rust { behaviour: Arc<str>, wait: u32 },
}

struct Parked {
    until: ParkedUntil,
    part: Box<dyn Any + Send>,
}

enum ParkedUntil {
    Time(f64),
    Signal(Arc<str>),
    /// The timeline it made, by its place in `did`.
    Timeline(usize),
}

impl<'a> Deref for Cx<'a> {
    type Target = BlockContext<'a>;

    fn deref(&self) -> &BlockContext<'a> {
        &self.world
    }
}

impl<'a> Cx<'a> {
    pub(crate) fn new(world: BlockContext<'a>, step: SimStep) -> Self {
        Self { world, step, did: Vec::new(), drawn: DebugDraw::default(), parked: Vec::new() }
    }

    /// How long the step is, in seconds.
    pub fn dt(&self) -> f32 {
        self.step.dt
    }

    /// The scene's time, in seconds.
    pub fn time(&self) -> f64 {
        self.step.time
    }

    /// Give `entity` this component: added, or replacing the one it has.
    pub fn set<T: Component>(&mut self, entity: Entity, component: T) {
        self.did.push(Did::Set(entity, Box::new(component)));
    }

    /// Send `entity` a signal, with no value.
    pub fn send(&mut self, entity: Entity, signal: impl Into<SignalName>) {
        self.send_value(entity, signal, Value::None);
    }

    /// Send `entity` a signal with a value.
    pub fn send_value(&mut self, to: Entity, signal: impl Into<SignalName>, value: Value<Entity>) {
        let signal: SignalName = signal.into();
        self.did.push(Did::Effect(Effect::Send { to, signal: signal.into(), value }));
    }

    /// Change the velocity of `body` (a [`KinematicBody`](crate::KinematicBody)) by `change`: it's moved by it
    /// in this step already. Everybody's changes add up, so to have it go at `want`, ask for what it
    /// lacks: `want - body.velocity`.
    pub fn add_velocity(&mut self, body: Entity, change: Vec3) {
        if change != Vec3::ZERO {
            self.did.push(Did::Body(body, BodyCommand::AddVelocity(change)));
        }
    }

    /// Put `body` (a [`KinematicBody`](crate::KinematicBody)) at `to`, in its parent's space, in this step,
    /// instead of moving it. Its velocity stays.
    pub fn teleport(&mut self, body: Entity, to: Vec3) {
        self.did.push(Did::Body(body, BodyCommand::Teleport(to)));
    }

    /// Paint `cell` of the grid on `grid` (z 0 on a pixel grid) with the brush numbered `id` in its
    /// [`BrushSets`](crate::brush::BrushSets), 0 to erase ([`SignalMail::paint`]).
    pub fn paint(&mut self, grid: Entity, cell: IVec3, id: u32) {
        let SignalMail { signal, value, .. } = SignalMail::paint(grid, cell, id, self.me());
        self.send_value(grid, signal, value);
    }

    /// To draw lines, points and text in this entity's scene, for this step only.
    pub fn draw(&mut self) -> &mut SceneDraw {
        let scene = self.scene_of(self.me());
        self.drawn.scene(scene)
    }

    /// Make a timeline: it plays from the next step. `.await` it to go on once it's over.
    pub fn play(&mut self, timeline: NewTimeline) -> Playing {
        self.did.push(Did::Timeline { timeline, then: Then::Nothing });
        Playing(self.did.len() - 1)
    }

    /// `.await` it to go on `seconds` later; at the soonest, in the next step.
    pub fn wait(&self, seconds: f32) -> Later {
        Later(self.step.time + f64::from(seconds))
    }

    /// `.await` it to go on when this entity hears `signal`: `let by: Entity = cx.signal(Signal::Close).await;`,
    /// its value ([`FromSignal`]). One without that is let by, and the wait goes on.
    pub fn signal(&self, signal: impl Into<SignalName>) -> Heard {
        Heard(signal.into().into())
    }

    /// Play the scene's animation `name`.
    pub fn play_animation(&mut self, name: &str) {
        self.did.push(Did::Animate(Animate::Play(name.into())));
    }

    /// Stop it.
    pub fn stop_animation(&mut self, name: &str) {
        self.did.push(Did::Animate(Animate::Stop(name.into())));
    }

    /// Fire a trigger of the scene's state machine `machine`.
    pub fn fire(&mut self, machine: &str, trigger: &str) {
        self.did.push(Did::Animate(Animate::Fire(machine.into(), trigger.into())));
    }

    /// Play another scene instead of this one, by its content path.
    pub fn load_scene(&mut self, path: &str) {
        self.did.push(Did::Scene(path.into()));
    }

    /// Show the game through the `Camera` of `camera` from now on, instead of the scene's own; `None`:
    /// through the scene's own again. On this program's screen only, when several play.
    pub fn set_camera(&mut self, camera: Option<Entity>) {
        self.did.push(Did::Camera(camera));
    }

    /// Host a game, join one, or play alone from now on.
    pub fn ask_multiplayer(&mut self, request: MultiplayerRequest) {
        self.did.push(Did::Multiplayer(request));
    }
}

/// What can be `.await`ed in a behaviour: it gives a `T`.
#[diagnostic::on_unimplemented(
    message = "a behaviour can't wait for this, or it doesn't give a `{T}`",
    note = "`.await` one of `cx.wait(seconds)`, `cx.play(timeline)`, which give nothing, or `cx.signal(signal)`, which gives the signal's value or a `Sender`"
)]
pub trait Until<T>: Sized {
    /// Go on with `part`, one of the behaviour's [`Parts`](RustBehaviour::Parts), when it's there.
    fn wait<P: Keep>(self, cx: &mut Cx<'_>, part: P);
}

/// [`Cx::play`]'s timeline.
#[must_use = "`.await` it to go on once it's over; or `let _ =`, to go on now"]
pub struct Playing(usize);

/// [`Cx::wait`]'s time.
#[must_use = "a wait does nothing until it's `.await`ed"]
pub struct Later(f64);

/// [`Cx::signal`]'s signal.
#[must_use = "a wait does nothing until it's `.await`ed"]
pub struct Heard(Arc<str>);

impl Until<()> for Playing {
    fn wait<P: Keep>(self, cx: &mut Cx<'_>, part: P) {
        cx.parked.push(Parked { until: ParkedUntil::Timeline(self.0), part: Box::new(part) });
    }
}

impl Until<()> for Later {
    fn wait<P: Keep>(self, cx: &mut Cx<'_>, part: P) {
        cx.parked.push(Parked { until: ParkedUntil::Time(self.0), part: Box::new(part) });
    }
}

impl<T: FromSignal> Until<T> for Heard {
    fn wait<P: Keep>(self, cx: &mut Cx<'_>, part: P) {
        cx.parked.push(Parked { until: ParkedUntil::Signal(self.0), part: Box::new(part) });
    }
}

/// Beside a behaviour: its functions that wait. `P`: its [`RustBehaviour::Parts`].
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Waits<P> {
    /// The next one's number.
    next: u32,
    all: Vec<Wait<P>>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Wait<P> {
    id: u32,
    until: WaitsFor,
    part: P,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
enum WaitsFor {
    /// The scene's time, in seconds.
    Time(f64),
    Signal(Arc<str>),
    /// The one whose [`TimelineEnd`] names this wait.
    Timeline,
}

impl<P: Keep> Component for Waits<P> {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.all.iter_mut().for_each(|wait| wait.part.map_entities(map));
    }
}

/// A wait that's over: whose, which, and whether for nothing (its timeline was called off).
pub(crate) struct Due {
    pub entity: Entity,
    pub wait: u32,
    pub lost: bool,
}

/// How far a step's time may be from the one waited for: what adding up steps rounds off.
const ROUNDING: f64 = 1e-4;

/// The timelines there are that behaviours in Rust wait for: whose, the behaviour, the wait.
pub(crate) type Awaited<'a> = HashSet<(Entity, &'a str, u32)>;

pub(crate) fn awaited(world: &World) -> Awaited<'_> {
    let ends = world.storage::<TimelineEnd>().into_iter().flat_map(|all| all.iter());
    ends.filter_map(|(_, end)| match &end.then {
        Then::Rust { behaviour, wait } => Some((end.owner, &**behaviour, *wait)),
        _ => None,
    })
    .collect()
}

/// One type of behaviour, as [`RunBehaviours`](crate::RunBehaviours) knows it.
pub(crate) trait Kind: Send + Sync {
    fn name(&self) -> &Arc<str>;
    fn entities(&self, world: &World) -> Vec<Entity>;
    fn has(&self, world: &World, entity: Entity) -> bool;
    fn handles(&self, event: &Event) -> bool;
    /// Whether `entity` waits for a signal called `name`, as the step began.
    fn waits_for(&self, world: &World, entity: Entity, name: &str) -> bool;
    /// The waits that are over at `time`; not those whose timeline ended.
    fn due(&self, world: &World, time: f64, awaited: &Awaited<'_>) -> Vec<Due>;
    /// `entity`'s, to run in this step.
    fn hold(&self, world: &World, entity: Entity) -> Option<Box<dyn Held>>;
}

/// One entity's behaviour through a step's waves, changing as it runs.
pub(crate) trait Held: Send {
    /// What waits for it goes on, then the functions that hear it are called.
    fn hear(&mut self, cx: &mut Cx<'_>, signal: &Signal<Entity>);
    /// A wait is over.
    fn go_on(&mut self, cx: &mut Cx<'_>, wait: u32, lost: bool);
    fn waits_for(&self, name: &str) -> bool;
    /// Write what changed.
    fn keep(self: Box<Self>, entity: Entity, store: &mut DynamicStore);
}

pub(crate) struct Of<T> {
    name: Arc<str>,
    of: PhantomData<fn() -> T>,
}

impl<T: RustBehaviour> Of<T> {
    pub fn new(name: &str) -> Self {
        Self { name: name.into(), of: PhantomData }
    }
}

impl<T: RustBehaviour> Kind for Of<T> {
    fn name(&self) -> &Arc<str> {
        &self.name
    }

    fn entities(&self, world: &World) -> Vec<Entity> {
        world.storage::<T>().map_or_else(Vec::new, |all| all.entities().to_vec())
    }

    fn has(&self, world: &World, entity: Entity) -> bool {
        world.get::<T>(entity).is_some()
    }

    fn handles(&self, event: &Event) -> bool {
        T::handles(event)
    }

    fn waits_for(&self, world: &World, entity: Entity, name: &str) -> bool {
        world.get::<T>(entity).is_some() && world.get::<Waits<T::Parts>>(entity).is_some_and(|waits| waits.has_signal(name))
    }

    fn due(&self, world: &World, time: f64, awaited: &Awaited<'_>) -> Vec<Due> {
        let all = world.storage::<Waits<T::Parts>>().into_iter().flat_map(|all| all.iter());
        let each = all.flat_map(|(entity, waits)| waits.all.iter().map(move |wait| (entity, wait)));
        each.filter_map(|(entity, Wait { id, until, .. })| {
            let lost = *until == WaitsFor::Timeline && !awaited.contains(&(entity, &*self.name, *id));
            let over = matches!(until, WaitsFor::Time(at) if time + ROUNDING >= *at);
            (lost || over).then_some(Due { entity, wait: *id, lost })
        })
        .collect()
    }

    fn hold(&self, world: &World, entity: Entity) -> Option<Box<dyn Held>> {
        let value = world.get::<T>(entity)?.clone();
        let waits = world.get::<Waits<T::Parts>>(entity).cloned().unwrap_or(Waits { next: 0, all: Vec::new() });
        Some(Box::new(Running { name: self.name.clone(), was: value.clone(), value, waits, waits_changed: false }))
    }
}

impl<P> Waits<P> {
    fn has_signal(&self, name: &str) -> bool {
        self.all.iter().any(|wait| matches!(&wait.until, WaitsFor::Signal(signal) if **signal == *name))
    }
}

struct Running<T: RustBehaviour> {
    name: Arc<str>,
    value: T,
    was: T,
    waits: Waits<T::Parts>,
    waits_changed: bool,
}

impl<T: RustBehaviour> Running<T> {
    fn resume(&mut self, cx: &mut Cx<'_>, wait: u32, signal: &Signal<Entity>) {
        let Some(at) = self.waits.all.iter().position(|w| w.id == wait) else { return };
        let part = self.waits.all[at].part.clone();
        if self.value.resume(cx, part, signal) {
            self.waits.all.remove(at);
            self.waits_changed = true;
        }
        self.park(cx);
    }

    /// Keep what began to wait.
    fn park(&mut self, cx: &mut Cx<'_>) {
        for Parked { until, part } in std::mem::take(&mut cx.parked) {
            // (Always its own: only its functions wait through this `cx`.)
            let Ok(part) = part.downcast::<T::Parts>() else { continue };
            let id = self.waits.next;
            self.waits.next = id.wrapping_add(1);
            let until = match until {
                ParkedUntil::Time(at) => WaitsFor::Time(at),
                ParkedUntil::Signal(name) => WaitsFor::Signal(name),
                ParkedUntil::Timeline(at) => {
                    if let Some(Did::Timeline { then, .. }) = cx.did.get_mut(at) {
                        *then = Then::Rust { behaviour: self.name.clone(), wait: id };
                    }
                    WaitsFor::Timeline
                }
            };
            self.waits.all.push(Wait { id, until, part: *part });
            self.waits_changed = true;
        }
    }
}

impl<T: RustBehaviour> Held for Running<T> {
    fn hear(&mut self, cx: &mut Cx<'_>, signal: &Signal<Entity>) {
        if let Signal::Named { name, .. } = signal {
            // Those there are now: one that begins to wait here waits for the next.
            let waiting = self.waits.all.iter().filter(|w| matches!(&w.until, WaitsFor::Signal(of) if of == name));
            for wait in waiting.map(|w| w.id).collect::<Vec<_>>() {
                self.resume(cx, wait, signal);
            }
        }
        self.value.hear(cx, signal);
        self.park(cx);
    }

    fn go_on(&mut self, cx: &mut Cx<'_>, wait: u32, lost: bool) {
        if lost {
            self.waits.all.retain(|w| w.id != wait);
            self.waits_changed = true;
        } else {
            self.resume(cx, wait, &Signal::Start);
        }
    }

    fn waits_for(&self, name: &str) -> bool {
        self.waits.has_signal(name)
    }

    fn keep(self: Box<Self>, entity: Entity, store: &mut DynamicStore) {
        if self.value != self.was {
            store.set(entity, Box::new(self.value));
        }
        if self.waits_changed {
            store.set(entity, Box::new(self.waits));
        }
    }
}

/// What an editor is told of a behaviour in Rust ([`registered_behaviours`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BehaviourInfo {
    /// Its struct's doc comment.
    pub doc: &'static str,
    /// Its struct's full path, to open its code by.
    pub type_name: &'static str,
}

/// The behaviours registered, by name.
static REGISTERED: RwLock<BTreeMap<String, BehaviourInfo>> = RwLock::new(BTreeMap::new());

/// Every behaviour in Rust the program's game has ([`Game::behaviour`](crate::Game::behaviour)), by
/// name: what an editor offers an entity.
pub fn registered_behaviours() -> BTreeMap<String, BehaviourInfo> {
    REGISTERED.read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Register `T` as `name`, for scene files, editors and others playing.
pub(crate) fn register<T: RustBehaviour>(name: &str) -> Result<(), okami_ecs::ComponentError> {
    let mut registry = okami_ecs::ComponentRegistry::global().write().unwrap_or_else(|p| p.into_inner());
    registry.add_with_defaults::<T>(name)?;
    registry.set_tool_fields(name, T::STATE)?;
    for &(field, mark) in T::MARKS {
        registry.set_mark(name, field, mark)?;
    }
    registry.set_icon(name, "symbol-event")?; // as every behaviour is shown
    registry.add_state::<Waits<T::Parts>>(&format!("{name} waits"))?;
    let info = BehaviourInfo { doc: T::DOC, type_name: std::any::type_name::<T>() };
    REGISTERED.write().unwrap_or_else(|p| p.into_inner()).insert(name.into(), info);
    Ok(())
}
