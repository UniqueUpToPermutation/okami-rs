//! [`Snapshot`]: a world as it was, to go back to (docs/design/multiplayer.md
//! §2).

use std::{any::TypeId, collections::HashMap};

use crate::{
    Entity, Tags, World,
    entity::{Entities, Lease},
    storage::{AnyStorage, SparseSet, TypeMap},
    tags::TagSets,
};

/// Every entity of a [`World`] and every component they have, as they were
/// when it was taken ([`World::snapshot`]), to go back to
/// ([`World::load_snapshot`]).
///
/// **Every component type is in it**, with no list of those that count:
/// state that affects the game is always in components, so nothing can be
/// forgotten. What isn't in it: the asset section (what's loaded isn't the
/// game's state), and mail on its way.
///
/// While it's kept, no id of an entity in it is given to another, so an
/// entity despawned since comes back as itself: drop those no longer needed.
pub struct Snapshot {
    frame: Option<u64>,
    entities: Entities,
    storages: TypeMap<Box<dyn AnyStorage>>,
    tagged: TagSets,
    /// By component type, the changes no [`Changed`](crate::Changed) had told of yet: the last step's
    /// writes, which the next step hears of.
    untold: HashMap<TypeId, Vec<(Entity, bool)>>,
    /// Those that don't go back ([`World::stay`]), each with what it hangs under that does.
    locals: HashMap<Entity, Option<Entity>>,
    _lease: Lease,
}

impl Snapshot {
    /// The frame it's of ([`World::frame`]).
    pub fn frame(&self) -> Option<u64> {
        self.frame
    }

    /// How many entities are in it.
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Snapshot").field("frame", &self.frame).field("entities", &self.len()).finish_non_exhaustive()
    }
}

impl World {
    /// This world as it is now. Between steps: during one, what blocks have
    /// written isn't in it yet.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            // First: an id freed from now on is kept for it.
            _lease: Lease::take(),
            frame: self.frame,
            entities: self.entities.clone(),
            storages: self.storages.iter().map(|(&ty, s)| (ty, s.clone_box())).collect(),
            tagged: self.tagged.clone(),
            untold: self.tracks.iter().filter(|t| !t.log.is_empty()).map(|t| (t.component, t.log.clone())).collect(),
            locals: self.stay(),
        }
    }

    /// Go back to `snapshot`, one of this world: the same entities, under
    /// their own ids, with the same components, in the same order; the frame
    /// too ([`frame`](Self::frame)).
    ///
    /// It's a change like any other to those who follow the world: a
    /// [`Changed`](crate::Changed) and a [`DatabaseDelta`](crate::DatabaseDelta)
    /// say what's different from just before, and nothing else (a value
    /// nobody has written since isn't). So a cache made from components
    /// catches up by itself. A `Changed` also says what it had yet to when the snapshot was taken: the
    /// step after it hears what it heard the first time.
    ///
    /// Only what's shared goes back ([`Server`](crate::Server)). Local entities
    /// don't: those there are stay as they are (but for what
    /// [goes with the step](crate::Component::GOES_BACK)), and one that's gone stays
    /// gone, unless it went with what it was under.
    ///
    /// On a client, what [follows the host](Self::is_followed) doesn't go back either: it stays as the
    /// host said last.
    ///
    /// Histories ([`keep_history`](Self::keep_history)) start over.
    pub fn load_snapshot(&mut self, snapshot: &Snapshot) {
        let mut locals = self.stay();
        let since = self.entities.iter().filter(|e| !snapshot.entities.is_alive(*e) && !locals.contains_key(e));
        let since: Vec<Entity> = since.collect();
        for entity in since {
            self.despawn(entity);
        }
        // (Those just despawned took what was under them along: that comes
        // back here too.)
        locals.retain(|&e, _| self.contains(e));
        let (gone, left): (Vec<Entity>, Vec<Entity>) =
            snapshot.entities.iter().filter(|&e| !self.contains(e)).partition(|e| match snapshot.locals.get(e) {
                Some(under) => under.is_some_and(|under| !self.contains(under)),
                None => true,
            });
        for &entity in &gone {
            self.entities.revive(entity, snapshot.entities.is_owned(entity));
        }
        self.came_back(&gone);

        for (ty, storage) in &snapshot.storages {
            if !self.storages.contains_key(ty) {
                self.storages.insert(*ty, storage.empty_box());
            }
        }
        let mut changed = Vec::new();
        for (ty, now) in &mut self.storages {
            changed.clear();
            let then = snapshot.storages.get(ty).map(|s| &**s);
            // As it was then, but for the locals: as they are.
            let with_locals = (!locals.is_empty() || !left.is_empty()).then(|| {
                let mut then = then.map_or_else(|| now.empty_box(), AnyStorage::clone_box);
                left.iter().for_each(|&e| then.remove_entity(e));
                let stays = |e: &&Entity| !(now.goes_back() && then.contains_entity(**e));
                let stay: Vec<Entity> = locals.keys().filter(stays).copied().collect();
                stay.into_iter().for_each(|e| then.copy_entity(&**now, e));
                then
            });
            let then = with_locals.as_deref().or(then);
            now.differences(then, &mut |entity, had| changed.push((entity, had)));
            if changed.is_empty() && then.is_none_or(|then| now.same_order(then)) {
                continue;
            }
            *now = match with_locals {
                Some(then) => then,
                None => snapshot.storages.get(ty).map_or_else(|| now.empty_box(), |then| then.clone_box()),
            };
            Self::log_changes(&mut self.tracks, &mut self.watches, *ty, &changed);
        }
        for track in self.tracks.iter_mut().filter(|track| !track.fresh) {
            let untold = snapshot.untold.get(&track.component).into_iter().flatten();
            let back = untold.filter(|(e, _)| !locals.contains_key(e) && !left.contains(e));
            // (After what's different, which knows whether it had one just now.)
            track.log.extend(back);
        }
        self.tagged = snapshot.tagged.clone();
        self.keep_locals(snapshot, locals.into_keys().chain(left));
        self.frame = snapshot.frame;
        for history in self.histories.values_mut() {
            history.clear();
        }
    }

    /// `locals` didn't go back with the rest: put them right in the tags' sets.
    fn keep_locals(&mut self, snapshot: &Snapshot, locals: impl Iterator<Item = Entity>) {
        let then = snapshot.storages.get(&TypeId::of::<Tags>()).and_then(|s| s.as_any().downcast_ref::<SparseSet<Tags>>());
        for entity in locals {
            if let Some(tags) = then.and_then(|then| then.get(entity)) {
                self.tagged.remove(entity, tags);
            }
            if let Some(tags) = self.get::<Tags>(entity).cloned() {
                self.tagged.add(entity, &tags);
            }
        }
        self.relist_children();
    }
}

#[cfg(test)]
mod tests {
    use crate::{Changed, Children, Component, DatabaseDelta, Entity, Parent, Server, Tags, World};

    #[derive(Clone, Debug, PartialEq)]
    struct Health(u32);
    impl Component for Health {}

    #[derive(Clone, Debug, PartialEq)]
    struct Place(f32);
    impl Component for Place {}

    type Both = (Health, Place);

    fn spawn(world: &mut World, health: u32) -> Entity {
        let e = world.spawn();
        world.insert(e, Health(health));
        world.insert(e, Server::default());
        e
    }

    #[test]
    fn what_was_yet_to_be_told_is_told_again() {
        let mut world = World::new();
        let mut changed = Changed::<Health>::default();
        world.take_changes(&mut changed);
        let (a, b) = (spawn(&mut world, 1), spawn(&mut world, 2));
        let local = world.spawn();
        world.insert(local, Health(3));
        world.take_changes(&mut changed);
        // A step writes; the next hears of it.
        world.insert(a, Health(10));
        world.insert(local, Health(30));
        let snapshot = world.snapshot();
        world.take_changes(&mut changed);
        assert_eq!(changed.set(), [a, local]);
        world.insert(b, Health(20));
        world.take_changes(&mut changed);
        for _ in 0..2 {
            world.load_snapshot(&snapshot);
            world.take_changes(&mut changed);
            let mut told = changed.set().to_vec();
            told.sort_unstable();
            told.retain(|&e| e != b);
            assert_eq!(told, [a], "though it's the same now; and what's local heard already");
        }
    }

    #[test]
    fn a_world_goes_back_to_what_it_was() {
        let mut world = World::new();
        world.set_frame(7);
        let (a, b, c) = (spawn(&mut world, 1), spawn(&mut world, 2), spawn(&mut world, 3));
        world.insert(b, Parent::new(a));
        world.insert(b, Tags::new(["door"]));
        let snapshot = world.snapshot();
        assert_eq!((snapshot.frame(), snapshot.len()), (Some(7), 3));

        world.set_frame(9);
        world.insert(a, Health(10));
        world.insert(c, Place(1.0));
        world.remove::<Health>(c);
        // Under one spawned since, which goes, and what's under it with it.
        let later = spawn(&mut world, 4);
        world.insert(a, Parent::new(later));
        world.despawn(b);

        world.load_snapshot(&snapshot);
        assert_eq!(world.frame(), Some(7));
        assert_eq!(world.len(), 3);
        assert!(!world.contains(later));
        for (e, health) in [(a, 1), (b, 2), (c, 3)] {
            assert_eq!(world.get::<Health>(e), Some(&Health(health)));
        }
        assert_eq!(world.get::<Place>(c), None, "given since");
        assert_eq!(world.get::<Parent>(a), None);
        assert_eq!(world.get::<Children>(a).unwrap().as_slice(), [b]);
        assert!(world.tagged("door").is_some_and(|d| d.contains(&b)));
        // In the order they were: what blocks go through is the same again.
        assert_eq!(world.storage::<Health>().unwrap().entities(), [a, b, c]);

        // Again, from the same one.
        world.despawn(a);
        world.load_snapshot(&snapshot);
        assert_eq!(world.len(), 3);
        assert_eq!(world.get::<Parent>(b).map(|p| p.get()), Some(a));
    }

    #[test]
    fn only_what_differs_counts_as_changed() {
        let mut world = World::new();
        let (a, b, c) = (spawn(&mut world, 1), spawn(&mut world, 2), spawn(&mut world, 3));
        let mut changed = Changed::<Health>::default();
        world.take_changes(&mut changed);
        let snapshot = world.snapshot();

        world.insert(a, Health(5));
        world.despawn(b);
        let d = spawn(&mut world, 4);
        world.take_changes(&mut changed);
        world.load_snapshot(&snapshot);
        world.take_changes(&mut changed);
        let mut set = changed.set().to_vec();
        set.sort();
        let mut expected = vec![a, b];
        expected.sort();
        assert_eq!(set, expected, "not {c:?}, which nobody touched");
        assert_eq!(changed.removed(), [d]);

        world.load_snapshot(&snapshot);
        world.take_changes(&mut changed);
        assert!(changed.set().is_empty() && changed.removed().is_empty(), "it was that already");
    }

    #[test]
    fn a_mirror_follows_by_deltas() {
        let (mut world, mut mirror) = (World::new(), World::new());
        let mut delta = DatabaseDelta::<Both>::default();
        let mut follow = |world: &mut World, mirror: &mut World| {
            world.collect(&mut delta);
            mirror.apply_delta(&mut delta);
        };
        let (a, b) = (spawn(&mut world, 1), spawn(&mut world, 2));
        follow(&mut world, &mut mirror);
        let snapshot = world.snapshot();
        let same = |world: &World, mirror: &World| {
            assert_eq!(mirror.len(), 2);
            for e in [a, b] {
                assert!(mirror.contains(e));
                assert_eq!(mirror.get::<Health>(e), world.get::<Health>(e));
                assert_eq!(mirror.get::<Place>(e), None);
            }
        };

        // Gone in the mirror, then back in both.
        world.insert(b, Place(2.0));
        follow(&mut world, &mut mirror);
        world.despawn(b);
        spawn(&mut world, 3);
        follow(&mut world, &mut mirror);
        world.load_snapshot(&snapshot);
        follow(&mut world, &mut mirror);
        same(&world, &mirror);

        // Gone and back between two deltas: the mirror never hears it went,
        // but what it was given before goes.
        world.insert(b, Place(2.0));
        follow(&mut world, &mut mirror);
        world.despawn(b);
        world.load_snapshot(&snapshot);
        follow(&mut world, &mut mirror);
        same(&world, &mirror);
    }

    #[test]
    fn an_id_in_a_snapshot_isnt_given_away() {
        let mut world = World::new();
        let a = spawn(&mut world, 1);
        let snapshot = world.snapshot();
        world.despawn(a);
        // Any number of new ones, in any world, none of them at its index.
        let mut other = World::new();
        assert!((0..5000).all(|_| other.spawn().index() != a.index()));
        world.load_snapshot(&snapshot);
        assert!(world.contains(a));
        // Its own once more: despawned with nobody keeping it, it's freed.
        drop(snapshot);
        assert!(world.despawn(a));
    }
}
