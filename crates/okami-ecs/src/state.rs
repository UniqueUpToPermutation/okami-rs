//! What a scene's shared entities are ([`Server`](crate::Server)), as bytes: written by
//! the host ([`StateWriter`]), read into a client's world ([`StateReader`]). See
//! docs/design/multiplayer.md §4.
//!
//! **What's in it.** Both programs made the scene from the same file, so what's still as
//! it was made isn't written. What is: each component written since, or taken away;
//! every entity made since; which of the file's are gone. That's from the scene's
//! start, not from the state before: each is whole, and any may be lost.
//!
//! **Which components.** The registered ones ([`ComponentRegistry`]): those scene files
//! can hold ([`add`](ComponentRegistry::add)), and those made while playing
//! ([`add_state`](ComponentRegistry::add_state)). Any other is each program's own.
//!
//! **Which entity is which.** An [`Entity`] means nothing in another process, so each is
//! called by where it's from ([`SharedName`]).

use std::{
    any::TypeId,
    collections::{HashMap, HashSet},
};

use okami_asset::{Transform, import::LoadContext};

use crate::{
    Component, ComponentRegistry, Entity, Jump, Parent, PrefabIndex, Role, World,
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
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum SharedName {
    /// The scene's root.
    Root,
    /// The `.1`th entity of the scene file placed on `.0` ([`PrefabIndex`]).
    Placed(Box<SharedName>, u32),
    /// Made by `.0`'s components, in each program by itself ([`Component::made_from`]).
    Made(Box<SharedName>, String),
    /// Made by the host while playing: its number there.
    Spawned(u64),
}

impl SharedName {
    fn of(world: &World, root: Entity, entity: Entity) -> Option<Self> {
        if entity == root {
            return Some(Self::Root);
        }
        if let Some(index) = world.get::<PrefabIndex>(entity).filter(|index| index.instance != entity) {
            return Some(Self::Placed(Box::new(Self::of(world, root, index.instance)?), index.index));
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
            _ => return None,
        })
    }
}

/// One component of one entity, as it was last written.
struct Written {
    /// Which write of it that is ([`World::stamp`]); `None`: it has none.
    stamp: Option<u64>,
    /// As bytes. `None`: it's as the scene was made with, so it isn't sent.
    bytes: Option<Vec<u8>>,
}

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
    /// Types it was said of that they can't be sent.
    warned: HashSet<TypeId>,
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
                self.written.insert((entity, i), Written { stamp: Some(stamp), bytes: None });
            }
        }
    }

    /// The scene as it is now, for a [`StateReader`]. (Empty if none is
    /// [followed](Self::follow).) To be called in every step: what's made from another's
    /// components ([`Component::made_from`]) is written once it's no longer as it was in the first.
    pub fn write(&mut self, world: &World) -> Vec<u8> {
        let mut out = Vec::new();
        let Some(root) = self.root.filter(|&root| world.contains(root)) else { return out };

        let gone: Vec<&SharedName> =
            self.made_with.iter().filter(|(e, _)| !world.contains(**e)).filter_map(|(_, name)| name.as_ref()).collect();
        put_number(&mut out, gone.len() as u64);
        gone.into_iter().for_each(|name| name.put(&mut out));
        self.written.retain(|(e, _), _| world.contains(*e));
        self.made_with.retain(|e, name| name.is_some() || world.contains(*e));

        // The root is local, but for what goes with the step (the scene's clock).
        self.entity(world, root, root, &mut out);
        for entity in shared(world, root) {
            // A grid's tile: the other end makes it too, and takes it away.
            if !self.made_with.contains_key(&entity) && world.made_from(entity).is_some() {
                self.as_made(world, entity, None);
            }
            self.entity(world, root, entity, &mut out);
            self.warn(world, entity);
        }
        out
    }

    fn entity(&mut self, world: &World, root: Entity, entity: Entity, out: &mut Vec<u8>) {
        let mut count = 0;
        let mut parts = Vec::new();
        for (i, sent) in self.types.iter().enumerate().filter(|(_, sent)| entity != root || sent.goes_back) {
            let stamp = world.stamp(entity, sent.component);
            let written = match self.written.get_mut(&(entity, i)) {
                Some(written) => written,
                None if stamp.is_none() => continue,
                None => self.written.entry((entity, i)).or_insert(Written { stamp: None, bytes: None }),
            };
            if written.stamp != stamp {
                *written = Written { stamp, bytes: Some(component(world, root, entity, sent)) };
            }
            if let Some(bytes) = &written.bytes {
                count += 1;
                put_number(&mut parts, i as u64);
                put_bytes(&mut parts, bytes);
            }
        }
        let made_since = entity != root && !self.made_with.contains_key(&entity);
        if count == 0 && !made_since {
            return;
        }
        let Some(name) = SharedName::of(world, root, entity) else { return };
        let spawned = matches!(name, SharedName::Spawned(_));
        name.put(out);
        // Where it is, if the other end has to make it.
        let parent = world.get::<Parent>(entity).filter(|_| spawned).and_then(|p| SharedName::of(world, root, p.get()));
        out.push(u8::from(parent.is_some()));
        if let Some(parent) = parent {
            parent.put(out);
        }
        put_number(out, count);
        out.extend(parts);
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

/// The shared entities of the scene on `root` that can be called by a name.
fn shared(world: &World, root: Entity) -> impl Iterator<Item = Entity> + '_ {
    world.entities().filter(move |&e| !world.is_local(e) && world.scene_of(e) == root && has_name(world, e))
}

/// Not so what's made from another's components and not told apart (a CSG object's mesh): it's
/// each program's own, and nobody changes it.
fn has_name(world: &World, entity: Entity) -> bool {
    !world.is_made(entity) || world.made_from(entity).is_some()
}

/// What a client steps itself of the scene on `root`.
fn predicted(world: &World, root: Entity) -> impl Iterator<Item = Entity> + '_ {
    world.entities().filter(move |&e| world.is_predicted(e) && world.scene_of(e) == root && has_name(world, e))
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

/// One entity of a state, as read.
struct Told<'a> {
    name: SharedName,
    parent: Option<SharedName>,
    /// By the type's place in [`ComponentRegistry::sent`].
    components: Vec<(usize, &'a [u8])>,
}

/// Reads the states a [`StateWriter`] wrote, in a program of the same build (so the
/// registered types are the same), into the same scene.
#[derive(Default)]
pub struct StateReader {
    types: Vec<SentType>,
    root: Option<Entity>,
    /// What each was last told to be, so that only what's changed is changed.
    told: HashMap<(Entity, usize), Vec<u8>>,
    /// What each of the client's own ([`World::is_predicted`]) was made with. The host doesn't say
    /// what's still so there, and here it may not be.
    made_with: HashMap<Entity, HashMap<usize, Vec<u8>>>,
    /// Of those, each component as bytes, by which write of it that is.
    now: HashMap<(Entity, usize), (u64, Vec<u8>)>,
    /// Given another `Transform`.
    moved: Vec<Entity>,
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
        let new: Vec<Entity> = predicted(world, root).filter(|e| !self.made_with.contains_key(e)).collect();
        for entity in new {
            let types = self.types.iter().enumerate();
            let with = types.filter(|(_, sent)| world.stamp(entity, sent.component).is_some());
            let with = with.map(|(i, sent)| (i, component(world, root, entity, sent))).collect();
            self.made_with.insert(entity, with);
        }
    }

    /// Make the scene on `root` what `state` says: before a step, the world being as of the
    /// state's tick, as far as this client steps it itself ([`World::load_snapshot`]). What of that
    /// was wrong is put right, and returned. `None`: the state is nonsense, and nothing changed.
    pub fn read(&mut self, world: &mut World, root: Entity, state: &[u8]) -> Option<Corrected> {
        self.follow(world, root);
        let (gone, told) = parse(state, self.types.len())?;
        let mut names = SharedNames::new(world, root);
        for name in &gone {
            if let Some(entity) = names.find(world, name) {
                world.despawn(entity);
            }
        }
        // Those the host no longer has.
        let still: HashSet<u64> = told.iter().filter_map(|t| if let SharedName::Spawned(n) = t.name { Some(n) } else { None }).collect();
        let over: Vec<Entity> = names.spawned.iter().filter(|(n, _)| !still.contains(n)).map(|(_, &e)| e).collect();
        for entity in over {
            world.despawn(entity);
        }
        // All of them first: they may be under, or refer to, one another.
        for t in &told {
            if let SharedName::Spawned(number) = t.name
                && names.find(world, &t.name).is_none()
            {
                let entity = world.spawn();
                world.insert(entity, HostsEntity(number));
                names.spawned.insert(number, entity);
            }
        }
        for t in &told {
            let Some(entity) = names.find(world, &t.name) else { continue };
            if let Some(parent) = t.parent.as_ref().and_then(|parent| names.find(world, parent))
                && world.get::<Parent>(entity).map(|p| p.get()) != Some(parent)
            {
                world.insert(entity, Parent::new(parent));
            }
        }
        let mut own: HashMap<Entity, HashMap<usize, &[u8]>> = HashMap::new();
        for t in &told {
            let Some(entity) = names.find(world, &t.name) else { continue };
            if world.is_predicted(entity) {
                own.insert(entity, t.components.iter().copied().collect());
                continue;
            }
            for &(i, bytes) in &t.components {
                self.component(world, &mut names, entity, i, bytes);
            }
        }
        let corrected = self.correct(world, &mut names, &own);
        world.place_again(std::mem::take(&mut self.moved));
        self.told.retain(|(e, _), _| world.contains(*e));
        self.now.retain(|(e, _), _| world.contains(*e));
        self.made_with.retain(|e, _| world.contains(*e));
        Some(corrected)
    }

    /// Make this client's own what the host has: what `told` says, else as they were made.
    fn correct(&mut self, world: &mut World, names: &mut SharedNames, told: &HashMap<Entity, HashMap<usize, &[u8]>>) -> Corrected {
        let mut corrected = Corrected::default();
        let root = names.root;
        for entity in predicted(world, root).collect::<Vec<_>>() {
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
        let refers_to = (|| {
            let count = r.count()?;
            (0..count).map(|_| Some(if r.byte()? == 0 { None } else { Some(SharedName::read(&mut r)?) })).collect::<Option<Vec<_>>>()
        })();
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

/// A whole state: what's gone, and the entities. `types`: how many there are.
fn parse(state: &[u8], types: usize) -> Option<(Vec<SharedName>, Vec<Told<'_>>)> {
    let mut r = Reader(state);
    let gone = r.count()?;
    let gone = (0..gone).map(|_| SharedName::read(&mut r)).collect::<Option<_>>()?;
    let mut told = Vec::new();
    while !r.is_empty() {
        let name = SharedName::read(&mut r)?;
        let parent = if r.byte()? == 0 { None } else { Some(SharedName::read(&mut r)?) };
        let count = r.count()?;
        let mut components = Vec::with_capacity(count);
        for _ in 0..count {
            let i = usize::try_from(r.number()?).ok().filter(|&i| i < types)?;
            components.push((i, r.bytes()?));
        }
        told.push(Told { name, parent, components });
    }
    Some((gone, told))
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
    /// Looked for only once one is asked for: there may be thousands.
    made: Option<HashMap<(Entity, String), Entity>>,
}

impl SharedNames {
    /// Those of the scene on `root`.
    pub fn new(world: &World, root: Entity) -> Self {
        let placed = world.storage::<PrefabIndex>().into_iter().flat_map(|s| s.iter());
        let spawned = world.storage::<HostsEntity>().into_iter().flat_map(|s| s.iter());
        Self {
            root,
            placed: placed.map(|(e, i)| ((i.instance, i.index), e)).collect(),
            spawned: spawned.filter(|(e, _)| world.scene_of(*e) == root).map(|(e, n)| (n.0, e)).collect(),
            made: None,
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
        let untouched = writer.write(&host);
        assert_eq!(untouched, [0], "nothing's gone, and nothing's changed");
        for e in [h_monster, h_player, h_local] {
            host.insert(e, Health(f32::INFINITY));
        }
        host.insert(h_monster, Chases(h_player));
        host.insert(h_monster, Note(1));
        assert!(reader.read(&mut guest, root, &writer.write(&host)).is_some());
        let health = |guest: &World| [monster, player, local].map(|e| guest.get::<Health>(e).unwrap().0);
        assert_eq!(health(&guest), [f32::INFINITY, f32::INFINITY, 10.0], "not what's local");
        assert_eq!(guest.get::<Chases>(monster), Some(&Chases(player)), "the entity of the same name");
        assert_eq!(guest.get::<Note>(monster), None);
        // Taken away; and the one after may be the first that arrives.
        host.remove::<Chases>(h_monster);
        writer.write(&host);
        host.remove::<Health>(h_monster);
        let state = writer.write(&host);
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
            assert!(reader.read(&mut guest, root, &writer.write(&host)).is_some());
            assert_eq!(guest.len(), before + 2, "each once, and not the tile");
        }
        // The tile's as it was made, until something happens to it.
        assert!(!reader.told.keys().any(|(e, _)| *e == tile));
        host.insert(h_tile, Health(2.0));
        assert!(reader.read(&mut guest, root, &writer.write(&host)).is_some());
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
        assert!(reader.read(&mut guest, root, &writer.write(&host)).is_some());
        assert_eq!((guest.contains(arrow), guest.contains(bow), guest.contains(player)), (false, true, true));
        assert_eq!(guest.get::<Chases>(bow), Some(&Chases(arrow)), "at what's gone, as at the host's");
        // One of the scene's own.
        host.despawn(h_monster);
        assert!(reader.read(&mut guest, root, &writer.write(&host)).is_some());
        assert_eq!((guest.contains(monster), guest.contains(player)), (false, true));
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
        let state = writer.write(&host);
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
        let state = writer.write(&host);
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
        let state = writer.write(&host);
        assert_eq!(reader.read(&mut guest, root, &state).unwrap().components, 1);
        assert_eq!(guest.get::<Health>(player), Some(&Health(10.0)));
        assert_eq!(reader.read(&mut guest, root, &state), Some(Corrected::default()));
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
