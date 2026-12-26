//! Who's playing: the scene's players ([`PlayedBy`]) switched on and off as people join and
//! leave ([`PlayerChange`]; docs/design/multiplayer.md §3).

use std::collections::BTreeMap;

use okami_block::{Block, In, Inbox, Io, Out, Ports, Tag};
use okami_ecs::{Disabled, PlayedBy, Query, Store};

/// Where the sim hears who joins and leaves
/// (`#[outbox(requests = PLAYERS)] players: Outbox<PlayerChange>`). The server's:
/// its clients get it with the state.
pub const PLAYERS: Tag<PlayerChange> = Tag::named("okami_sim::players");

/// Where a client's sim hears which player ([`PlayedBy`]) is its own
/// (`World::own_player`); `None`: it left the server, and is played alone. A
/// number the scene has no player for **spectates**: nothing is its own, so its
/// controllers reach nobody.
pub const OWN_PLAYER: Tag<Option<u32>> = Tag::named("okami_sim::own_player");

/// Somebody joined, or left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerChange {
    /// The player of this number ([`PlayedBy::player`]) is played from now on.
    Joined(u32),
    /// Nobody plays it any more.
    Left(u32),
}

/// Switches a scene's players on when somebody joins to play them, and off when
/// they leave.
///
/// Takes [`Disabled`] off what's [`PlayedBy`] a number that joined, and puts it on
/// what's played by one that left ([`PLAYERS`]), in this scene and the ones after it. A
/// number nobody has said anything of is as the scene file has it: the first
/// player on, the others off.
///
/// Who's connected is kept here, not in the world: it's what happened outside.
/// What it does to the game is in the world, so a step stepped again has it
/// from the snapshot, and nothing is changed here.
#[derive(Ports, Default)]
pub struct Players {
    #[inbox(capacity = 16, provides = PLAYERS)]
    pub changes: Inbox<PlayerChange>,
    /// For the world: queries don't match those switched off.
    #[input]
    pub world: In<Query<(PlayedBy,)>>,
    #[output]
    pub disabled: Out<Store<Disabled>>,
    /// By number, whether somebody plays it.
    #[state]
    here: BTreeMap<u32, bool>,
}

#[okami_block::block]
impl Block for Players {
    fn process(&mut self, io: &Io) {
        self.here.extend(io.receive(self.changes).map(|change| match change {
            PlayerChange::Joined(number) => (number, true),
            PlayerChange::Left(number) => (number, false),
        }));
        let query = io.read(self.world);
        let view = query.view();
        let Some(world) = view.world().filter(|w| !self.here.is_empty() && !w.is_again()) else { return };
        let mut disabled = io.write(self.disabled);
        for (entity, player) in world.storage::<PlayedBy>().into_iter().flat_map(|s| s.iter()) {
            let Some(&here) = self.here.get(&player.player).filter(|_| !world.is_excluded(entity)) else { continue };
            match (here, world.get::<Disabled>(entity).is_some()) {
                (true, true) => disabled.remove(entity),
                (false, false) => disabled.set(entity, Disabled {}),
                _ => {}
            }
        }
    }
}
