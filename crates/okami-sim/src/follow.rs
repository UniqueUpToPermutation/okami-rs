//! A client's ticks (docs/design/multiplayer.md §6): ahead of the host, by what the network
//! takes ([`Lead`]), and put right by each state the host sends ([`FollowHost`]).

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::Arc,
    time::Duration,
};

use okami_block::Tag;
use okami_core::Instant;
use okami_ecs::{Children, Component, Corrected, Correction, Corrections, Entity, PutRight, Role, Snapshot, StateReader, World, WorldTransform};

use crate::{ScenePlay, SceneState, StateHeld, near::Near};

/// How early a client's input came to the host ([`INPUT_SPARE`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputSpare {
    /// The client's tick it was of.
    pub tick: u64,
    /// How many ticks before the last moment; less than 0: too late.
    pub ticks: i64,
}

/// Where a client's sim hears how early its input is, from the network
/// (`#[outbox(requests = INPUT_SPARE)]`).
pub const INPUT_SPARE: Tag<InputSpare> = Tag::named("okami_sim::input_spare");

/// How a client's guesses go, on the root of the scene it plays: to look at.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Prediction {
    /// How many ticks this client is ahead of the host's state it has: so many are stepped
    /// again each tick.
    pub ahead: u64,
    /// The host's states it was put right by, or found right.
    pub states: u64,
    /// In how many of them something of its own was wrong.
    pub wrong: u64,
    /// The furthest anything was from where the host has it.
    pub furthest: f32,
}

impl Component for Prediction {}

/// States waiting to begin with, and more than which they're too old to wait for.
const START: usize = 2;
const MOST: usize = 5;

/// How many ticks ahead of the host's state a client starts, before it's known what it takes.
const FIRST_LEAD: u64 = 4;
/// The most it is ahead: half a second at 60 ticks a second. Every one is stepped again each tick.
/// Further from the host, its input comes late; and nothing heard for so long, it stands still.
const MOST_AHEAD: u64 = 30;

/// How early input should be, in ticks: what a local entity sends is on its way a tick later.
const SPARE: f64 = 1.0;
/// What was heard lately: a second and a half's, at 60 ticks a second.
const LATELY: usize = 90;
/// How much faster or slower ticks come at most, to be further ahead or less.
const FASTER: f64 = 0.05;

/// How far ahead of the host a client has to be, for its input to be there in time: what the way
/// there and back takes, and how uneven that is. Found by what the host says of
/// each input's arrival, so it needn't know the latency.
///
/// Its own changes to the lead take a way there and back to be heard of. So what's heard is taken
/// as it would have been without them, else it would go on correcting what is corrected
/// already.
#[derive(Debug, Default)]
struct Lead {
    /// What was added to the lead so far, in ticks.
    added: f64,
    /// That, as of each late tick.
    then: VecDeque<(u64, f64)>,
    /// How early lately's input would have been with nothing added.
    heard: VecDeque<f64>,
}

impl Lead {
    fn hear(&mut self, spare: InputSpare) {
        let Some(&(_, added)) = self.then.iter().find(|(tick, _)| *tick == spare.tick) else { return };
        self.heard.push_back(spare.ticks as f64 - added);
        if self.heard.len() > LATELY {
            self.heard.pop_front();
        }
    }

    /// How many ticks more it should be ahead (less than 0: fewer), so that all but the
    /// latest few of lately's would have been in time.
    fn missing(&self) -> f64 {
        if self.heard.len() < 5 {
            return 0.0;
        }
        let mut heard: Vec<f64> = self.heard.iter().copied().collect();
        heard.sort_unstable_by(f64::total_cmp);
        SPARE - (heard[heard.len() / 20] + self.added)
    }

    /// How many ticks to go forward at once: only when far too late.
    fn jump(&mut self) -> u64 {
        let missing = self.missing();
        if missing <= 2.0 {
            return 0;
        }
        let jump = missing.ceil().min(MOST_AHEAD as f64);
        self.added += jump;
        jump as u64
    }

    /// `tick` is stepped: how long until the next, if one is `period` long.
    fn next(&mut self, tick: u64, period: Duration) -> Duration {
        self.then.push_back((tick, self.added));
        if self.then.len() > 4 * LATELY {
            self.then.pop_front();
        }
        // (Early by less than a tick more is as good: how early is heard in whole ones.)
        let missing = self.missing();
        let faster = match missing {
            m if m > 0.0 => (m * 0.1).min(FASTER),
            m if m < -1.0 => ((m + 1.0) * 0.1).max(-FASTER),
            _ => 0.0,
        };
        self.added += faster;
        period.mul_f64(1.0 - faster)
    }
}

/// The share of a tick's time that going back and stepping again may take. More, and the next
/// tick doesn't: a program too slow for how far ahead it is follows the host in every other
/// tick, instead of falling ever further behind.
const MOST_TIME: f64 = 0.8;

/// What the step that begins now is, to a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    /// The tick that's due.
    Tick,
    /// One on the way there from the host's state: stepped again.
    Again,
    /// None: too far ahead of the last heard from the host.
    Stand,
}

/// Has a client's world go as the host's does, but ahead of it.
///
/// **Each tick**, the host's next state is taken, the world goes back to that tick (a snapshot
/// is kept of each since), what the state says is written into it, and the ticks since are stepped
/// again, with the input recorded for each ([`PlayerInput`](crate::PlayerInput)), then the new one. What was
/// guessed right comes out the same.
///
/// - **Ticks are numbered as the host's.** The first state of a scene says what they are.
/// - **States come unevenly**, so a few wait here, and what others do goes smoothly, a few
///   ticks late: it starts once [`START`] are here, and skips ahead when more than
///   [`MOST`] are. None here: nothing's put right this tick. One that's lost is
///   skipped: the next says all that has changed since the last this client said that it has
///   ([`held`](Self::held)).
/// - **Too slow** to step so many again each tick ([`MOST_TIME`]): every other tick only.
/// - **How far ahead** is [`Lead`]'s to say, up to [`MOST_AHEAD`].
/// - **Other players near its own** go ahead with it ([`Near`]).
/// - **What was wrong is right at once**, here. How far off each thing was is said to the renderer
///   ([`Corrections`], on the scene's root), which eases it.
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
    /// The root of the scene it's in step with the host in.
    in_step: Option<Entity>,
    /// The world after each tick since the last state.
    since: VecDeque<Snapshot>,
    /// The tick being stepped to, and since when.
    to: Option<u64>,
    began: Option<Instant>,
    /// The last tick took nearly all the time there is: this one doesn't go back.
    rests: bool,
    lead: Lead,
    near: Near,
    prediction: Prediction,
    /// The tick last shown, and where it had everything stepped here: to compare once that's
    /// stepped again.
    shown: Option<(u64, HashMap<Entity, WorldTransform>)>,
}

/// Where everything in the scene on `root` is that goes with what's stepped here: that itself, and what's
/// under it.
fn places(world: &World, root: Entity, places: &mut HashMap<Entity, WorldTransform>) {
    let mut stack = vec![(root, false)];
    while let Some((entity, under)) = stack.pop() {
        let goes_along = world.is_predicted(entity) || (under && !world.is_followed(entity));
        if goes_along && let Some(&place) = world.get::<WorldTransform>(entity) {
            places.insert(entity, place);
        }
        stack.extend(world.get::<Children>(entity).into_iter().flat_map(|c| c.iter()).map(|c| (c, goes_along)));
    }
}

impl FollowHost {
    /// A state of the host's came.
    pub fn hear(&mut self, state: SceneState) {
        self.waiting.insert((state.play, state.tick), state.bytes);
        // A scene that takes long to load.
        while self.waiting.len() > 4 * MOST {
            self.waiting.pop_first();
        }
    }

    /// The host's state this client has.
    pub fn held(&self) -> Option<StateHeld> {
        self.reader.has().map(|tick| StateHeld { play: self.last.0, tick })
    }

    pub fn hear_spare(&mut self, spare: InputSpare) {
        self.lead.hear(spare);
    }

    /// Whether the next step is on the way to a tick begun already, so isn't waited for.
    pub fn is_on_its_way(&self) -> bool {
        self.to.is_some()
    }

    /// A step begins: which is it? The world is put right by the host's next state if it's
    /// a new tick, `period` long. `true` beside it: the frames are others now, the host's.
    pub fn begin(&mut self, world: &mut World, period: Duration) -> (Follow, bool) {
        // (Not in a scene of its own, from before it joined.)
        let playing = world.storage::<ScenePlay>().and_then(|s| s.iter().find(|(_, p)| p.from_host).map(|(e, p)| (e, p.number)));
        let playing = playing.filter(|_| matches!(world.role(), Role::Client { .. }));
        let Some((root, play)): Option<(Entity, u64)> = playing else {
            if !matches!(world.role(), Role::Client { .. }) {
                // Joining again, perhaps another program: its numbers begin again.
                *self = Self::default();
            }
            self.to = None;
            return (Follow::Tick, false);
        };
        if self.in_step.is_some_and(|scene| scene != root) {
            // Another scene: in step once its first state comes.
            self.in_step = None;
            self.since.clear();
            self.to = None;
            self.shown = None;
            self.prediction = Prediction::default();
        }
        self.reader.follow(world, root);
        let Some(frame) = world.frame() else { return (Follow::Tick, false) };
        if self.in_step.is_some() && frame > self.last.1 {
            self.since.retain(|snapshot| snapshot.frame().is_some_and(|f| f < frame));
            self.since.push_back(world.snapshot());
        }
        if let Some(to) = self.to {
            self.compare(world, root, frame, to);
            return (self.towards(frame, to), false);
        }

        self.began = Some(Instant::now());
        let state = if std::mem::take(&mut self.rests) { None } else { self.next(play) };
        // (Not one that goes on from a state it hasn't got: the host hears so, and says all of it.)
        let state = state.filter(|(_, bytes)| self.reader.can_read(bytes));
        let Some((state, bytes)) = state else {
            // Nothing to put it right by.
            let stands = self.in_step.is_some() && frame >= self.last.1 + MOST_AHEAD;
            return (if stands { Follow::Stand } else { Follow::Tick }, false);
        };
        let begins = self.in_step.is_none();
        let to = if begins { state + FIRST_LEAD } else { frame + 1 + self.lead.jump() };
        // (Behind the host: the network was still for long.)
        let to = to.clamp(state + 1, state + MOST_AHEAD);
        // Who's near goes ahead too, from the host's state on.
        let ahead = (to - state) as f32 * period.as_secs_f32();
        let near = if begins { Default::default() } else { self.near.look(world, root, ahead) };
        let others = near != *world.predicted_players();
        let mut shown = HashMap::new();
        places(world, root, &mut shown);
        if others {
            let stepped: Vec<Entity> = world.entities().filter(|&e| world.is_predicted(e)).collect();
            world.predict_players(near);
            self.reader.release(stepped.into_iter().filter(|&e| !world.is_predicted(e)));
            places(world, root, &mut shown);
        }
        self.shown = (!begins).then_some((frame, shown));
        if let Some(snapshot) = self.since.iter().find(|snapshot| snapshot.frame() == Some(state)) {
            world.load_snapshot(snapshot);
        }
        self.since.retain(|snapshot| snapshot.frame().is_some_and(|f| f > state));
        // Local entities are stepped once a tick, the last time.
        world.resume_frames(state, to - 1);
        match self.reader.read(world, root, &bytes) {
            // (Who's as of another moment since now isn't wrong for that.)
            Some(corrected) => self.count(world, root, to - state, corrected, begins || others),
            None => log::warn!("sim: the host's state can't be read"),
        }
        if begins {
            self.in_step = Some(root);
            if let Some(play) = world.get_mut::<ScenePlay>(root) {
                play.in_step = true;
            }
        }
        self.compare(world, root, state, to);
        (self.towards(state, to), begins)
    }

    /// The world is at `frame` again, on the way to `to`: if that's the one last shown, what isn't where it
    /// was shown has been put right, by that much.
    fn compare(&mut self, world: &mut World, root: Entity, frame: u64, to: u64) {
        let Some((_, shown)) = self.shown.take_if(|(at, _)| *at <= frame).filter(|(at, _)| *at == frame) else { return };
        let put_right = shown.iter().filter_map(|(&entity, was)| {
            let correction = Correction::between(was, world.get::<WorldTransform>(entity)?);
            (!correction.is_over()).then_some(PutRight { tick: to, entity, correction })
        });
        let put_right: Vec<PutRight> = put_right.collect();
        if !put_right.is_empty() {
            // (The root is local, so that this doesn't go back.)
            let mut said = world.get::<Corrections>(root).cloned().unwrap_or_default();
            said.add(to, put_right);
            world.insert(root, said);
        }
    }

    /// The next step, from `frame`, on the way to the tick `to`.
    fn towards(&mut self, frame: u64, to: u64) -> Follow {
        let again = frame + 1 < to;
        self.to = again.then_some(to);
        if again { Follow::Again } else { Follow::Tick }
    }

    fn count(&mut self, world: &mut World, root: Entity, ahead: u64, corrected: Corrected, anew: bool) {
        let p = &mut self.prediction;
        p.ahead = ahead;
        // (The first says where everything is.)
        if !anew {
            p.states += 1;
            p.wrong += u64::from(corrected.components > 0);
            p.furthest = p.furthest.max(corrected.furthest);
            if p.states.is_multiple_of(600) {
                log::info!(
                    "sim: {ahead} ticks ahead of the host; put right in {} of {} ticks so far, by {:.2} at most",
                    p.wrong,
                    p.states,
                    p.furthest
                );
            }
        }
        world.insert(root, *p);
    }

    /// The new tick, `tick`, is stepped: how long until the next, if one is `period` long.
    pub fn next_in(&mut self, tick: u64, period: Duration) -> Duration {
        self.rests = self.began.take().is_some_and(|began| began.elapsed() > period.mul_f64(MOST_TIME));
        if self.in_step.is_none() { period } else { self.lead.next(tick, period) }
    }

    /// A tick went by without a step: it's that much less ahead.
    pub fn stood(&mut self) {
        self.lead.added -= 1.0;
    }

    fn next(&mut self, play: u64) -> Option<(u64, Arc<[u8]>)> {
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
        Some((at.1, bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_go_by_one_a_tick_however_they_come() {
        let mut follow = FollowHost::default();
        let hear = |follow: &mut FollowHost, play, tick: u64| {
            follow.hear(SceneState { play, tick, bytes: [tick as u8].into() });
        };
        let next = |follow: &mut FollowHost, play| follow.next(play).map(|(tick, _)| tick);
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

    /// A client's and a host's clocks, `ticks` of the host's long, a message taking `way(i)` ticks
    /// each way: how early the input of each of the client's ticks was, and when it was.
    fn play(ticks: u32, way: impl Fn(u32) -> f64) -> Vec<(f64, i64)> {
        let period = Duration::from_millis(16);
        let mut lead = Lead::default();
        // The client's clock, in ticks of the host's, and its tick.
        let (mut now, mut tick) = (0.0, 0u64);
        let mut coming: Vec<(f64, InputSpare)> = Vec::new();
        let mut early = Vec::new();
        let mut i = 0;
        while now < f64::from(ticks) {
            let (heard, rest) = coming.into_iter().partition(|(at, _)| *at <= now);
            coming = rest;
            Vec::into_iter(heard).for_each(|(_, spare)| lead.hear(spare));
            tick += 1 + lead.jump();
            let there = now + way(i);
            // The host begins tick n at n: it's in time if it comes before.
            let spare = InputSpare { tick, ticks: (tick as f64 - there).floor() as i64 };
            early.push((now, spare.ticks));
            coming.push((there + way(i + 1), spare));
            now += lead.next(tick, period).as_secs_f64() / period.as_secs_f64();
            i += 1;
        }
        early
    }

    #[test]
    fn it_is_ahead_by_what_the_network_takes() {
        // At once, 100 ms and 200 ms each way.
        for way in [0.1, 6.0, 12.5] {
            let early = play(1200, |_| way);
            let settled = early.iter().filter(|(at, _)| *at > 100.0);
            assert!(settled.clone().all(|(_, spare)| (1..=3).contains(spare)), "{way} ticks away: {early:?}");
        }
    }

    #[test]
    fn it_is_further_ahead_if_the_way_is_uneven_and_comes_back() {
        // Up to three ticks more, then even; then twice as far, and near again.
        let uneven = |i: u32| 3.0 + f64::from(i * 7 % 4);
        let early = play(1200, uneven);
        let late = early.iter().filter(|(at, spare)| *at > 200.0 && *spare < 0).count();
        assert!(late < 60, "nearly all in time: {late} late");
        let early = play(4000, |i| if (1000..2000).contains(&i) { 10.0 } else { 3.0 });
        let at = |from: f64, to: f64| early.iter().filter(move |(at, _)| (from..to).contains(at)).map(|(_, spare)| *spare);
        assert!(at(1050.0, 1950.0).all(|spare| spare >= 0), "in time again soon");
        assert!(at(2400.0, 4000.0).all(|spare| (0..=3).contains(&spare)), "and no further ahead than it needs");
    }
}
