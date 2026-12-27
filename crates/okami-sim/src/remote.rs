//! Players' input between computers (docs/design/multiplayer.md §4): what a client
//! tells the host ([`StepInput`]: the signals that entered its player in one tick), and when
//! the host's sim hears it ([`Others`]). Both are [`PlayerInput`](crate::PlayerInput)'s.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

use okami_behaviour::{SignalName, Value};
use okami_block::Tag;
use okami_ecs::{Entity, SharedName, SharedNames, World, from_bytes, to_bytes};
use okami_visual::glam::{Vec3, Vec4};
use serde::{Deserialize, Serialize};

use crate::{MAX_WAVES, ScenePlay, signals::Delivered};

/// What entered a client's own player in one of its ticks. (A tick may have two:
/// what came from another workstream, then what its local entities sent.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepInput {
    /// In which play of a scene ([`ScenePlay`]).
    pub play: u64,
    /// The client's tick.
    pub tick: u64,
    /// The signals.
    pub bytes: Arc<[u8]>,
}

/// From a client's sim, for the network to bring to the host: all of it, in order, each once
/// (`#[inbox(requests = CLIENTS_INPUT)]`).
pub const CLIENTS_INPUT: Tag<StepInput> = Tag::named("okami_sim::clients_input");

/// What another player said, at the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayersInput {
    pub player: u32,
    pub input: StepInput,
}

/// Where the host's sim hears the other players (`#[outbox(requests = PLAYERS_INPUT)]`).
pub const PLAYERS_INPUT: Tag<PlayersInput> = Tag::named("okami_sim::players_input");

/// A signal on its way to the host.
#[derive(Serialize, Deserialize)]
struct SentSignal {
    wave: usize,
    to: SharedName,
    signal: String,
    value: SentValue,
}

/// A signal's value, an entity by its name.
#[derive(Serialize, Deserialize)]
enum SentValue {
    None,
    Bool(bool),
    Number(f32),
    Vec3(Vec3),
    Vec4(Vec4),
    Entity(SharedName),
    Points(Vec<Vec3>),
    Text(String),
}

/// The scene being played, and which play of it that is.
fn playing(world: &World) -> Option<(Entity, ScenePlay)> {
    world.storage::<ScenePlay>()?.iter().next().map(|(root, play)| (root, *play))
}

/// `signals`, which entered in this client's tick `tick`, for the host. `None`: there's
/// nothing to tell it.
pub(crate) fn told(world: &World, tick: u64, signals: &[Delivered]) -> Option<StepInput> {
    // (Not in a scene of its own, from before it joined.)
    let (root, play) = playing(world).filter(|(_, play)| play.from_host)?;
    let signals: Vec<SentSignal> = signals
        .iter()
        .filter_map(|s| {
            let value = match &s.value {
                Value::None => SentValue::None,
                Value::Bool(b) => SentValue::Bool(*b),
                Value::Number(n) => SentValue::Number(*n),
                Value::Vec3(v) => SentValue::Vec3(*v),
                Value::Vec4(v) => SentValue::Vec4(*v),
                // (One the host hasn't got: nobody.)
                Value::Entity(e) => world.shared_name(root, *e).map_or(SentValue::None, SentValue::Entity),
                Value::Points(points) => SentValue::Points(points.to_vec()),
                Value::Text(text) => SentValue::Text(text.to_string()),
            };
            Some(SentSignal { wave: s.wave, to: world.shared_name(root, s.to)?, signal: s.signal.to_string(), value })
        })
        .collect();
    if signals.is_empty() {
        return None;
    }
    match to_bytes(&signals) {
        Ok(bytes) => Some(StepInput { play: play.number, tick, bytes: bytes.into() }),
        Err(err) => {
            log::warn!("sim: signals can't be sent to the host: {err}");
            None
        }
    }
}

/// What `player` told the host, as the world is now: only what's for their own player.
fn heard(world: &World, player: u32, input: &StepInput) -> Vec<Delivered> {
    let Some((root, _)) = playing(world).filter(|(_, play)| play.number == input.play) else { return Vec::new() };
    let Some(signals) = from_bytes::<Vec<SentSignal>>(&input.bytes) else {
        log::warn!("sim: what player {player} says can't be read");
        return Vec::new();
    };
    let mut names = SharedNames::new(world, root);
    let mut delivered = Vec::new();
    for SentSignal { wave, to, signal, value } in signals {
        let to = names.find(world, &to).filter(|&to| world.is_predicted(to) && world.is_played_by(to, player));
        let Some(to) = to.filter(|_| wave < MAX_WAVES) else {
            log::warn!("sim: player {player} sends `{signal}` to what isn't theirs: not heard");
            continue;
        };
        let value = match value {
            SentValue::None => Value::None,
            SentValue::Bool(b) => Value::Bool(b),
            SentValue::Number(n) => Value::Number(n),
            SentValue::Vec3(v) => Value::Vec3(v),
            SentValue::Vec4(v) => Value::Vec4(v),
            SentValue::Entity(name) => names.find(world, &name).map_or(Value::None, Value::Entity),
            SentValue::Points(points) => Value::Points(points.into()),
            SentValue::Text(text) => Value::Text(text.into()),
        };
        // (Who sent it is the client's own, and isn't here.)
        delivered.push(Delivered { wave, to, signal: SignalName::from_file(signal.into()), value, from: None });
    }
    delivered
}

/// Ticks a player's first signal waits: how much later than it another may come, and still
/// be heard as long after it as it was sent.
const START: i64 = 2;
/// Ticks a signal waits at most.
const MOST: i64 = 8;

/// One other player's input, waiting for its tick.
#[derive(Debug, Default)]
struct Waiting {
    /// The host's tick for a tick of theirs: that much more.
    ahead: Option<i64>,
    inputs: VecDeque<StepInput>,
}

impl Waiting {
    /// What's due in the host's tick `now`, in order.
    fn due(&mut self, now: u64) -> Vec<StepInput> {
        let (Some(first), Some(last)) = (self.inputs.front(), self.inputs.back()) else { return Vec::new() };
        let (now, first, last) = (now as i64, first.tick as i64, last.tick as i64);
        // Late: this one now, and the rest as long after it as they were sent.
        let ahead = self.ahead.unwrap_or(now.wrapping_sub(first).wrapping_add(START)).max(now.wrapping_sub(first));
        // Too far off (a stall, or their clock is the faster): nearer again.
        let ahead = if last.saturating_add(ahead) > now + MOST { now.wrapping_sub(last).wrapping_add(START) } else { ahead };
        self.ahead = Some(ahead);
        let due = self.inputs.iter().take_while(|input| (input.tick as i64).saturating_add(ahead) <= now).count();
        self.inputs.drain(..due).collect()
    }
}

/// The other players' input at the host, each heard in a tick of its own.
///
/// Signals come unevenly, and how far apart they were matters (how long a jump was held): so
/// they wait a little ([`START`]) and are heard as far apart as they were sent. One
/// that comes too late is heard at once, and what's after it that much later too.
#[derive(Debug, Default)]
pub(crate) struct Others(BTreeMap<u32, Waiting>);

impl Others {
    pub fn hear(&mut self, PlayersInput { player, input }: PlayersInput) {
        self.0.entry(player).or_default().inputs.push_back(input);
    }

    /// What's heard in the host's tick `now`.
    pub fn due(&mut self, world: &World, now: u64) -> Vec<Delivered> {
        let due = self.0.iter_mut().flat_map(|(&player, waiting)| waiting.due(now).into_iter().map(move |input| (player, input)));
        due.flat_map(|(player, input)| heard(world, player, &input)).collect()
    }
}

#[cfg(test)]
mod tests {
    use okami_ecs::{Parent, PlayedBy, PrefabIndex, Role, Server};

    use super::*;

    fn input(tick: u64) -> StepInput {
        StepInput { play: 1, tick, bytes: Arc::default() }
    }

    #[test]
    fn signals_are_heard_as_far_apart_as_they_were_sent() {
        let mut waiting = Waiting::default();
        // Each tick of the host's: which came in it, and which are heard.
        let mut at = |now, came: &[u64]| {
            waiting.inputs.extend(came.iter().map(|&tick| input(tick)));
            waiting.due(now).iter().map(|input| input.tick).collect::<Vec<_>>()
        };
        assert_eq!(at(100, &[7]), [0; 0]);
        assert_eq!(at(101, &[]), [0; 0]);
        assert_eq!(at(102, &[]), [7]);
        // Sent three ticks later, and two late: in time. Two parts of a tick stay together.
        assert_eq!(at(105, &[10, 10]), [10, 10]);
        // Four too late: at once, and the next as long after as it was sent.
        assert_eq!(at(110, &[11, 13]), [11]);
        assert_eq!(at(111, &[]), [0; 0]);
        assert_eq!(at(112, &[]), [13]);
        // After a stall, much at once: near again, none lost, in order.
        assert_eq!(at(200, &[14, 20, 90, 99, 101]), [14, 20, 90, 99]);
        assert_eq!([at(201, &[]), at(202, &[])], [vec![], vec![101]]);
        // Their program started again, from another tick; then nonsense.
        assert_eq!([at(300, &[1]), at(1000, &[90_000]), at(1002, &[])], [vec![1], vec![], vec![90_000]]);
        assert_eq!(at(1003, &[u64::MAX, 0]).len() + at(1100, &[]).len(), 2);
    }

    /// A scene as each program has it: its root and two players.
    fn scene(role: Role, from_host: bool) -> (World, [Entity; 3]) {
        let mut world = World::new();
        let root = world.spawn();
        world.insert(root, ScenePlay { number: 4, from_host });
        let players = [1, 2].map(|player| {
            let e = world.spawn();
            world.insert(e, Parent::new(root));
            world.insert(e, PrefabIndex { instance: root, index: player });
            world.insert(e, PlayedBy { player });
            world.insert(e, Server { predicted: true });
            e
        });
        world.set_role(role);
        (world, [root, players[0], players[1]])
    }

    #[test]
    fn a_player_reaches_their_own_and_no_other() {
        let (host, [_, host_first, host_second]) = scene(Role::Host { player: 1 }, false);
        let (client, [_, first, second]) = scene(Role::Client { player: 2 }, true);
        let said = |to, wave, value| Delivered { wave, to, signal: SignalName::from_file("run".into()), value, from: Some(first) };
        let values = [
            Value::None,
            Value::Bool(true),
            Value::Number(-0.5),
            Value::Vec3(Vec3::X),
            Value::Vec4(Vec4::Y),
            Value::Points([Vec3::Z, Vec3::Y].into()),
            Value::Text("hé".into()),
        ];
        let mut signals: Vec<Delivered> = values.iter().map(|v| said(second, 3, v.clone())).collect();
        signals.push(said(second, 0, Value::Entity(first)));
        signals.push(said(first, 0, Value::None));
        signals.push(said(second, usize::MAX >> 2, Value::None));
        let sent = told(&client, 9, &signals).unwrap();
        assert_eq!((sent.play, sent.tick), (4, 9));
        let got = heard(&host, 2, &sent);
        assert_eq!(got.len(), values.len() + 1, "not the first's, nor in a wave there isn't");
        assert!(got.iter().all(|s| s.to == host_second && s.from.is_none() && s.signal.as_str() == "run"));
        assert_eq!(got.iter().map(|s| &s.value).take(values.len()).collect::<Vec<_>>(), values.iter().collect::<Vec<_>>());
        assert_eq!((got[0].wave, &got[values.len()].value), (3, &Value::Entity(host_first)));
        assert_eq!(heard(&host, 1, &sent).len(), 1, "to the first, the first's own");
        // Another play of a scene, nonsense, and a scene that isn't the host's.
        assert_eq!(heard(&host, 2, &StepInput { play: 3, ..sent.clone() }), []);
        for end in 0..sent.bytes.len() {
            assert_eq!(heard(&host, 2, &StepInput { bytes: sent.bytes[..end].into(), ..sent }), []);
        }
        assert_eq!(told(&scene(Role::Client { player: 2 }, false).0, 9, &signals), None);
    }
}
