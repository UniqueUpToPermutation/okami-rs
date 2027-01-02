//! What a scene's shared entities are ([`Server`](crate::Server)), as bytes: written by
//! the host ([`StateWriter`]), read into a client's world ([`StateReader`]). See
//! docs/design/multiplayer.md §4.
//!
//! **What's in it.** Both programs made the scene from the same file, so what's still as
//! it was made isn't written. What is: each component written since, or taken away;
//! every entity made since; which of the file's are gone.
//!
//! **Until it's there.** The host knows in which tick each of those last changed
//! ([`SceneChanges`]), and a client says which state it has. It's sent what has changed since
//! that one ([`SceneChanges::since`]), so each change again and again until the client has it, and then no
//! more. Any may be lost. One that has none yet is sent all of it.
//!
//! **What runs on by itself** (an animation, a timeline, a state machine's time in its state) hasn't changed: a
//! client moves it on as many ticks. It's sent when something else happens to it.
//!
//! **What an animation or a timeline writes** isn't sent either: once, that it's that one's to say, and a
//! client works out the same. The host does too, and says what a component is wherever that's not
//! what it comes to.
//!
//! **Which components.** The registered ones ([`ComponentRegistry`]): those scene files
//! can hold ([`add`](ComponentRegistry::add)), and those made while playing
//! ([`add_state`](ComponentRegistry::add_state)). Any other is each program's own.
//!
//! **Which entity is which.** An [`Entity`] means nothing in another process, so each is
//! called by where it's from ([`SharedName`]).

use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use okami_asset::{Transform, import::LoadContext};

use crate::{
    Animator, Component, ComponentRegistry, DynamicValue, Entity, Jump, Parent, PrefabIndex, Role, SpawnedBy, World,
    animation::{MadeThrough, SentAnimator},
    registry::SentType,
    wire::{Reader, put_bytes, put_number, put_value},
};

/// What the host calls it: on a client, on an entity the host made while playing. How
/// the next state finds it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HostsEntity(u64);

impl Component for HostsEntity {}

/// A shared entity's name in every program playing its scene ([`World::shared_name`],
/// [`SharedNames`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum SharedName {
    /// The scene's root.
    Root,
    /// The `.1`th entity of the scene file placed on `.0` ([`PrefabIndex`]).
    Placed(Box<SharedName>, u32),
    /// Made by `.0`'s components, in each program by itself ([`Component::made_from`]).
    Made(Box<SharedName>, String),
    /// Made by the host while playing: its number there.
    Spawned(u64),
    /// Made while playing by what `.0` did, and which of those it is ([`SpawnedBy`]).
    By(Box<SharedName>, String),
}

impl SharedName {
    fn of(world: &World, root: Entity, entity: Entity) -> Option<Self> {
        if entity == root {
            return Some(Self::Root);
        }
        if let Some(index) = world.get::<PrefabIndex>(entity).filter(|index| index.instance != entity) {
            return Some(Self::Placed(Box::new(Self::of(world, root, index.instance)?), index.index));
        }
        if let Some(spawned) = world.get::<SpawnedBy>(entity).filter(|s| world.get::<SpawnedBy>(s.by).is_none()) {
            let by = Some(spawned.by).filter(|&by| world.contains(by))?;
            return Some(Self::By(Box::new(Self::of(world, root, by)?), spawned.key.to_string()));
        }
        if let Some((by, key)) = world.made_from(entity) {
            return Some(Self::Made(Box::new(Self::of(world, root, by)?), key));
        }
        if let Some(&HostsEntity(number)) = world.get(entity) {
            return Some(Self::Spawned(number));
        }
        // (A client's own has no name the host knows.)
        let hosts = !matches!(world.role(), Role::Client { .. });
        (hosts && world.contains(entity) && !world.is_local(entity)).then(|| Self::Spawned(entity.to_bits()))
    }

    /// From a scene file: it's in every program unless it's said to be gone.
    fn is_of_file(&self) -> bool {
        matches!(self, Self::Root | Self::Placed(..))
    }

    /// Made while playing: who hasn't got it is told to make it.
    fn is_spawned(&self) -> bool {
        matches!(self, Self::Spawned(_) | Self::By(..))
    }

    fn put(&self, out: &mut Vec<u8>) {
        match self {
            Self::Root => out.push(0),
            Self::Placed(on, index) => {
                out.push(1);
                on.put(out);
                put_number(out, u64::from(*index));
            }
            Self::Made(by, key) => {
                out.push(2);
                by.put(out);
                put_bytes(out, key.as_bytes());
            }
            Self::Spawned(number) => {
                out.push(3);
                put_number(out, *number);
            }
            Self::By(by, key) => {
                out.push(4);
                by.put(out);
                put_bytes(out, key.as_bytes());
            }
        }
    }

    fn read(r: &mut Reader<'_>) -> Option<Self> {
        Self::read_in(r, 64)
    }

    fn read_in(r: &mut Reader<'_>, deeper: u32) -> Option<Self> {
        let deeper = deeper.checked_sub(1)?;
        Some(match r.byte()? {
            0 => Self::Root,
            1 => Self::Placed(Box::new(Self::read_in(r, deeper)?), u32::try_from(r.number()?).ok()?),
            2 => Self::Made(Box::new(Self::read_in(r, deeper)?), r.text()?.to_owned()),
            3 => Self::Spawned(r.number()?),
            4 => Self::By(Box::new(Self::read_in(r, deeper)?), r.text()?.to_owned()),
            _ => return None,
        })
    }
}

/// What's said of a component.
#[derive(Debug, Clone, PartialEq)]
enum Is {
    /// As [`component`] writes it.
    This(Arc<[u8]>),
    /// What the animator called this makes of it.
    AsMadeBy(Arc<SharedName>),
}

/// One component of one entity, as it was last written.
struct Written {
    /// Which write of it that is ([`World::stamp`]); `None`: it has none.
    stamp: Option<u64>,
    /// `None`: it's as the scene was made with, so it isn't sent.
    is: Option<Is>,
    /// The tick it became that in (or began to run on from there).
    changed: u64,
    /// The entity is switched off, so it doesn't run on.
    off: bool,
}

/// What an entity that something was said of is called.
struct Called {
    name: SharedName,
    /// Its name and, if the other end has to make it, where: as sent.
    bytes: Arc<[u8]>,
    /// The tick it became that in.
    changed: u64,
}

/// How long it's remembered that something made while playing is gone, in ticks. Who
/// has an older state gets a whole one.
const REMEMBERED: u64 = 600;

/// Writes a scene's state, step after step.
#[derive(Default)]
pub struct StateWriter {
    types: Vec<SentType>,
    root: Option<Entity>,
    /// The shared entities the scene was made with, and their names, to say so
    /// when one is gone.
    made_with: HashMap<Entity, Option<SharedName>>,
    /// Kept so that only what's changed is written again.
    written: HashMap<(Entity, usize), Written>,
    called: HashMap<Entity, Called>,
    /// What's gone, and since which tick.
    gone: Arc<Vec<(u64, SharedName)>>,
    /// What went up to this tick may not be in it any more.
    forgotten: Option<u64>,
    /// Types it was said of that they can't be sent.
    warned: HashSet<TypeId>,
}

/// A scene as it is after a tick, and since when each thing is as it is: what
/// [`StateWriter::write`] makes, to send each client what it hasn't got ([`since`](Self::since)).
#[derive(Debug, Clone)]
pub struct SceneChanges {
    tick: u64,
    dt: f32,
    gone: Arc<Vec<(u64, SharedName)>>,
    forgotten: Option<u64>,
    entities: Vec<EntityChanges>,
}

#[derive(Debug, Clone)]
struct EntityChanges {
    /// [`Called::bytes`].
    called: Arc<[u8]>,
    /// The other end has to make it: when that last changed.
    spawned: Option<u64>,
    /// By the type's place in [`ComponentRegistry::sent`], each with the tick it changed in.
    components: Vec<(usize, u64, Is)>,
}

impl SceneChanges {
    /// The tick it's after.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// What a client that has the state of tick `has` hasn't got (`None`: it has none, or not of
    /// this scene), for its [`StateReader`].
    pub fn since(&self, has: Option<u64>) -> Vec<u8> {
        let has = has.filter(|&has| has <= self.tick && self.forgotten.is_none_or(|forgotten| forgotten <= has));
        let new = |changed: u64| has.is_none_or(|has| changed > has);
        let mut out = Vec::new();
        put_number(&mut out, self.tick);
        put_number(&mut out, has.map_or(0, |has| has + 1));
        out.extend(self.dt.to_le_bytes());
        // (Who has nothing needn't hear that what it never heard of is gone.)
        let gone = self.gone.iter().filter(|(at, name)| new(*at) && (has.is_some() || name.is_of_file()));
        put_number(&mut out, gone.clone().count() as u64);
        gone.for_each(|(_, name)| name.put(&mut out));
        for entity in &self.entities {
            let components = entity.components.iter().filter(|(_, changed, _)| new(*changed));
            let count = components.clone().count();
            if count == 0 && !entity.spawned.is_some_and(new) {
                continue;
            }
            out.extend_from_slice(&entity.called);
            put_number(&mut out, count as u64);
            for (i, _, is) in components {
                // The lowest bit: which of the two.
                let made = matches!(is, Is::AsMadeBy(_));
                put_number(&mut out, *i as u64 * 2 + u64::from(made));
                match is {
                    Is::This(bytes) => put_bytes(&mut out, bytes),
                    Is::AsMadeBy(animator) => animator.put(&mut out),
                }
            }
        }
        out
    }
}

impl StateWriter {
    /// Take note of the scene on `root` as it's made. To be called in the first step it's
    /// there in, before anything changes it, and in any later one (which does nothing):
    /// what's written is what has changed since.
    pub fn follow(&mut self, world: &World, root: Entity) {
        if self.root == Some(root) {
            return;
        }
        *self = Self { types: ComponentRegistry::sent(), root: Some(root), ..Self::default() };
        for entity in shared(world, root) {
            self.as_made(world, entity, SharedName::of(world, root, entity));
        }
    }

    /// What `entity` is like now is what the other end makes by itself: only what changes from
    /// here on is written. `name`: to say so once it's gone.
    fn as_made(&mut self, world: &World, entity: Entity, name: Option<SharedName>) {
        self.made_with.insert(entity, name);
        for (i, sent) in self.types.iter().enumerate() {
            if let Some(stamp) = world.stamp(entity, sent.component) {
                self.written.insert((entity, i), Written { stamp: Some(stamp), is: None, changed: 0, off: false });
            }
        }
    }

    /// The scene as it is after tick `tick`, each being `dt` seconds. (Nothing's in it if none is
    /// [followed](Self::follow).) To be called in every step: what's made from another's
    /// components ([`Component::made_from`]) is written once it's no longer as it was in the first.
    pub fn write(&mut self, world: &World, tick: u64, dt: f32) -> SceneChanges {
        let mut entities = Vec::new();
        if let Some(root) = self.root.filter(|&root| world.contains(root)) {
            self.forget(world, tick);
            // The root is local, but for what goes with the step (the scene's clock).
            entities.extend(self.entity(world, root, root, tick, dt, &Made::new()));
            // The animators first: what's said of others goes by them.
            let (animators, others): (Vec<Entity>, Vec<Entity>) = shared(world, root).partition(|&e| world.get::<Animator>(e).is_some());
            let mut made = Made::new();
            for entity in animators.into_iter().chain(others) {
                // A grid's tile: the other end makes it too, and takes it away.
                if !self.made_with.contains_key(&entity) && world.made_from(entity).is_some() {
                    self.as_made(world, entity, None);
                }
                entities.extend(self.entity(world, root, entity, tick, dt, &made));
                self.made(world, root, entity, &mut made);
                self.warn(world, entity);
            }
        }
        SceneChanges { tick, dt, gone: self.gone.clone(), forgotten: self.forgotten, entities }
    }

    /// Note what's no longer there.
    fn forget(&mut self, world: &World, tick: u64) {
        let of_file = self.made_with.iter().filter_map(|(e, name)| Some((*e, name.as_ref()?)));
        let said = self.called.iter().map(|(e, called)| (*e, &called.name));
        let mut gone: Vec<SharedName> = of_file.chain(said).filter(|(e, _)| !world.contains(*e)).map(|(_, name)| name.clone()).collect();
        gone.sort_unstable();
        gone.dedup();
        let old = |at: u64, name: &SharedName| !name.is_of_file() && at + REMEMBERED < tick;
        if !gone.is_empty() || self.gone.iter().any(|(at, name)| old(*at, name)) {
            let all = Arc::make_mut(&mut self.gone);
            self.forgotten = all.iter().filter(|(at, name)| old(*at, name)).map(|(at, _)| *at).max().max(self.forgotten);
            all.retain(|(at, name)| !old(*at, name));
            all.extend(gone.into_iter().map(|name| (tick, name)));
        }
        self.written.retain(|(e, _), _| world.contains(*e));
        self.called.retain(|e, _| world.contains(*e));
        self.made_with.retain(|e, _| world.contains(*e));
    }

    /// What `entity`'s animator makes of shared entities, as a client would work it out from what it's
    /// told of it: nothing if that's nothing.
    fn made(&self, world: &World, root: Entity, entity: Entity, made: &mut Made) {
        let Some(animator) = world.get::<Animator>(entity) else { return };
        let place = self.types.iter().position(|sent| sent.component == TypeId::of::<Animator>());
        let said = place.and_then(|i| self.written.get(&(entity, i))).is_some_and(|written| written.is.is_some());
        let Some(name) = SharedName::of(world, root, entity).filter(|_| said).map(Arc::new) else { return };
        for (target, component, value) in animator.makes(|target| !world.is_local(target)) {
            if let Some((i, bytes)) = made_value(&self.types, component, &*value) {
                made.insert((target, i), (name.clone(), bytes));
            }
        }
    }

    /// What there's to say of `entity`: everything that isn't as it was made. `made`: what the
    /// animators make.
    fn entity(&mut self, world: &World, root: Entity, entity: Entity, tick: u64, dt: f32, made: &Made) -> Option<EntityChanges> {
        let mut components = Vec::new();
        for (i, sent) in self.types.iter().enumerate().filter(|(_, sent)| entity != root || sent.goes_back) {
            let stamp = world.stamp(entity, sent.component);
            let written = match self.written.get_mut(&(entity, i)) {
                Some(written) => written,
                None if stamp.is_none() => continue,
                None => self.written.entry((entity, i)).or_insert(Written { stamp: None, is: None, changed: 0, off: false }),
            };
            // (What runs on is looked at though it's the same: it may have stopped.)
            let runs_on = sent.runs_on.is_some() && stamp.is_some();
            // (So is what an animator made of it, as that goes on.)
            if written.stamp != stamp || runs_on || matches!(written.is, Some(Is::AsMadeBy(_))) {
                let bytes = component(world, root, entity, sent);
                let is = match made.get(&(entity, i)) {
                    Some((animator, made)) if *made == bytes => Is::AsMadeBy(animator.clone()),
                    _ => Is::This(bytes.into()),
                };
                let off = runs_on && world.is_disabled(entity);
                let by_itself = match &written.is {
                    Some(Is::This(was)) if runs_on => run_on(world, Some(entity), sent, was, u64::from(!off), dt),
                    _ => None,
                };
                let expected = by_itself.map(|bytes| Is::This(bytes.into()));
                if expected.as_ref().or(written.is.as_ref()) != Some(&is) || written.off != off {
                    written.changed = tick;
                }
                (written.stamp, written.is, written.off) = (stamp, Some(is), off);
            }
            if let Some(is) = &written.is {
                components.push((i, written.changed, is.clone()));
            }
        }
        let made_since = entity != root && !self.made_with.contains_key(&entity);
        if components.is_empty() && !made_since {
            return None;
        }
        let name = SharedName::of(world, root, entity)?;
        let spawned = name.is_spawned();
        let mut bytes = Vec::new();
        name.put(&mut bytes);
        // Where it is, if the other end has to make it.
        let parent = world.get::<Parent>(entity).filter(|_| spawned).and_then(|p| SharedName::of(world, root, p.get()));
        bytes.push(u8::from(parent.is_some()));
        if let Some(parent) = parent {
            parent.put(&mut bytes);
        }
        let called = match self.called.get(&entity) {
            Some(called) if *called.bytes == *bytes => called,
            _ => {
                self.called.insert(entity, Called { name, bytes: bytes.into(), changed: tick });
                &self.called[&entity]
            }
        };
        Some(EntityChanges { called: called.bytes.clone(), spawned: spawned.then_some(called.changed), components })
    }

    /// Say which of the game's components aren't sent, once each.
    fn warn(&mut self, world: &World, entity: Entity) {
        for (ty, name) in world.component_types(entity) {
            // (The engine knows its own: what isn't sent is worked out from what is.)
            let games = !name.starts_with("okami_");
            if games && !self.types.iter().any(|sent| sent.component == ty) && self.warned.insert(ty) {
                log::warn!(
                    "state: {entity:?} is shared, and its {name} isn't: each program has its own. Register it \
                     (`ComponentRegistry::add_state`) if it's part of the game"
                );
            }
        }
    }
}

/// What animators make: of an entity and a type, by its place, which animator, and the value as
/// [`component`] would write it.
type Made = HashMap<(Entity, usize), (Arc<SharedName>, Vec<u8>)>;

/// `value`, of the component registered as `name`: the type's place, and the value as [`component`] writes one
/// that refers to no entity. (One that does is never the same, so it's sent itself.)
fn made_value(types: &[SentType], name: &str, value: &dyn DynamicValue) -> Option<(usize, Vec<u8>)> {
    let i = types.binary_search_by(|sent| sent.name.as_str().cmp(name)).ok()?;
    let mut bytes = vec![0];
    put_value(&mut bytes, &(types[i].to)(value)?).ok()?;
    Some((i, bytes))
}

/// The shared entities of the scene on `root` of which something may be said.
fn shared(world: &World, root: Entity) -> impl Iterator<Item = Entity> + '_ {
    world.entities().filter(move |&e| !world.is_local(e) && world.scene_of(e) == root && is_told_of(world, e))
}

/// Not so what's made from another's components and never changes by itself (a CSG object's mesh and
/// collider): each program has its own. (It may be referred to all the same.)
fn is_told_of(world: &World, entity: Entity) -> bool {
    !world.is_made(entity) || (world.made_from(entity).is_some() && world.made_changes(entity))
}

/// What a client steps itself of the scene on `root`, or may ([`World::predict_players`]).
fn may_be_predicted(world: &World, root: Entity) -> impl Iterator<Item = Entity> + '_ {
    world.entities().filter(move |&e| world.may_be_predicted(e) && world.scene_of(e) == root && is_told_of(world, e))
}

/// `entity`'s component as bytes: the names of the entities it refers to, then its value
/// with their places in that list. Nothing: it has none.
fn component(world: &World, root: Entity, entity: Entity, sent: &SentType) -> Vec<u8> {
    let mut names: Vec<Option<SharedName>> = Vec::new();
    let value = (sent.write)(world, entity, &mut |refers_to| {
        names.push(SharedName::of(world, root, refers_to));
        Entity::numbered(names.len() as u32 - 1)
    });
    let mut bytes = Vec::new();
    let value = match value {
        None => return bytes,
        Some(value) => value,
    };
    put_number(&mut bytes, names.len() as u64);
    for name in &names {
        bytes.push(u8::from(name.is_some()));
        if let Some(name) = name {
            name.put(&mut bytes);
        }
    }
    if let Err(err) = value.and_then(|value| put_value(&mut bytes, &value)) {
        log::warn!("state: {entity:?}'s {} can't be written: {err}", sent.name);
        bytes.clear();
    }
    bytes
}

/// The names [`component`] wrote before the value `r` is at.
fn read_names(r: &mut Reader<'_>) -> Option<Vec<Option<SharedName>>> {
    let count = r.count()?;
    (0..count).map(|_| Some(if r.byte()? == 0 { None } else { Some(SharedName::read(r)?) })).collect()
}

/// `sent`'s value `was`, as [`component`] wrote it, `ticks` ticks on, if it runs on by itself.
fn run_on(world: &World, entity: Option<Entity>, sent: &SentType, was: &[u8], ticks: u64, dt: f32) -> Option<Vec<u8>> {
    let runs_on = sent.runs_on?;
    let mut r = Reader(was);
    read_names(&mut r)?;
    // (The names stay as they are, and so do their places in the value.)
    let mut bytes = was[..was.len() - r.0.len()].to_vec();
    let value = r.value()?;
    put_value(&mut bytes, &runs_on(world, entity, value, ticks, dt)?).ok()?;
    Some(bytes)
}

/// Everything the host has said of an entity.
#[derive(Default)]
struct Said {
    parent: Option<SharedName>,
    /// By the type's place, each as of a tick: only what runs on by itself isn't still so.
    components: BTreeMap<usize, (u64, Is)>,
}

/// What an entity is to be, each component as [`component`] writes it.
struct ToBe<'a> {
    name: &'a SharedName,
    parent: Option<&'a SharedName>,
    components: Vec<(usize, &'a [u8])>,
}

/// One entity of a state, as read.
struct Told {
    name: SharedName,
    parent: Option<SharedName>,
    /// By the type's place in [`ComponentRegistry::sent`].
    components: Vec<(usize, Is)>,
}

/// Reads the states a [`StateWriter`]'s [`SceneChanges`] gave, in a program of the same build (so the
/// registered types are the same), into the same scene.
#[derive(Default)]
pub struct StateReader {
    types: Vec<SentType>,
    root: Option<Entity>,
    /// The tick of the last state read, and all that has been said up to it.
    has: Option<u64>,
    said: BTreeMap<SharedName, Said>,
    gone: BTreeSet<SharedName>,
    /// What each was last told to be, so that only what's changed is changed.
    told: HashMap<(Entity, usize), Vec<u8>>,
    /// What each of those the client steps itself, or may, was made with. The host doesn't say
    /// what's still so there, and here it may not be.
    made_with: HashMap<Entity, HashMap<usize, Vec<u8>>>,
    /// Of those, each component as bytes, by which write of it that is.
    now: HashMap<(Entity, usize), (u64, Vec<u8>)>,
    /// Given another `Transform`.
    moved: Vec<Entity>,
    /// Stepped here until now: see [`release`](Self::release).
    released: HashSet<Entity>,
    warned: HashSet<String>,
}

/// What a client had wrong, of what it steps itself.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Corrected {
    /// How many components.
    pub components: usize,
    /// How far the furthest was from where the host has it.
    pub furthest: f32,
}

impl StateReader {
    /// Take note of what this client steps itself in the scene on `root`, as it's made. To be
    /// called before every step, like [`StateWriter::follow`] in it.
    pub fn follow(&mut self, world: &World, root: Entity) {
        if self.root != Some(root) {
            *self = Self { types: ComponentRegistry::sent(), root: Some(root), ..Self::default() };
        }
        // (Not what this client made itself, ahead of the host: the host says nothing of it, whatever
        // becomes of it here.)
        let new = may_be_predicted(world, root).filter(|&e| !self.made_with.contains_key(&e) && world.get::<SpawnedBy>(e).is_none());
        let new: Vec<Entity> = new.filter(|&e| SharedName::of(world, root, e).is_some()).collect();
        for entity in new {
            let types = self.types.iter().enumerate();
            let with = types.filter(|(_, sent)| world.stamp(entity, sent.component).is_some());
            let with = with.map(|(i, sent)| (i, component(world, root, entity, sent))).collect();
            self.made_with.insert(entity, with);
        }
    }

    /// From the next state read on, `entities` are as the host says again, not stepped here
    /// ([`World::predict_players`]): whatever they've become here is put right once.
    pub fn release(&mut self, entities: impl IntoIterator<Item = Entity>) {
        self.released.extend(entities);
    }

    /// The tick of the last state read of the scene followed: what the host needn't say again.
    pub fn has(&self) -> Option<u64> {
        self.has
    }

    /// Whether `state` can be [`read`](Self::read) now: it's whole, or says what has changed since a state
    /// no newer than the last one read.
    pub fn can_read(&self, state: &[u8]) -> bool {
        Head::read(&mut Reader(state)).is_some_and(|head| self.follows_on(&head))
    }

    fn follows_on(&self, head: &Head) -> bool {
        head.since.is_none_or(|since| self.has.is_some_and(|has| since <= has && has <= head.tick))
    }

    /// Make the scene on `root` what `state` says: before a step, the world being as of the
    /// state's tick, as far as this client steps it itself ([`World::load_snapshot`]). What of that
    /// was wrong is put right, and returned. `None`: the state is nonsense, or
    /// [doesn't follow on](Self::can_read), and nothing changed.
    pub fn read(&mut self, world: &mut World, root: Entity, state: &[u8]) -> Option<Corrected> {
        self.follow(world, root);
        let (head, gone, told) = parse(state, self.types.len())?;
        if !self.follows_on(&head) {
            return None;
        }
        if head.since.is_none() {
            self.said.clear();
            self.gone.clear();
        }
        for name in gone {
            self.said.remove(&name);
            // (Anything else's end is that nothing's said of it any more.)
            if name.is_of_file() {
                self.gone.insert(name);
            }
        }
        for t in told {
            let said = self.said.entry(t.name).or_default();
            said.parent = t.parent;
            said.components.extend(t.components.into_iter().map(|(i, is)| (i, (head.tick, is))));
        }
        self.has = Some(head.tick);
        let mut said = std::mem::take(&mut self.said);
        let corrected = self.apply(world, root, &head, &mut said);
        self.said = said;
        Some(corrected)
    }

    /// Make the scene what all that was `said` makes it.
    fn apply(&mut self, world: &mut World, root: Entity, head: &Head, said: &mut BTreeMap<SharedName, Said>) -> Corrected {
        let mut names = SharedNames::new(world, root);
        for name in &self.gone {
            if let Some(entity) = names.find(world, name) {
                world.despawn(entity);
            }
        }
        for (name, said) in said.iter_mut() {
            for (&i, (as_of, is)) in said.components.iter_mut().filter(|(i, (as_of, _))| self.types[**i].runs_on.is_some() && *as_of < head.tick) {
                let entity = names.find(world, name);
                if !entity.is_some_and(|entity| world.is_disabled(entity))
                    && let Is::This(bytes) = is
                    && let Some(now) = run_on(world, entity, &self.types[i], bytes, head.tick - *as_of, head.dt)
                {
                    *bytes = now.into();
                }
                *as_of = head.tick;
            }
        }
        // Those the host no longer has, or never had: what's made here ahead of it and not in the
        // same tick there. (The world is as of that tick.)
        let known = |name: &SharedName| said.contains_key(name);
        let hosts = names.spawned.iter().filter(|(n, _)| !known(&SharedName::Spawned(**n))).map(|(_, &e)| e);
        let by = names.by.values().filter(|&&e| !world.is_local(e) && !SharedName::of(world, root, e).is_some_and(|name| known(&name)));
        let over: Vec<Entity> = hosts.chain(by.copied()).collect();
        for entity in over {
            world.despawn(entity);
        }
        // All of them first: they may be under, or refer to, one another.
        for name in said.keys().filter(|name| name.is_spawned()) {
            if names.find(world, name).is_none() {
                names.spawn(world, name);
            }
        }
        // What animators make of others is worked out from what's said of them.
        let animator = self.types.iter().position(|sent| sent.component == TypeId::of::<Animator>());
        let mut made: HashMap<&SharedName, Made> = HashMap::new();
        for (_, is) in said.values().flat_map(|said| said.components.values()) {
            if let Is::AsMadeBy(name) = is
                && !made.contains_key(&**name)
            {
                let of = animator.and_then(|i| said.get(name)?.components.get(&i));
                made.insert(name, of.map(|(_, is)| self.makes(world, &mut names, name, is)).unwrap_or_default());
            }
        }
        let mut told: Vec<ToBe<'_>> = Vec::with_capacity(said.len());
        for (name, said) in said.iter() {
            let entity = names.find(world, name);
            let bytes = |(&i, (_, is)): (&usize, &'_ (u64, Is))| match is {
                Is::This(_) => None,
                Is::AsMadeBy(animator) => Some((i, made.get(&**animator)?.get(&(entity?, i))?.1.as_slice())),
            };
            let made = said.components.iter().filter_map(bytes);
            let this = said.components.iter().filter_map(|(&i, (_, is))| if let Is::This(bytes) = is { Some((i, &bytes[..])) } else { None });
            told.push(ToBe { name, parent: said.parent.as_ref(), components: this.chain(made).collect() });
        }
        for ToBe { name, parent, .. } in &told {
            let Some(entity) = names.find(world, name) else { continue };
            if let Some(parent) = parent.and_then(|parent| names.find(world, parent))
                && world.get::<Parent>(entity).map(|p| p.get()) != Some(parent)
            {
                world.insert(entity, Parent::new(parent));
            }
        }
        let released = std::mem::take(&mut self.released);
        self.told.retain(|(e, _), _| !released.contains(e));
        for ToBe { name, components, .. } in &told {
            let Some(entity) = names.find(world, name).filter(|&e| !world.is_predicted(e)) else { continue };
            for &(i, bytes) in components {
                self.component(world, &mut names, entity, i, bytes);
            }
        }
        // (Looked at again: one the host made may have become this client's own just now.)
        let own = told.iter().filter_map(|t| Some((names.find(world, t.name)?, &t.components)));
        let own = own.filter(|&(e, _)| world.is_predicted(e) || released.contains(&e)).map(|(e, components)| (e, components.iter().copied().collect()));
        let own: HashMap<Entity, HashMap<usize, &[u8]>> = own.collect();
        let corrected = self.correct(world, &mut names, &own, &released);
        world.place_again(std::mem::take(&mut self.moved));
        self.told.retain(|(e, _), _| world.contains(*e));
        self.now.retain(|(e, _), _| world.contains(*e));
        self.made_with.retain(|e, _| world.contains(*e));
        corrected
    }

    /// What the animator called `name`, of which `is` was said, makes: of entities here.
    fn makes(&self, world: &World, names: &mut SharedNames, name: &SharedName, is: &Is) -> Made {
        let Is::This(bytes) = is else { return Made::new() };
        let mut r = Reader(bytes);
        let sent = read_names(&mut r).and_then(|refers_to| Some((refers_to, r.value()?.try_into::<SentAnimator>().ok()?)));
        let Some((refers_to, mut sent)) = sent else { return Made::new() };
        for MadeThrough(target, ..) in &mut sent.1 {
            let name = refers_to.get(target.index() as usize).and_then(Option::as_ref);
            *target = name.and_then(|name| names.find(world, name)).unwrap_or(Entity::NOBODY);
        }
        let here = names.find(world, name).and_then(|e| world.get::<Animator>(e));
        let Some(animator) = Animator::received(sent, here) else { return Made::new() };
        let (name, mut made) = (Arc::new(name.clone()), Made::new());
        for (target, component, value) in animator.makes(|_| true) {
            if let Some((i, bytes)) = made_value(&self.types, component, &*value) {
                made.insert((target, i), (name.clone(), bytes));
            }
        }
        made
    }

    /// Make this client's own what the host has: what `told` says, else as they were made.
    fn correct(&mut self, world: &mut World, names: &mut SharedNames, told: &HashMap<Entity, HashMap<usize, &[u8]>>, released: &HashSet<Entity>) -> Corrected {
        let mut corrected = Corrected::default();
        let root = names.root;
        let known = |e: &Entity| self.made_with.contains_key(e) || told.contains_key(e);
        let here = |e: &Entity| world.is_predicted(*e) || released.contains(e);
        for entity in may_be_predicted(world, root).filter(here).filter(known).collect::<Vec<_>>() {
            for i in 0..self.types.len() {
                let sent = &self.types[i];
                if sent.goes_back || sent.component == TypeId::of::<Jump>() {
                    continue;
                }
                let stamp = world.stamp(entity, sent.component);
                let said = told.get(&entity).and_then(|told| told.get(&i).copied());
                let want = said.or_else(|| self.made_with.get(&entity)?.get(&i).map(Vec::as_slice)).unwrap_or_default();
                let right = match stamp {
                    None => want.is_empty(),
                    Some(stamp) => {
                        let now = self.now.entry((entity, i)).or_insert_with(|| (stamp, component(world, root, entity, sent)));
                        if now.0 != stamp {
                            *now = (stamp, component(world, root, entity, sent));
                        }
                        now.1 == want
                    }
                };
                if right {
                    continue;
                }
                let place = |world: &World| world.get::<Transform>(entity).map(|t| t.translation);
                let was = place(world);
                let want = want.to_vec();
                self.told.remove(&(entity, i));
                self.component(world, names, entity, i, &want);
                corrected.components += 1;
                if let (Some(was), Some(is)) = (was, place(world)) {
                    corrected.furthest = corrected.furthest.max(was.distance(is));
                }
            }
        }
        corrected
    }

    fn component(&mut self, world: &mut World, names: &mut SharedNames, entity: Entity, i: usize, bytes: &[u8]) {
        let sent = &self.types[i];
        if sent.component == TypeId::of::<Transform>() && self.told.get(&(entity, i)).is_none_or(|told| told != bytes) {
            self.moved.push(entity);
        }
        // What goes with the step is written by the steps here too.
        if !sent.goes_back && self.told.get(&(entity, i)).is_some_and(|told| told == bytes) {
            return;
        }
        if bytes.is_empty() {
            (sent.remove)(world, entity);
            self.told.insert((entity, i), Vec::new());
            return;
        }
        if sent.component == TypeId::of::<Jump>() {
            // Being written is what counts, and that's on this world's frames.
            world.insert(entity, Jump(world.frame().unwrap_or(0)));
            self.told.insert((entity, i), bytes.to_vec());
            return;
        }
        let mut r = Reader(bytes);
        let refers_to = read_names(&mut r);
        let (Some(refers_to), Some(value)) = (refers_to, r.value()) else { return };
        // Found again next time, if one isn't here yet (a grid's tile).
        let mut all_here = true;
        let entities: Vec<Entity> = refers_to
            .iter()
            .map(|name| {
                let Some(name) = name else { return Entity::NOBODY };
                names.find(world, name).unwrap_or_else(|| {
                    all_here = false;
                    Entity::NOBODY
                })
            })
            .collect();
        let of = |e: Entity| entities.get(e.index() as usize).copied().unwrap_or(Entity::NOBODY);
        // Assets by their paths: those that are loaded, as the scene's and the game's are.
        let read = LoadContext::default().enter(|| (sent.read)(world, entity, value, &mut { of }));
        match read {
            Ok(()) if all_here => {
                self.told.insert((entity, i), bytes.to_vec());
            }
            Ok(()) => {}
            Err(err) => {
                if self.warned.insert(format!("{}: {err}", sent.name)) {
                    log::warn!("state: the host's {} can't be read: {err}", sent.name);
                }
            }
        }
    }
}

/// What a state is of.
struct Head {
    tick: u64,
    /// It's what has changed since the state of this tick. `None`: it's whole.
    since: Option<u64>,
    /// A tick's length, in seconds.
    dt: f32,
}

impl Head {
    fn read(r: &mut Reader<'_>) -> Option<Self> {
        let (tick, since) = (r.number()?, r.number()?.checked_sub(1));
        let dt = f32::from_le_bytes([r.byte()?, r.byte()?, r.byte()?, r.byte()?]);
        (0.0..=1.0).contains(&dt).then_some(Self { tick, since, dt })
    }
}

/// A state: what it's of, what's gone, and the entities. `types`: how many there are.
fn parse(state: &[u8], types: usize) -> Option<(Head, Vec<SharedName>, Vec<Told>)> {
    let mut r = Reader(state);
    let head = Head::read(&mut r)?;
    let gone = r.count()?;
    let gone = (0..gone).map(|_| SharedName::read(&mut r)).collect::<Option<_>>()?;
    let mut told = Vec::new();
    while !r.is_empty() {
        let name = SharedName::read(&mut r)?;
        let parent = if r.byte()? == 0 { None } else { Some(SharedName::read(&mut r)?) };
        let count = r.count()?;
        let mut components = Vec::with_capacity(count);
        for _ in 0..count {
            let which = r.number()?;
            let i = usize::try_from(which / 2).ok().filter(|&i| i < types)?;
            let made = which % 2 == 1;
            components.push((i, if made { Is::AsMadeBy(SharedName::read(&mut r)?.into()) } else { Is::This(r.bytes()?.into()) }));
        }
        told.push(Told { name, parent, components });
    }
    Some((head, gone, told))
}

impl World {
    /// `entity`'s name in every program playing the scene on `root`. `None`: it hasn't one
    /// (made by this client, or while playing and local).
    pub fn shared_name(&self, root: Entity, entity: Entity) -> Option<SharedName> {
        SharedName::of(self, root, entity)
    }
}

/// Finds a scene's entities by their names, as the world was when this was made.
pub struct SharedNames {
    root: Entity,
    placed: HashMap<(Entity, u32), Entity>,
    spawned: HashMap<u64, Entity>,
    /// Each [`SpawnedBy`] another.
    by: HashMap<(Entity, Arc<str>), Entity>,
    /// Looked for only once one is asked for: there may be thousands.
    made: Option<HashMap<(Entity, String), Entity>>,
}

impl SharedNames {
    /// Those of the scene on `root`.
    pub fn new(world: &World, root: Entity) -> Self {
        let placed = world.storage::<PrefabIndex>().into_iter().flat_map(|s| s.iter());
        let spawned = world.storage::<HostsEntity>().into_iter().flat_map(|s| s.iter());
        let by = world.storage::<SpawnedBy>().into_iter().flat_map(|s| s.iter());
        Self {
            root,
            placed: placed.map(|(e, i)| ((i.instance, i.index), e)).collect(),
            spawned: spawned.filter(|(e, _)| world.scene_of(*e) == root).map(|(e, n)| (n.0, e)).collect(),
            by: by
                .filter(|(e, s)| world.scene_of(*e) == root && world.get::<SpawnedBy>(s.by).is_none())
                .map(|(e, s)| ((s.by, s.key.clone()), e)).collect(),
            made: None,
        }
    }

    /// Make the one called `name`, which the host made while playing.
    fn spawn(&mut self, world: &mut World, name: &SharedName) {
        match name {
            SharedName::Spawned(number) => {
                let entity = world.spawn();
                world.insert(entity, HostsEntity(*number));
                self.spawned.insert(*number, entity);
            }
            SharedName::By(by, key) => {
                // (Whoever made it isn't here: next time.)
                let Some(by) = self.find(world, by) else { return };
                let (entity, key) = (world.spawn(), Arc::<str>::from(key.as_str()));
                world.insert(entity, SpawnedBy { by, key: key.clone() });
                self.by.insert((by, key), entity);
            }
            _ => {}
        }
    }

    /// `None`: there's none of that name here (yet, or any more).
    pub fn find(&mut self, world: &World, name: &SharedName) -> Option<Entity> {
        let found = match name {
            SharedName::Root => self.root,
            SharedName::Placed(on, index) => {
                let on = self.find(world, on)?;
                *self.placed.get(&(on, *index))?
            }
            SharedName::By(by, key) => {
                let by = self.find(world, by)?;
                *self.by.get(&(by, key.as_str().into()))?
            }
            SharedName::Made(by, key) => {
                let by = self.find(world, by)?;
                *self.made.get_or_insert_with(|| world.all_made()).get(&(by, key.clone()))?
            }
            SharedName::Spawned(number) if matches!(world.role(), Role::Client { .. }) => *self.spawned.get(number)?,
            // Its own number. (`number` may be anything.)
            SharedName::Spawned(number) => {
                let entity = Entity::from_bits(*number);
                (world.contains(entity) && world.scene_of(entity) == self.root).then_some(entity)?
            }
        };
        world.contains(found).then_some(found)
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::*;
    use crate::{Client, PlayedBy, Server, from_bytes, to_bytes};

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    struct Health(f32);
    impl Component for Health {}

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    struct Chases(Entity);
    impl Component for Chases {
        fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
            self.0 = map(self.0);
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct Tile(Entity, i32);
    impl Component for Tile {
        const MADE: bool = true;
        fn made_from(&self) -> Option<(Entity, String)> {
            Some((self.0, self.1.to_string()))
        }
        // (Those below 0 are never more than what they're made from.)
        fn made_changes(&self) -> bool {
            self.1 >= 0
        }
    }

    /// Of the game, and not registered.
    #[derive(Clone, Debug, PartialEq)]
    struct Note(u32);
    impl Component for Note {}

    /// A scene as each program makes it, after `before` other entities (so no entity's
    /// number is the same in both): its root, a monster, a player, and something local.
    fn scene(before: usize) -> (World, [Entity; 4]) {
        let mut registry = ComponentRegistry::global().write().unwrap();
        registry.add_state::<Health>("state tests' Health").unwrap();
        registry.add_state::<Chases>("state tests' Chases").unwrap();
        drop(registry);
        let mut world = World::new();
        (0..before).for_each(|_| {
            world.spawn();
        });
        let root = world.spawn();
        let all = [0, 1, 2].map(|index| {
            let e = world.spawn();
            world.insert(e, Parent::new(root));
            world.insert(e, PrefabIndex { instance: root, index });
            world.insert(e, Health(10.0));
            e
        });
        world.insert(all[0], Server::default());
        world.insert(all[1], Server { predicted: true });
        world.insert(all[1], PlayedBy { player: 2 });
        (world, [root, all[0], all[1], all[2]])
    }

    /// Everything, as for one who has nothing.
    fn whole(writer: &mut StateWriter, host: &World) -> Vec<u8> {
        writer.write(host, 1, 0.1).since(None)
    }

    fn client(before: usize) -> (World, [Entity; 4]) {
        let (mut world, all) = scene(before);
        world.set_role(Role::Client { player: 2 });
        (world, all)
    }

    #[test]
    fn a_client_gets_what_changed_and_keeps_its_own() {
        let (mut host, [h_root, h_monster, h_player, h_local]) = scene(0);
        let (mut guest, [root, monster, player, local]) = client(7);
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        writer.follow(&host, h_root);
        let untouched = whole(&mut writer, &host);
        let (_, gone, told) = parse(&untouched, usize::MAX).unwrap();
        assert!(gone.is_empty() && told.is_empty(), "nothing's gone, and nothing's changed");
        for e in [h_monster, h_player, h_local] {
            host.insert(e, Health(f32::INFINITY));
        }
        host.insert(h_monster, Chases(h_player));
        host.insert(h_monster, Note(1));
        assert!(reader.read(&mut guest, root, &whole(&mut writer, &host)).is_some());
        let health = |guest: &World| [monster, player, local].map(|e| guest.get::<Health>(e).unwrap().0);
        assert_eq!(health(&guest), [f32::INFINITY, f32::INFINITY, 10.0], "not what's local");
        assert_eq!(guest.get::<Chases>(monster), Some(&Chases(player)), "the entity of the same name");
        assert_eq!(guest.get::<Note>(monster), None);
        // Taken away; and the one after may be the first that arrives.
        host.remove::<Chases>(h_monster);
        whole(&mut writer, &host);
        host.remove::<Health>(h_monster);
        let state = whole(&mut writer, &host);
        assert!(reader.read(&mut guest, root, &state).is_some());
        assert_eq!((guest.get::<Chases>(monster), guest.get::<Health>(monster)), (None, None));
        let (mut late, [late_root, late_monster, ..]) = client(3);
        assert!(StateReader::default().read(&mut late, late_root, &state).is_some());
        assert_eq!(late.get::<Health>(late_monster), None);
    }

    #[test]
    fn what_the_host_makes_comes_and_goes() {
        let (mut host, [h_root, h_monster, ..]) = scene(0);
        let (mut guest, [root, monster, player, _]) = client(7);
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        writer.follow(&host, h_root);
        // A tile each made by itself, and an arrow in it, aimed by another.
        let h_tile = host.spawn();
        host.insert(h_tile, Parent::new(h_monster));
        host.insert(h_tile, Tile(h_monster, 4));
        let [h_arrow, h_bow] = [h_tile, h_monster].map(|parent| {
            let e = host.spawn();
            host.insert(e, Parent::new(parent));
            e
        });
        host.insert(h_arrow, Health(1.0));
        host.insert(h_bow, Chases(h_arrow));
        let tile = guest.spawn();
        guest.insert(tile, Parent::new(monster));
        guest.insert(tile, Tile(monster, 4));
        host.insert(h_tile, Health(3.0));
        guest.insert(tile, Health(3.0));

        let before = guest.len();
        for _ in 0..2 {
            assert!(reader.read(&mut guest, root, &whole(&mut writer, &host)).is_some());
            assert_eq!(guest.len(), before + 2, "each once, and not the tile");
        }
        // The tile's as it was made, until something happens to it.
        assert!(!reader.told.keys().any(|(e, _)| *e == tile));
        host.insert(h_tile, Health(2.0));
        assert!(reader.read(&mut guest, root, &whole(&mut writer, &host)).is_some());
        assert_eq!(guest.get::<Health>(tile), Some(&Health(2.0)));
        assert!(guest.drops::<Health>(tile), "and it's the host's to say");
        let (arrow, _) = guest.storage::<Health>().unwrap().iter().find(|(_, h)| h.0 == 1.0).unwrap();
        assert_eq!(guest.get::<Parent>(arrow).map(|p| p.get()), Some(tile));
        assert!(guest.is_followed(arrow));
        let (bow, chases) = guest.storage::<Chases>().unwrap().iter().next().unwrap();
        assert_eq!(chases.0, arrow);

        // Each calls it the same, so what a client says of it reaches the host's.
        let name = guest.shared_name(root, arrow).unwrap();
        assert_eq!(from_bytes::<SharedName>(&to_bytes(&name).unwrap()), Some(name.clone()));
        assert_eq!(SharedNames::new(&host, h_root).find(&host, &name), Some(h_arrow));
        assert_eq!(SharedNames::new(&guest, root).find(&guest, &name), Some(arrow));
        assert_eq!(SharedNames::new(&host, h_root).find(&host, &SharedName::Spawned(u64::MAX)), None);
        let own = guest.spawn();
        guest.insert(own, Parent::new(player));
        assert_eq!(guest.shared_name(root, own), None);
        guest.despawn(own);

        host.despawn(h_arrow);
        assert!(reader.read(&mut guest, root, &whole(&mut writer, &host)).is_some());
        assert_eq!((guest.contains(arrow), guest.contains(bow), guest.contains(player)), (false, true, true));
        assert_eq!(guest.get::<Chases>(bow), Some(&Chases(arrow)), "at what's gone, as at the host's");
        // One of the scene's own.
        host.despawn(h_monster);
        assert!(reader.read(&mut guest, root, &whole(&mut writer, &host)).is_some());
        assert_eq!((guest.contains(monster), guest.contains(player)), (false, true));
    }

    /// The collider of a CSG object a player stands against: each program's own, and not sent, but
    /// both mean the same by it.
    #[test]
    fn what_each_makes_itself_can_be_referred_to() {
        let (mut host, [h_root, _, h_player, h_object]) = scene(0);
        let (mut guest, [root, _, player, object]) = client(7);
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        writer.follow(&host, h_root);
        let made = |world: &mut World, object: Entity| {
            let e = world.spawn();
            world.insert(e, Parent::new(object));
            world.insert(e, Tile(object, -1));
            // (Were it shared, this still wouldn't be sent.)
            world.insert(e, Server::default());
            e
        };
        let (h_collider, collider) = (made(&mut host, h_object), made(&mut guest, object));
        host.insert(h_collider, Health(1.0));
        host.insert(h_player, Chases(h_collider));
        let state = whole(&mut writer, &host);
        assert_eq!(reader.read(&mut guest, root, &state).unwrap().components, 1);
        assert_eq!(guest.get::<Chases>(player), Some(&Chases(collider)));
        assert_eq!(guest.get::<Health>(collider), None);
        // Had it guessed so itself, nothing would have been wrong.
        guest.insert(player, Chases(collider));
        assert_eq!(reader.read(&mut guest, root, &state), Some(Corrected::default()));
    }

    /// The timeline the host rolls a player by: predicted, as the player is.
    #[test]
    fn something_predicted_the_host_makes_is_right_from_the_start() {
        let (mut host, [h_root, ..]) = scene(0);
        let (mut guest, [root, ..]) = client(7);
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        writer.follow(&host, h_root);
        let made = host.spawn();
        host.insert(made, Parent::new(h_root));
        host.insert(made, Server { predicted: true });
        host.insert(made, Health(1.0));
        for _ in 0..3 {
            let state = whole(&mut writer, &host);
            assert_eq!(reader.read(&mut guest, root, &state), Some(Corrected::default()), "nothing to put right");
            let (there, _) = guest.storage::<Health>().unwrap().iter().find(|(_, h)| h.0 == 1.0).unwrap();
            assert!(guest.is_predicted(there));
        }
    }

    /// What a client has isn't said again; until it says that it has it, it is.
    #[test]
    fn a_change_is_said_until_its_there() {
        let (mut host, [h_root, h_monster, h_player, _]) = scene(0);
        let (mut guest, [root, monster, ..]) = client(7);
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        writer.follow(&host, h_root);
        let size = |state: &[u8]| {
            let (_, gone, told) = parse(state, usize::MAX).unwrap();
            gone.len() + told.len() + told.iter().map(|t| t.components.len()).sum::<usize>()
        };
        host.insert(h_monster, Health(5.0));
        let first = writer.write(&host, 1, 0.1);
        assert_eq!(reader.has(), None);
        reader.read(&mut guest, root, &first.since(None)).unwrap();
        assert_eq!(reader.has(), Some(1));
        // Written again, the same: no change. Then one, said till it's there.
        host.insert(h_monster, Health(5.0));
        assert_eq!(size(&writer.write(&host, 2, 0.1).since(Some(1))), 0);
        host.insert(h_monster, Health(4.0));
        let arrow = host.spawn();
        host.insert(arrow, Parent::new(h_monster));
        let sizes = [3, 4].map(|tick| size(&writer.write(&host, tick, 0.1).since(Some(1))));
        assert_eq!(sizes, [3, 3], "the monster, its health, the arrow");
        let fourth = writer.write(&host, 4, 0.1);
        let before = guest.len();
        reader.read(&mut guest, root, &fourth.since(Some(1))).unwrap();
        assert_eq!((guest.get::<Health>(monster), guest.len()), (Some(&Health(4.0)), before + 1));
        assert_eq!(size(&writer.write(&host, 5, 0.1).since(Some(4))), 0);
        // Gone: likewise. What isn't mentioned stays.
        host.despawn(arrow);
        host.despawn(h_player);
        let sixth = writer.write(&host, 6, 0.1);
        assert_eq!((size(&sixth.since(Some(4))), size(&sixth.since(Some(6)))), (2, 0));
        reader.read(&mut guest, root, &sixth.since(Some(4))).unwrap();
        assert_eq!((guest.get::<Health>(monster), guest.len()), (Some(&Health(4.0)), before - 1));
        // One that goes on from a state it hasn't got is nothing to it.
        let state = writer.write(&host, 8, 0.1).since(Some(7));
        assert!(!reader.can_read(&state) && reader.read(&mut guest, root, &state).is_none());
        assert_eq!(reader.has(), Some(6));
        // Whoever has one so old that what went since is forgotten is told all of it; nobody else is.
        let late = writer.write(&host, 7 + REMEMBERED, 0.1);
        let since = |has| parse(&late.since(Some(has)), usize::MAX).unwrap().0.since;
        assert_eq!([since(5), since(6), since(u64::MAX)], [None, Some(6), None]);
    }

    /// Whatever is lost, and however late the host hears what's there, a client's is the host's.
    #[test]
    fn a_client_is_as_the_host_whatever_is_lost() {
        let (mut host, [h_root, h_monster, ..]) = scene(0);
        let (mut guest, [root, monster, ..]) = client(7);
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        writer.follow(&host, h_root);
        let mut random = 7u32;
        let mut chance = |of: u32| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 16).is_multiple_of(of)
        };
        let (mut arrows, mut heard, mut read) = (Vec::new(), None, 0);
        for tick in 0..2000u64 {
            if chance(3) {
                host.insert(h_monster, Health(tick as f32));
            }
            if chance(9) {
                host.remove::<Health>(h_monster);
            }
            if chance(4) {
                let arrow = host.spawn();
                host.insert(arrow, Parent::new(h_monster));
                host.insert(arrow, Health(-(tick as f32)));
                arrows.push(arrow);
            }
            if chance(4) && !arrows.is_empty() {
                host.despawn(arrows.remove(0));
            }
            let state = writer.write(&host, tick, 0.1).since(heard);
            if chance(2) {
                continue; // lost
            }
            read += 1;
            reader.read(&mut guest, root, &state).unwrap();
            assert_eq!(guest.get::<Health>(monster), host.get::<Health>(h_monster), "tick {tick}");
            let healths = |world: &World| {
                let mut all: Vec<i64> = world.storage::<Health>().unwrap().iter().map(|(_, h)| h.0 as i64).filter(|h| *h < 0).collect();
                all.sort_unstable();
                all
            };
            assert_eq!(healths(&guest), healths(&host), "tick {tick}");
            if chance(3) {
                heard = reader.has();
            }
        }
        assert!(read > 500);
    }

    #[test]
    fn nonsense_changes_nothing() {
        let (mut host, [h_root, h_monster, ..]) = scene(0);
        let (mut guest, [root, ..]) = client(7);
        let mut writer = StateWriter::default();
        writer.follow(&host, h_root);
        host.insert(h_monster, Health(3.0));
        let made = host.spawn();
        host.insert(made, Parent::new(h_monster));
        let state = whole(&mut writer, &host);
        let mut reader = StateReader::default();
        // Cut short; what's whole up to there may be read, and nothing worse.
        (0..state.len()).for_each(|end| {
            reader.read(&mut guest, root, &state[..end]);
        });
        assert_eq!(reader.read(&mut guest, root, &state[..state.len() - 1]), None);
        // Every byte another.
        for (i, by) in (0..state.len()).flat_map(|i| [1, 0x80, 0xff].map(|by| (i, by))) {
            let mut wrong = state.clone();
            wrong[i] ^= by;
            StateReader::default().read(&mut guest, root, &wrong);
        }
        let (mut guest, [root, monster, ..]) = client(7);
        assert!(StateReader::default().read(&mut guest, root, &state).is_some());
        assert_eq!(guest.get::<Health>(monster), Some(&Health(3.0)));
    }

    #[test]
    fn a_wrong_guess_is_put_right() {
        let (mut host, [h_root, _, h_player, _]) = scene(0);
        let (mut guest, [root, monster, player, _]) = client(7);
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        writer.follow(&host, h_root);
        reader.follow(&guest, root);
        // The same in both: nothing to put right.
        for (world, e) in [(&mut host, h_player), (&mut guest, player)] {
            world.insert(e, Health(4.0));
        }
        let state = whole(&mut writer, &host);
        assert_eq!(reader.read(&mut guest, root, &state), Some(Corrected::default()));
        // Another value; one the host hasn't; one the host took away.
        guest.insert(player, Health(5.0));
        guest.insert(player, Chases(monster));
        guest.remove::<PlayedBy>(player);
        guest.insert(player, PlayedBy { player: 2 });
        assert_eq!(reader.read(&mut guest, root, &state).unwrap().components, 2);
        assert_eq!((guest.get::<Health>(player), guest.get::<Chases>(player)), (Some(&Health(4.0)), None));
        // Never touched at the host: as it was made.
        let (host, [h_root, ..]) = scene(0);
        let mut writer = StateWriter::default();
        writer.follow(&host, h_root);
        let state = whole(&mut writer, &host);
        assert_eq!(reader.read(&mut guest, root, &state).unwrap().components, 1);
        assert_eq!(guest.get::<Health>(player), Some(&Health(10.0)));
        assert_eq!(reader.read(&mut guest, root, &state), Some(Corrected::default()));
    }

    /// Another player stepped here for a while ([`World::predict_players`]): put right as one's own
    /// is meanwhile, and as the host says once let go of, whatever it became here.
    #[test]
    fn another_player_is_predicted_and_let_go_of() {
        let (mut host, [h_root, _, h_player, _]) = scene(0);
        let (mut guest, [root, monster, player, _]) = scene(7);
        guest.set_role(Role::Client { player: 1 });
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        writer.follow(&host, h_root);
        reader.follow(&guest, root);
        host.insert(h_player, Health(4.0));
        let state = whole(&mut writer, &host);
        reader.read(&mut guest, root, &state).unwrap();
        assert!(guest.is_followed(player) && guest.get::<Health>(player) == Some(&Health(4.0)));

        guest.predict_players(HashSet::from([player]));
        assert!(guest.is_predicted(player) && !guest.is_own(player) && !guest.is_controlled_here(player) && !guest.drops::<Health>(player));
        guest.insert(player, Health(5.0));
        assert_eq!(reader.read(&mut guest, root, &state).unwrap().components, 1);
        assert_eq!(guest.get::<Health>(player), Some(&Health(4.0)));

        // (What the host never said anything of too.)
        guest.insert(player, Health(6.0));
        guest.insert(player, Chases(monster));
        guest.predict_players(HashSet::new());
        reader.release([player]);
        reader.read(&mut guest, root, &state).unwrap();
        assert!(guest.is_followed(player));
        assert_eq!((guest.get::<Health>(player), guest.get::<Chases>(player)), (Some(&Health(4.0)), None));
        host.insert(h_player, Health(3.0));
        reader.read(&mut guest, root, &whole(&mut writer, &host)).unwrap();
        assert_eq!(guest.get::<Health>(player), Some(&Health(3.0)));
    }

    #[test]
    fn a_step_leaves_what_follows_the_host() {
        let (mut guest, [_, monster, player, local]) = client(0);
        let sound = guest.spawn();
        guest.insert(sound, Parent::new(monster));
        guest.insert(sound, Client {});
        assert_eq!([monster, player, local, sound].map(|e| guest.is_followed(e)), [true, false, false, false]);
        assert_eq!([monster, player, local, sound].map(|e| guest.drops::<Health>(e)), [true, false, false, false]);
        assert!(!guest.drops::<Note>(monster), "not sent: each program's own");
        guest.set_role(Role::Alone);
        assert!(!guest.is_followed(monster) && !guest.drops::<Health>(monster));
    }
}
