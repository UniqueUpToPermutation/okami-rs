//! The state of a scene played together, between the sim and the network
//! (docs/design/multiplayer.md §4): what the host sends ([`ShareState`]), and what a
//! client makes of it ([`FollowHost`]).

use std::{collections::BTreeMap, sync::Arc};

use okami_block::{Block, In, Io, Outbox, Ports, Tag};
use okami_ecs::{Entity, Parent, Query, Role, StateReader, StateWriter, Without, World};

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

/// States waiting to begin with, and more than which they're too old to wait for.
const START: usize = 2;
const MOST: usize = 5;

/// Makes a client's world what the host says, a tick of the host's for each of its own.
///
/// They come unevenly, so a few wait here, and what others do goes smoothly, a few
/// ticks late: it starts once [`START`] are here, and skips ahead when more than
/// [`MOST`] are (this clock is the slower). None here: everything shared stands still, and
/// it starts again likewise. One that's lost is skipped: each is whole.
///
/// Part of the sim's Begin ([`SimBegin`](crate::SimBegin)): it changes the world between steps.
#[derive(Default)]
pub struct FollowHost {
    reader: StateReader,
    /// By play and tick.
    waiting: BTreeMap<(u64, u64), Arc<[u8]>>,
    going: bool,
    /// The last one the world was made.
    last: (u64, u64),
}

impl FollowHost {
    pub fn hear(&mut self, state: SceneState) {
        self.waiting.insert((state.play, state.tick), state.bytes);
        // A scene that takes long to load.
        while self.waiting.len() > 4 * MOST {
            self.waiting.pop_first();
        }
    }

    /// As tick `index` begins: the host's next, if this is a client.
    pub fn tick(&mut self, world: &mut World, index: u64) {
        if !matches!(world.role(), Role::Client { .. }) {
            // (Joining again, perhaps another program: its numbers begin again.)
            (self.going, self.last) = (false, (0, 0));
            self.waiting.clear();
            return;
        }
        // (Not one of its own, from before it joined.)
        let playing = world.storage::<ScenePlay>().and_then(|s| s.iter().find(|(_, p)| p.from_host).map(|(e, p)| (e, p.number)));
        let Some((root, play)): Option<(Entity, u64)> = playing else { return };
        let Some(bytes) = self.next(play) else { return };
        // This tick's changes, so they're drawn on their way like what's stepped here.
        world.set_frame(index);
        if !self.reader.read(world, root, &bytes) {
            log::warn!("sim: the host's state can't be read");
        }
    }

    fn next(&mut self, play: u64) -> Option<Arc<[u8]>> {
        // Of an earlier play, or older than what's here.
        self.waiting.retain(|&at, _| at.0 >= play && at > self.last);
        let mut here = self.waiting.range((play, 0)..=(play, u64::MAX)).count();
        if here == 0 || (!self.going && here < START) {
            self.going = false;
            return None;
        }
        self.going = true;
        if here > MOST {
            while here > START {
                self.waiting.pop_first();
                here -= 1;
            }
        }
        let (at, bytes) = self.waiting.pop_first()?;
        self.last = at;
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_go_by_one_a_tick_however_they_come() {
        let mut follow = FollowHost::default();
        let hear = |follow: &mut FollowHost, play, tick: u8| {
            follow.hear(SceneState { play, tick: tick.into(), bytes: [tick].into() });
        };
        let next = |follow: &mut FollowHost, play| follow.next(play).map(|bytes| bytes[0]);
        hear(&mut follow, 1, 7);
        assert_eq!(next(&mut follow, 1), None, "one isn't enough to begin");
        // Out of order, one lost.
        [10, 9].into_iter().for_each(|tick| hear(&mut follow, 1, tick));
        assert_eq!([(); 4].map(|()| next(&mut follow, 1)), [Some(7), Some(9), Some(10), None]);
        // Too late; and again only when there are two.
        [8, 12].into_iter().for_each(|tick| hear(&mut follow, 1, tick));
        assert_eq!(next(&mut follow, 1), None);
        // Many at once: on to the newest but one.
        (13..=20).for_each(|tick| hear(&mut follow, 1, tick));
        assert_eq!([(); 3].map(|()| next(&mut follow, 1)), [Some(19), Some(20), None]);
        // The next play, while this one still goes on here.
        [3, 4].into_iter().for_each(|tick| hear(&mut follow, 2, tick));
        assert_eq!(next(&mut follow, 1), None);
        assert_eq!([(); 2].map(|()| next(&mut follow, 2)), [Some(3), Some(4)]);
    }
}
