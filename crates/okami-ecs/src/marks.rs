//! [`Client`], [`Predicted`] and [`PlayedBy`]: where an entity stands between a server and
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

/// On an entity a player plays, and everything under it: which player, from 1.
/// A scene holds as many as can play it, those but the first
/// [`Disabled`](crate::Disabled) until somebody joins.
///
/// On a client only its own ([`World::role`]) is [`Predicted`], whatever the
/// file says: what the others do there is known when the server tells.
///
/// ```toml
/// [entity.PlayedBy]
/// player = 2
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PlayedBy {
    pub player: u32,
}

impl Default for PlayedBy {
    fn default() -> Self {
        Self { player: 1 }
    }
}

impl Component for PlayedBy {}

/// What a program is to the others playing the same game
/// ([`World::role`]; docs/design/multiplayer.md §1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Role {
    /// Nobody else plays.
    #[default]
    Alone,
    /// Its world is the truth, and `player` plays in it directly.
    Host { player: u32 },
    /// It steps `player` ahead of what the host tells. A number the scene
    /// has no player for **spectates**: nothing is its own.
    Client { player: u32 },
}

impl World {
    /// `entity` or the nearest above it with a `T`.
    pub(crate) fn marked_by<T: Component>(&self, entity: Entity) -> Option<Entity> {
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
    /// [`Client`], nor [`PlayedBy`] another player than this client's own.
    pub fn is_predicted(&self, entity: Entity) -> bool {
        self.marked_by::<Predicted>(entity).is_some() && !self.is_client(entity) && !self.is_anothers(entity)
    }

    /// Whether `entity` is stepped only by the server: another player's, on a client.
    fn is_anothers(&self, entity: Entity) -> bool {
        matches!(self.role, Role::Client { player } if self.is_played_by_another(entity, player))
    }

    /// Whether `entity` is a player's ([`PlayedBy`]), and not `player`'s.
    fn is_played_by_another(&self, entity: Entity, player: u32) -> bool {
        self.marked_by::<PlayedBy>(entity).and_then(|e| self.get::<PlayedBy>(e)).is_some_and(|p| p.player != player)
    }

    /// What this program is to the others playing. It's about who's looking, not
    /// the game's state: snapshots don't have it.
    pub fn role(&self) -> Role {
        self.role
    }

    pub fn set_role(&mut self, role: Role) {
        self.role = role;
    }

    /// Whether the signals of the controllers here reach `entity`. Played alone,
    /// all do. A host's reach no other player's. A client's reach only what it steps
    /// ahead ([`is_predicted`](Self::is_predicted)), and its own [`Client`] entities.
    pub fn is_controlled_here(&self, entity: Entity) -> bool {
        match self.role {
            Role::Alone => true,
            Role::Host { player } => !self.is_played_by_another(entity, player),
            Role::Client { .. } => self.is_predicted(entity) || self.is_client(entity),
        }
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
    fn a_clients_and_a_hosts_keys_reach_only_their_own_player() {
        let mut world = World::new();
        let players = [1, 2].map(|number| {
            let player = spawn(&mut world, 0, None);
            world.insert(player, PlayedBy { player: number });
            world.insert(player, Predicted {});
            player
        });
        let hat = spawn(&mut world, 0, Some(players[1]));
        let (pad, cursor, score) = (spawn(&mut world, 0, None), spawn(&mut world, 0, None), spawn(&mut world, 0, None));
        world.insert(pad, Predicted {});
        world.insert(cursor, Client {});
        let all = [players[0], players[1], hat, pad, cursor, score];
        assert_eq!(all.map(|e| world.is_predicted(e)), [true, true, true, true, false, false], "alone");
        assert_eq!(all.map(|e| world.is_controlled_here(e)), [true; 6], "alone");
        world.set_role(Role::Host { player: 1 });
        assert_eq!(all.map(|e| world.is_predicted(e)), [true, true, true, true, false, false], "a host steps everybody");
        assert_eq!(all.map(|e| world.is_controlled_here(e)), [true, false, false, true, true, true]);
        world.set_role(Role::Client { player: 2 });
        assert_eq!(all.map(|e| world.is_predicted(e)), [false, true, true, true, false, false]);
        assert_eq!(all.map(|e| world.is_controlled_here(e)), [false, true, true, true, true, false]);
        let snapshot = world.snapshot();
        world.set_role(Role::Client { player: 1 });
        world.load_snapshot(&snapshot);
        assert_eq!(world.role(), Role::Client { player: 1 }, "not the game's state");
        world.set_role(Role::Client { player: 3 });
        assert_eq!(all.map(|e| world.is_controlled_here(e)), [false, false, false, true, true, false], "a spectator");
    }

    #[test]
    fn what_is_disabled_is_left_out_but_for_a_scenes_root() {
        let mut world = World::new();
        let scene = spawn(&mut world, 0, None);
        let player = spawn(&mut world, 0, Some(scene));
        let hat = spawn(&mut world, 0, Some(player));
        world.insert(hat, Tags::new(["hat"]));
        let ecs = crate::Ecs::new();
        *ecs.world_mut() = world;
        let mut query = crate::Query::<(N,)>::default();
        let mut found = |ecs: &crate::Ecs| {
            query.refresh_from(ecs);
            query.entities().to_vec()
        };
        ecs.world_mut().insert(scene, crate::Disabled {});
        assert_eq!(found(&ecs), [scene, player, hat], "only not looked at");
        ecs.world_mut().insert(player, crate::Disabled {});
        assert_eq!(found(&ecs), [scene]);
        assert!(ecs.world().is_hidden(hat) && !ecs.world().is_hidden(scene));
        ecs.world_mut().insert(scene, crate::Editing);
        assert_eq!(found(&ecs), [scene, player, hat], "worked on in the editor");
        ecs.world_mut().remove::<crate::Editing>(scene);
        ecs.world_mut().remove::<crate::Disabled>(player);
        assert_eq!(found(&ecs), [scene, player, hat]);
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
