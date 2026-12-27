//! The state of a scene played together, between the sim and the network
//! (docs/design/multiplayer.md §4): what the host sends ([`ShareState`]). What a client makes
//! of it is [`FollowHost`](crate::FollowHost)'s.

use std::sync::Arc;

use okami_block::{Block, In, Io, Outbox, Ports, Tag};
use okami_ecs::{Parent, Query, Role, StateWriter, Without};

use crate::{SIM_CLOCK, ScenePlay, SimStep};

/// What a scene's shared entities are after a tick ([`okami_ecs::StateWriter`]).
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
pub const SHARED_STATE: Tag<SceneState> = Tag::named("okami_sim::shared_state");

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
    pub state: Outbox<SceneState>,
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
            let bytes = self.writer.write(world).into();
            io.send(self.state, SceneState { play: play.number, tick: step.index - 1, bytes });
        }
    }
}
