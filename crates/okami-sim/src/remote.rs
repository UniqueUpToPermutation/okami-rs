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
    /// The signals. Empty: there were none, it only says which tick this client is at.
    pub bytes: Arc<[u8]>,
}

/// From a client's sim, for the network to bring to the host: all that has signals, in order, each once;
/// of the rest the newest will do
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
/// nothing to tell it, or it isn't in step with the host yet, whose ticks are others.
pub(crate) fn told(world: &World, tick: u64, signals: &[Delivered]) -> Option<StepInput> {
    let (root, play) = playing(world).filter(|(_, play)| play.in_step)?;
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

/// That this client's tick `tick` is being stepped, so that the host can say how early it hears of
/// it ([`InputSpare`](crate::InputSpare)): no signals. `None`: as [`told`].
pub(crate) fn stepping(world: &World, tick: u64) -> Option<StepInput> {
    let (_, play) = playing(world).filter(|(_, play)| play.in_step)?;
    Some(StepInput { play: play.number, tick, bytes: Arc::default() })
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

/// Further ahead than this many ticks, what a player says isn't of a tick that will come soon:
/// it's nonsense.
const FURTHEST: u64 = 600;

/// The other players' input at the host, each heard in the tick it's of: a client's ticks are
/// numbered as the host's, and ahead of them ([`FollowHost`](crate::FollowHost)). What comes too late is heard at
/// once, and the host's state then puts the client right.
#[derive(Debug, Default)]
pub(crate) struct Others(BTreeMap<u32, VecDeque<StepInput>>);

impl Others {
    pub fn hear(&mut self, PlayersInput { player, input }: PlayersInput) {
        self.0.entry(player).or_default().push_back(input);
    }

    /// What's heard in the host's tick `now`.
    pub fn due(&mut self, world: &World, now: u64) -> Vec<Delivered> {
        let is_due = |input: &StepInput| input.tick <= now || input.tick > now + FURTHEST;
        let due = self.0.iter_mut().flat_map(|(&player, inputs)| {
            // In the order they were sent.
            let due = inputs.iter().take_while(|input| is_due(input)).count();
            inputs.drain(..due).map(move |input| (player, input)).collect::<Vec<_>>()
        });
        due.flat_map(|(player, input)| heard(world, player, &input)).collect()
    }
}

#[cfg(test)]
mod tests {
    use okami_ecs::{Parent, PlayedBy, PrefabIndex, Role, Server};

    use super::*;

    /// A scene as each program has it: its root and two players.
    fn scene(role: Role, in_step: bool) -> (World, [Entity; 3]) {
        let mut world = World::new();
        let root = world.spawn();
        world.insert(root, ScenePlay { number: 4, from_host: in_step, in_step });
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

        // Heard in its tick, or at once if that's gone by, or is nonsense; in order.
        let mut others = Others::default();
        let mut at = |now, came: &[u64]| {
            came.iter().for_each(|&tick| others.hear(PlayersInput { player: 2, input: StepInput { tick, ..sent.clone() } }));
            others.due(&host, now).len() / got.len()
        };
        assert_eq!([at(7, &[9, 9, 10]), at(8, &[]), at(9, &[]), at(10, &[])], [0, 0, 2, 1]);
        assert_eq!([at(11, &[8, 12]), at(12, &[u64::MAX])], [1, 2]);
    }
}
