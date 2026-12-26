//! [`Client`] and [`Predicted`]: where an entity stands between a server and
//! its clients (docs/design/multiplayer.md §3), and what each means for a
//! world that's gone back to and stepped again.

use std::{any::TypeId, collections::HashMap};

use serde::{Deserialize, Serialize};

use crate::{Children, Component, Entity, Parent, World, WorldTransform};

/// On an entity that's only this client's: what shows, and what turns the
/// mouse into the game's signals. It and everything under it. The server
/// hasn't got it, and it's **left alone when steps are stepped again**: going
/// back ([`World::load_snapshot`]) leaves it as it is, and it changes by new
/// steps only.
///
/// ```toml
/// [entity.Client]
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {}

impl Component for Client {}

/// On an entity a client steps ahead of the server, rather than wait to be
/// told: players, and what they touch or push. It and everything under it, but
/// for what's [`Client`]. The signals that enter it from outside (another
/// workstream, a `Client` entity) are recorded, to step again with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Predicted {}

impl Component for Predicted {}

impl World {
    /// `entity` or the nearest above it with a `T`.
    fn marked_by<T: Component>(&self, entity: Entity) -> Option<Entity> {
        let marked = self.storage::<T>().filter(|s| !s.is_empty())?;
        let mut at = Some(entity);
        while let Some(e) = at {
            if marked.contains(e) {
                return Some(e);
            }
            at = self.get::<Parent>(e).map(|p| p.get());
        }
        None
    }

    /// Whether `entity` is this client's alone: it or an ancestor is
    /// [`Client`]. Cheap when nothing is.
    pub fn is_client(&self, entity: Entity) -> bool {
        self.marked_by::<Client>(entity).is_some()
    }

    /// Whether `entity` is [`Predicted`]: it or an ancestor, and it isn't
    /// [`Client`].
    pub fn is_predicted(&self, entity: Entity) -> bool {
        self.marked_by::<Predicted>(entity).is_some() && !self.is_client(entity)
    }

    /// Whether this frame was stepped before, and the world gone back since
    /// ([`load_snapshot`](Self::load_snapshot)).
    pub fn is_again(&self) -> bool {
        self.again
    }

    /// Whether this step mustn't touch `entity`: it's [`Client`], and the step
    /// is one stepped again. Database store drops what's written to it, but
    /// for its [`WorldTransform`], which follows what it's under.
    pub fn is_left_alone(&self, entity: Entity) -> bool {
        self.again && self.is_client(entity)
    }

    /// Whether this step's writes of `T` to `entity` are dropped.
    pub(crate) fn drops<T: Component>(&self, entity: Entity) -> bool {
        TypeId::of::<T>() != TypeId::of::<WorldTransform>() && self.is_left_alone(entity)
    }

    /// The frame is `frame` now: is it one that was stepped already? From 0
    /// again is another game.
    pub(crate) fn note_frame(&mut self, frame: u64) {
        self.again = frame != 0 && self.newest.is_some_and(|newest| frame <= newest);
        if !self.again {
            self.newest = Some(frame);
        }
    }

    /// Every [`Client`] entity, each with the nearest above it that isn't
    /// (`None`: none is).
    pub(crate) fn clients(&self) -> HashMap<Entity, Option<Entity>> {
        let mut clients = HashMap::new();
        let mut stack = Vec::new();
        for &marked in self.storage::<Client>().map_or(&[][..], |s| s.entities()) {
            let parent = |e| self.get::<Parent>(e).map(|p| p.get());
            let mut above = parent(marked);
            while let Some(client) = above.and_then(|e| self.marked_by::<Client>(e)) {
                above = parent(client);
            }
            stack.push(marked);
            while let Some(e) = stack.pop() {
                clients.insert(e, above);
                stack.extend(self.get::<Children>(e).into_iter().flat_map(|c| c.iter()));
            }
        }
        clients
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tags;

    #[derive(Clone, Debug, PartialEq)]
    struct N(u32);
    impl Component for N {}

    fn spawn(world: &mut World, n: u32, parent: Option<Entity>) -> Entity {
        let e = world.spawn();
        world.insert(e, N(n));
        if let Some(parent) = parent {
            world.insert(e, Parent::new(parent));
        }
        e
    }

    #[test]
    fn marks_go_down_the_tree_and_client_wins() {
        let mut world = World::new();
        let player = spawn(&mut world, 0, None);
        let body = spawn(&mut world, 0, Some(player));
        let sound = spawn(&mut world, 0, Some(player));
        let other = spawn(&mut world, 0, None);
        world.insert(player, Predicted {});
        world.insert(sound, Client {});
        assert_eq!([player, body, sound, other].map(|e| world.is_predicted(e)), [true, true, false, false]);
        assert_eq!([player, body, sound, other].map(|e| world.is_client(e)), [false, false, true, false]);
        assert_eq!(world.clients(), HashMap::from([(sound, Some(player))]));
    }

    #[test]
    fn going_back_leaves_the_clients_as_they_are() {
        let mut world = World::new();
        let level = spawn(&mut world, 1, None);
        let camera = spawn(&mut world, 1, Some(level));
        world.insert(camera, Client {});
        world.insert(camera, Tags::new(["old"]));
        let gone = spawn(&mut world, 1, Some(level));
        world.insert(gone, Client {});
        let player = spawn(&mut world, 1, Some(level));
        let sound = spawn(&mut world, 1, Some(player));
        world.insert(sound, Client {});
        let snapshot = world.snapshot();

        world.insert(level, N(2));
        world.insert(camera, N(2));
        world.insert(camera, Tags::new(["new"]));
        // Its own doing: it stays gone. The other went with what it's under.
        world.despawn(gone);
        world.despawn(player);
        let timeline = spawn(&mut world, 2, Some(level));
        world.insert(timeline, Client {});
        let shared = spawn(&mut world, 2, Some(level));

        for _ in 0..2 {
            world.load_snapshot(&snapshot);
            let n = |e| world.get::<N>(e).map(|n| n.0);
            assert_eq!([level, camera, gone, player, sound, timeline, shared].map(n), [
                Some(1),
                Some(2),
                None,
                Some(1),
                Some(1),
                Some(2),
                None
            ]);
            assert!(!world.contains(gone) && !world.contains(shared));
            let mut under = world.get::<Children>(level).unwrap().as_slice().to_vec();
            under.sort();
            let mut expected = vec![camera, player, timeline];
            expected.sort();
            assert_eq!(under, expected);
            assert!(world.tagged("old").is_none() && world.tagged("new").unwrap().contains(&camera));
        }
        assert!(world.despawn(level));
        assert!(world.is_empty(), "the timeline hangs under the level still");
    }

    #[test]
    fn a_frame_stepped_already_is_again() {
        let mut world = World::new();
        let again = |world: &mut World, frame| {
            world.set_frame(frame);
            world.is_again()
        };
        assert!(!again(&mut world, 0) && !again(&mut world, 1) && !again(&mut world, 2));
        let snapshot = world.snapshot();
        assert!(!again(&mut world, 3) && !again(&mut world, 4));
        world.load_snapshot(&snapshot);
        assert!(again(&mut world, 3) && again(&mut world, 4) && !again(&mut world, 5));
        assert!(!again(&mut world, 0) && !again(&mut world, 1), "another game");
    }
}
