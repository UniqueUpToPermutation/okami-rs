//! [`Server`], [`Client`] and [`PlayedBy`]: where an entity stands between a host and
//! its clients (docs/design/multiplayer.md §3), and what each means for a
//! world that's gone back to and stepped again.

use std::{
    any::TypeId,
    collections::{HashMap, HashSet},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{Children, Component, ComponentRegistry, Entity, Parent, World, WorldTransform};

/// On an entity everybody playing shares: the host's is the truth. It and
/// everything under it, but for what's [`Client`].
///
/// **Unmarked is local**: every program makes its own from the scene file and does with
/// it what it likes, and the others never hear. That's right for what shows (the camera,
/// the sky), for what turns the mouse into the game's signals, and for what never changes (the
/// ground: the host has it too). What changes the game and isn't marked goes its
/// own way in each program.
///
/// What isn't shared is **left alone when steps are stepped again**: going back
/// ([`World::load_snapshot`]) leaves it as it is, and it changes by new steps only.
///
/// ```toml
/// [entity.Server]
/// predicted = true     # what players are, touch or push
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Component)]
#[serde(deny_unknown_fields, default)]
pub struct Server {
    /// A client steps it ahead of the host, rather than wait to be told: it
    /// answers at once, and may be wrong, then corrected. The signals that enter it from
    /// outside (another workstream, a local entity) are recorded, to step again with.
    pub predicted: bool,
}


/// On an entity under a [`Server`] one that isn't shared after all: a sound, a name
/// over a player. It and everything under it are local, as if unmarked.
///
/// ```toml
/// [entity.Client]
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {}

impl Component for Client {}

/// On an entity a player plays, and everything under it: which player, from 1.
/// A scene holds as many as can play it, those but the first
/// [`Disabled`](crate::Disabled) until somebody joins.
///
/// On a client only its own ([`World::role`]) is predicted ([`Server`]), whatever the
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

/// On an entity made while playing, by what `by` did: a behaviour's timeline, an arrow.
/// It's shared as `by` is (local, predicted, another player's), wherever it's put.
///
/// It's also what it's **called in every program**: what a client made ahead of the host is the
/// host's own once that has made one of the same `key`. If the host made none in that tick, or not
/// that one, the client was wrong, and its goes. So `key` says when it was made (the scene's step),
/// and which of those of that step it is. (What something so made makes in turn is only shared as it is,
/// not called so.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnedBy {
    pub by: Entity,
    pub key: Arc<str>,
}

impl Component for SpawnedBy {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.by = map(self.by);
    }
}

/// How far up marks are looked for. (What another program sends may go round in a circle.)
const HIGHEST: usize = 10_000;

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
    /// `entity` or the nearest above it with a `T`. Cheap when nothing has one.
    pub fn marked_by<T: Component>(&self, entity: Entity) -> Option<Entity> {
        let marked = self.storage::<T>().filter(|s| !s.is_empty())?;
        self.up(entity).find(|&e| marked.contains(e))
    }

    /// `entity` and those above it that have a `T`, upwards: for what adds up,
    /// where [`marked_by`](Self::marked_by) is for what the nearest decides.
    /// Cheap when nothing has one.
    pub fn all_marked_by<T: Component>(&self, entity: Entity) -> impl Iterator<Item = Entity> {
        let marked = self.storage::<T>().filter(|s| !s.is_empty());
        marked.into_iter().flat_map(move |marked| self.up(entity).filter(|&e| marked.contains(e)))
    }

    /// `entity` and those above it, upwards: what it's under, or what [made it](SpawnedBy).
    fn up(&self, entity: Entity) -> impl Iterator<Item = Entity> {
        let above = |&e: &Entity| match self.get::<SpawnedBy>(e) {
            Some(spawned) => Some(spawned.by),
            None => self.get::<Parent>(e).map(|p| p.get()),
        };
        std::iter::successors(Some(entity), above).take(HIGHEST)
    }

    /// The mark `entity` is shared by: the nearest, its own or above it. `None`: it's
    /// local. Cheap when nothing is shared.
    pub fn server(&self, entity: Entity) -> Option<Server> {
        let marked = self.storage::<Server>().filter(|s| !s.is_empty())?;
        for e in self.up(entity) {
            // (Both on one entity: it says it isn't.)
            if self.get::<Client>(e).is_some() {
                return None;
            }
            if let Some(&server) = marked.get(e) {
                return Some(server);
            }
        }
        None
    }

    /// Whether `entity` is this program's alone: not shared ([`Server`]).
    pub fn is_local(&self, entity: Entity) -> bool {
        self.server(entity).is_none()
    }

    /// Whether `entity` is shared and stepped ahead of the host: marked so
    /// ([`Server::predicted`]), and on a client not [`PlayedBy`] another player, but for those
    /// [`predict_players`](Self::predict_players) says.
    pub fn is_predicted(&self, entity: Entity) -> bool {
        self.may_be_predicted(entity) && (!self.is_anothers(entity) || self.is_guessed(entity))
    }

    /// Whether `entity` is marked to be stepped ahead of the host ([`Server::predicted`]),
    /// whoever plays it.
    pub fn may_be_predicted(&self, entity: Entity) -> bool {
        self.server(entity).is_some_and(|server| server.predicted)
    }

    /// Whether `entity` is predicted, and nobody else's: what this program's keys and local
    /// entities may tell things.
    pub fn is_own(&self, entity: Entity) -> bool {
        self.is_predicted(entity) && !self.is_anothers(entity)
    }

    /// Whether `entity` is another player's, and this is a client.
    fn is_anothers(&self, entity: Entity) -> bool {
        matches!(self.role, Role::Client { player } if self.is_played_by_another(entity, player))
    }

    /// Whether `entity` is of another player who's [predicted too](Self::predict_players).
    fn is_guessed(&self, entity: Entity) -> bool {
        !self.guessed.is_empty() && self.marked_by::<PlayedBy>(entity).is_some_and(|e| self.guessed.contains(&e))
    }

    /// On a client, have these other players' entities (those with the [`PlayedBy`]) stepped
    /// ahead too, as if they went on doing what they do, and no others: while they and one's
    /// own touch, both must be of the same moment. Their keys are still theirs
    /// ([`is_own`](Self::is_own)). Snapshots don't have it, like the [`role`](Self::role).
    pub fn predict_players(&mut self, players: HashSet<Entity>) {
        self.guessed = players;
    }

    /// The other players' entities stepped ahead too ([`predict_players`](Self::predict_players)).
    pub fn predicted_players(&self) -> &HashSet<Entity> {
        &self.guessed
    }

    /// Whether `entity` is a player's ([`PlayedBy`]), and not `player`'s.
    fn is_played_by_another(&self, entity: Entity, player: u32) -> bool {
        self.marked_by::<PlayedBy>(entity).and_then(|e| self.get::<PlayedBy>(e)).is_some_and(|p| p.player != player)
    }

    /// Whether `entity` is a player's ([`PlayedBy`], on it or above it) who isn't the one
    /// playing here. Played alone: never.
    pub fn is_another_players(&self, entity: Entity) -> bool {
        match self.role {
            Role::Alone => false,
            Role::Host { player } | Role::Client { player } => self.is_played_by_another(entity, player),
        }
    }

    /// Whether `entity` is `player`'s ([`PlayedBy`], on it or above it).
    pub fn is_played_by(&self, entity: Entity, player: u32) -> bool {
        self.marked_by::<PlayedBy>(entity).and_then(|e| self.get::<PlayedBy>(e)).is_some_and(|p| p.player == player)
    }

    /// What this program is to the others playing. It's about who's looking, not
    /// the game's state: snapshots don't have it.
    pub fn role(&self) -> Role {
        self.role
    }

    pub fn set_role(&mut self, role: Role) {
        if self.role != role {
            self.guessed.clear();
        }
        self.role = role;
        self.hosts = match role {
            Role::Client { .. } => ComponentRegistry::sent().into_iter().map(|sent| sent.component).collect(),
            _ => HashSet::new(),
        };
    }

    /// Whether `entity` is as the host says, not stepped here: this is a client, and
    /// it's shared, and not predicted.
    pub fn is_followed(&self, entity: Entity) -> bool {
        matches!(self.role, Role::Client { .. }) && !self.is_local(entity) && !self.is_predicted(entity)
    }

    /// Whether this step mustn't make `entity`, or take it away: it's
    /// [left alone](Self::is_left_alone), or the host's to do. (Not asked of what's
    /// [derived](crate::Store#whats-derived).)
    pub(crate) fn is_out_of_reach(&self, entity: Entity) -> bool {
        self.is_left_alone(entity) || self.is_followed(entity)
    }

    /// Whether the signals of the controllers here reach `entity`. Played alone,
    /// all do. A host's reach no other player's. A client's reach only what it steps
    /// ahead and is nobody else's ([`is_own`](Self::is_own)), and its own local entities.
    pub fn is_controlled_here(&self, entity: Entity) -> bool {
        match self.role {
            Role::Alone => true,
            Role::Host { player } => !self.is_played_by_another(entity, player),
            Role::Client { .. } => self.is_own(entity) || self.is_local(entity),
        }
    }

    /// Whether this frame was stepped before, and the world gone back since
    /// ([`load_snapshot`](Self::load_snapshot)).
    pub fn is_again(&self) -> bool {
        self.again
    }

    /// Whether this step mustn't touch `entity`: it's local, and the step
    /// is one stepped again. Database store drops what's written to it, but
    /// for what's [derived](crate::Store#whats-derived) and its [`WorldTransform`], which follows what it's under.
    pub fn is_left_alone(&self, entity: Entity) -> bool {
        self.again && self.is_local(entity)
    }

    /// Whether this step's writes of `T` to `entity` are dropped: it's
    /// [left alone](Self::is_left_alone), or [follows the host](Self::is_followed) and `T` is
    /// what the host sends; but for what's [derived](crate::Store#whats-derived). (What it doesn't is each program's own, on any entity: what
    /// a block notes there for itself.)
    pub(crate) fn drops<T: Component>(&self, entity: Entity) -> bool {
        self.drops_type(entity, TypeId::of::<T>(), T::GOES_BACK)
    }

    pub(crate) fn drops_type(&self, entity: Entity, ty: TypeId, goes_back: bool) -> bool {
        if goes_back || ty == TypeId::of::<WorldTransform>() {
            return false;
        }
        self.is_left_alone(entity) || (self.hosts.contains(&ty) && self.is_followed(entity))
    }

    /// The frame is `frame` now: is it one that was stepped already? From 0
    /// again is another game.
    pub(crate) fn note_frame(&mut self, frame: u64) {
        if self.frame == Some(frame) {
            // Still the same one: its step began by changing the world itself.
            return;
        }
        self.again = frame != 0 && self.newest.is_some_and(|newest| frame <= newest);
        if !self.again {
            self.newest = Some(frame);
        }
    }

    /// The next frame is the one after `frame`, and those up to `newest` count as stepped
    /// already ([`is_again`](Self::is_again)), whatever they were called here before: a client goes by
    /// the host's.
    pub fn resume_frames(&mut self, frame: u64, newest: u64) {
        if self.frame != Some(frame) {
            self.histories.values_mut().for_each(|history| history.clear());
        }
        (self.frame, self.newest) = (Some(frame), Some(newest));
    }

    /// Every entity that doesn't go back with a snapshot, each with the nearest above it that does
    /// (`None`: none does): the local ones, and on a client those that
    /// [follow the host](Self::is_followed), who has said since what they are.
    pub(crate) fn stay(&self) -> HashMap<Entity, Option<Entity>> {
        let mut stay = HashMap::new();
        // From the top down, so each is looked at once: with whether what it's under is
        // shared, and the nearest above that is.
        let roots = self.entities().filter(|&e| self.get::<Parent>(e).is_none());
        let mut stack: Vec<(Entity, bool, Option<Entity>)> = roots.map(|e| (e, false, None)).collect();
        while let Some((e, under_shared, above)) = stack.pop() {
            let shared = match self.get::<SpawnedBy>(e) {
                Some(_) => !self.is_local(e),
                None => self.get::<Client>(e).is_none() && (under_shared || self.get::<Server>(e).is_some()),
            };
            let goes_back = shared && !self.is_followed(e);
            if !goes_back {
                stay.insert(e, above);
            }
            let above = if goes_back { Some(e) } else { above };
            stack.extend(self.get::<Children>(e).into_iter().flat_map(|c| c.iter()).map(|c| (c, shared, above)));
        }
        stay
    }

    /// Local entities stayed as they are while the shared ones went back, so
    /// either may be under another's in a list that says otherwise: have every parent
    /// list those that say it's theirs.
    pub(crate) fn relist_children(&mut self) {
        let mut under: HashMap<Entity, HashSet<Entity>> = HashMap::new();
        for (child, parent) in self.storage::<Parent>().into_iter().flat_map(|s| s.iter()) {
            under.entry(parent.get()).or_default().insert(child);
        }
        let listed = self.storage::<Children>().into_iter().flat_map(|s| s.iter());
        let extra: Vec<(Entity, Entity)> = listed
            .flat_map(|(parent, list)| list.iter().map(move |child| (parent, child)))
            .filter(|(parent, child)| !under.get_mut(parent).is_some_and(|under| under.remove(child)))
            .collect();
        for (parent, child) in extra {
            self.unlink_child(parent, child);
        }
        // Those left aren't listed.
        let mut missing: Vec<(Entity, Entity)> =
            under.into_iter().flat_map(|(parent, children)| children.into_iter().map(move |child| (parent, child))).collect();
        missing.sort_unstable();
        for (parent, child) in missing {
            if self.contains(parent) {
                self.link_child(parent, child);
            }
        }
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
    fn marks_go_down_the_tree_and_the_nearest_counts() {
        let mut world = World::new();
        let player = spawn(&mut world, 0, None);
        let body = spawn(&mut world, 0, Some(player));
        let sound = spawn(&mut world, 0, Some(player));
        let other = spawn(&mut world, 0, None);
        let score = spawn(&mut world, 0, Some(body));
        assert!(world.is_local(player), "unmarked");
        world.insert(player, Server { predicted: true });
        world.insert(score, Server { predicted: false });
        world.insert(sound, Client {});
        let all = [player, body, score, sound, other];
        assert_eq!(all.map(|e| world.is_predicted(e)), [true, true, false, false, false]);
        assert_eq!(all.map(|e| world.is_local(e)), [false, false, false, true, true]);
        assert_eq!(world.stay(), HashMap::from([(sound, Some(player)), (other, None)]));
        // A client doesn't step the score: it's as the host said last.
        world.set_role(Role::Client { player: 1 });
        assert_eq!(world.stay(), HashMap::from([(sound, Some(player)), (other, None), (score, Some(body))]));
    }

    #[test]
    fn a_clients_and_a_hosts_keys_reach_only_their_own_player() {
        let mut world = World::new();
        let players = [1, 2].map(|number| {
            let player = spawn(&mut world, 0, None);
            world.insert(player, PlayedBy { player: number });
            world.insert(player, Server { predicted: true });
            player
        });
        let hat = spawn(&mut world, 0, Some(players[1]));
        let (pad, cursor, score) = (spawn(&mut world, 0, None), spawn(&mut world, 0, None), spawn(&mut world, 0, None));
        world.insert(pad, Server { predicted: true });
        world.insert(score, Server::default());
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
        assert!(!ecs.world().is_hidden(hat), "still seen and heard");
        let mut seen = crate::Query::<crate::EvenDisabled<(N,)>>::default();
        seen.refresh_from(&ecs);
        assert_eq!(seen.entities(), [scene, player, hat]);
        ecs.world_mut().insert(player, PlayedBy { player: 2 });
        assert!(ecs.world().is_hidden(hat) && !ecs.world().is_hidden(scene), "a player nobody plays isn't");
        ecs.world_mut().insert(scene, crate::Editing);
        assert_eq!(found(&ecs), [scene, player, hat], "worked on in the editor");
        ecs.world_mut().remove::<crate::Editing>(scene);
        ecs.world_mut().remove::<crate::Disabled>(player);
        assert_eq!(found(&ecs), [scene, player, hat]);
    }

    #[test]
    fn going_back_leaves_what_is_local_as_it_is() {
        let mut world = World::new();
        // Unmarked, as a scene's root is.
        let level = spawn(&mut world, 1, None);
        let camera = spawn(&mut world, 1, Some(level));
        world.insert(camera, Tags::new(["old"]));
        let gone = spawn(&mut world, 1, Some(level));
        let [player, crate_] = [true, false].map(|predicted| {
            let e = spawn(&mut world, 1, Some(level));
            world.insert(e, Server { predicted });
            e
        });
        let sound = spawn(&mut world, 1, Some(player));
        world.insert(sound, Client {});
        let snapshot = world.snapshot();

        for e in [level, camera, crate_] {
            world.insert(e, N(2));
        }
        world.insert(camera, Tags::new(["new"]));
        // Its own doing: it stays gone. The sound went with what it's under.
        world.despawn(gone);
        world.despawn(player);
        let timeline = spawn(&mut world, 2, Some(level));
        let shared = spawn(&mut world, 2, Some(level));
        world.insert(shared, Server::default());

        for _ in 0..2 {
            world.load_snapshot(&snapshot);
            let n = |e| world.get::<N>(e).map(|n| n.0);
            let all = [level, camera, gone, player, crate_, sound, timeline, shared];
            assert_eq!(all.map(n), [Some(2), Some(2), None, Some(1), Some(1), Some(1), Some(2), None]);
            assert!(!world.contains(gone) && !world.contains(shared));
            let mut under = world.get::<Children>(level).unwrap().as_slice().to_vec();
            under.sort();
            let mut expected = vec![camera, player, crate_, timeline];
            expected.sort();
            assert_eq!(under, expected);
            assert_eq!(world.get::<Children>(player).unwrap().as_slice(), [sound]);
            assert!(world.tagged("old").is_none() && world.tagged("new").unwrap().contains(&camera));
        }
        assert!(world.despawn(level));
        assert!(world.is_empty(), "all of it hangs under the level still");
    }

    #[test]
    fn what_goes_with_the_step_goes_back_wherever_it_is() {
        #[derive(Clone, Debug, PartialEq)]
        struct Clock(u32);
        impl Component for Clock {
            const GOES_BACK: bool = true;
        }
        let mut world = World::new();
        let level = spawn(&mut world, 1, None);
        world.insert(level, Clock(1));
        let snapshot = world.snapshot();
        world.insert(level, Clock(2));
        world.insert(level, N(2));
        let later = spawn(&mut world, 1, None);
        world.insert(later, Clock(7));
        world.load_snapshot(&snapshot);
        assert_eq!((world.get(level), world.get(level)), (Some(&Clock(1)), Some(&N(2))));
        assert_eq!(world.get(later), Some(&Clock(7)), "it had none then: its own");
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
