//! The state of a scene played together, between the sim and the network
//! (docs/design/multiplayer.md §4): what the host sends ([`ShareState`]). What a client makes
//! of it is [`FollowHost`](crate::FollowHost)'s.

use std::sync::Arc;

use okami_block::{Block, In, Io, Outbox, Ports, Tag};
use okami_ecs::{Parent, Query, Role, SceneChanges, StateWriter, Without};

use crate::{SIM_CLOCK, ScenePlay, SimStep};

/// A scene's shared entities after a tick, and since when each is as it is
/// ([`okami_ecs::StateWriter`]): what the network sends each client a [`SceneState`] from.
#[derive(Debug, Clone)]
pub struct SharedScene {
    /// Which play of a scene ([`ScenePlay`]).
    pub play: u64,
    pub changes: Arc<SceneChanges>,
}

/// Which state a client has: the host needn't say again what was so by then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateHeld {
    pub play: u64,
    pub tick: u64,
}

/// What a client is sent of a tick: what the scene's shared entities are after it, but for what
/// it has already ([`okami_ecs::SceneChanges::since`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneState {
    /// Of which play of a scene ([`ScenePlay`]).
    pub play: u64,
    /// After which of the host's ticks.
    pub tick: u64,
    pub bytes: Arc<[u8]>,
}

/// Each tick's state, from the host's sim, for the network to send
/// (`#[inbox(requests = SHARED_STATE)]`).
pub const SHARED_STATE: Tag<SharedScene> = Tag::named("okami_sim::shared_state");

/// From a client's sim, for the network to tell the host: which state it has now, each time it's another
/// (`#[inbox(requests = STATE_HELD)]`). `None`: none.
pub const STATE_HELD: Tag<Option<StateHeld>> = Tag::named("okami_sim::state_held");

/// Where a client's sim hears the host's states (`#[outbox(requests = HOSTS_STATE)]`).
pub const HOSTS_STATE: Tag<SceneState> = Tag::named("okami_sim::hosts_state");

/// On a host, mails each tick's state of the scene played ([`SHARED_STATE`]): what
/// the entities marked [`Server`](okami_ecs::Server) are as the step begins, which
/// is after the tick before.
///
/// Whatever this program is, it takes note of a scene as it's made, since what's sent is what
/// has changed from then on, and somebody may join later.
#[derive(Ports, Default)]
pub struct ShareState {
    #[input(requests = SIM_CLOCK)]
    pub clock: In<SimStep>,
    #[input]
    pub scenes: In<Query<(ScenePlay, Without<Parent>)>>,
    #[outbox(provides = SHARED_STATE)]
    pub state: Outbox<SharedScene>,
    writer: StateWriter,
}

#[okami_block::block]
impl Block for ShareState {
    fn process(&mut self, io: &Io) {
        let scenes = io.read(self.scenes);
        let view = scenes.view();
        let (Some(world), Some((root, (play, _)))) = (view.world(), view.iter().next()) else { return };
        self.writer.follow(world, root);
        let step = *io.read(self.clock);
        if step.numbered && step.index > 0 && matches!(world.role(), Role::Host { .. }) {
            let changes = self.writer.write(world, step.index - 1, step.dt).into();
            io.send(self.state, SharedScene { play: play.number, changes });
        }
    }
}
