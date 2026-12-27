//! [`Guest`]: the end that joins.

use std::{
    collections::BTreeSet,
    hash::{BuildHasher, RandomState},
    net::SocketAddr,
};

use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_core::Instant;
use okami_ecs::Role;
use okami_sim::{CHANGE_SCENE, ChangeScene, HOSTS_STATE, PLAYERS, PlayerChange, ROLE, SceneState, TIMING, Timing};

use crate::{Build, Datagram, HEARD, OUTGOING, Pieces, SILENCE, TELL_EVERY, ToGuest, ToHost, decode, decode_piece, encode, host::HOSTS_PLAYER};

/// Being in the host's game.
struct Joined {
    heard: Instant,
    /// Of the newest [`ToGuest::Now`] heard.
    number: u64,
    /// Which play of a scene we went to.
    play: Option<u64>,
    /// Who plays, as the sim was told.
    players: BTreeSet<u32>,
}

/// Joins a host's game: asks until it's answered, then plays what the host plays, as
/// the player it was given.
///
/// - Welcomed, it tells the sim which player is its own ([`ROLE`]), and to tick at the
///   host's rate ([`TIMING`]).
/// - It follows what the host says is: the scene ([`CHANGE_SCENE`]) and who's playing
///   ([`PLAYERS`]). Only what's newer than the last heard counts.
/// - The state of each of the host's ticks goes on to the sim, once all its pieces are here
///   ([`HOSTS_STATE`]).
/// - The host silent for [`SILENCE`]: the game goes on alone, and it asks again.
#[derive(Ports)]
pub struct Guest {
    build: Build,
    host: SocketAddr,
    /// Of this run of the program: answers to an earlier one are ignored.
    run: u64,
    #[input(requests = HEARD)]
    pub heard: In<Vec<Datagram>>,
    #[output(provides = OUTGOING)]
    pub outgoing: Out<Vec<Datagram>>,
    #[outbox(requests = ROLE)]
    pub role: Outbox<Role>,
    #[outbox(requests = TIMING)]
    pub timing: Outbox<Timing>,
    #[outbox(requests = PLAYERS)]
    pub players: Outbox<PlayerChange>,
    #[outbox(requests = CHANGE_SCENE)]
    pub scene: Outbox<ChangeScene>,
    /// The host's states, to the sim.
    #[outbox(requests = HOSTS_STATE)]
    pub states: Outbox<SceneState>,
    pieces: Pieces,
    joined: Option<Joined>,
    /// When it asks, or says it's here, again (`None`: at once).
    say_at: Option<Instant>,
    /// Why the host won't have us, said once.
    refused: Option<String>,
}

impl Guest {
    /// To join `host`, this program being `build`.
    pub fn new(build: Build, host: SocketAddr) -> Self {
        Self {
            build,
            host,
            // The standard library's one source of randomness: its hash maps' keys.
            run: RandomState::new().hash_one(0),
            heard: In::default(),
            outgoing: Out::default(),
            role: Outbox::default(),
            timing: Outbox::default(),
            players: Outbox::default(),
            scene: Outbox::default(),
            states: Outbox::default(),
            pieces: Pieces::default(),
            joined: None,
            say_at: None,
            refused: None,
        }
    }

    fn hear(&mut self, io: &Io, message: ToGuest, now: Instant) {
        match message {
            // (Welcomed already: it's the answer to having asked twice.)
            ToGuest::Welcome { run, player, tick_rate } if run == self.run && self.joined.is_none() => {
                log::info!("network: joined {} as player {player}", self.host);
                io.send(self.role, Role::Client { player });
                io.send(self.timing, Timing::Fixed { rate: Some(tick_rate) });
                // Alone, the first plays.
                self.joined = Some(Joined { heard: now, number: 0, play: None, players: BTreeSet::from([HOSTS_PLAYER]) });
                (self.say_at, self.refused) = (None, None);
            }
            ToGuest::Refused { why, .. } if self.joined.is_none() => {
                if self.refused.as_ref() != Some(&why) {
                    log::warn!("network: {} won't let us join: {why}", self.host);
                    self.refused = Some(why);
                }
            }
            ToGuest::Now { run, number, play, scene, players } if run == self.run => {
                let Some(joined) = self.joined.as_mut().filter(|joined| joined.number < number) else { return };
                (joined.heard, joined.number) = (now, number);
                if let Some(scene) = scene.filter(|_| joined.play != Some(play)) {
                    joined.play = Some(play);
                    io.send(self.scene, ChangeScene::from_host(scene, play));
                }
                self.follow(io, players.into_iter().collect());
            }
            _ => {}
        }
    }

    /// Tell the sim what's changed: `playing` are playing now.
    fn follow(&mut self, io: &Io, playing: BTreeSet<u32>) {
        let Some(joined) = &mut self.joined else { return };
        for &player in playing.difference(&joined.players) {
            io.send(self.players, PlayerChange::Joined(player));
        }
        for &player in joined.players.difference(&playing) {
            io.send(self.players, PlayerChange::Left(player));
        }
        joined.players = playing;
    }
}

#[okami_block::block]
impl Block for Guest {
    fn process(&mut self, io: &Io) {
        let now = Instant::now();
        let mut outgoing = io.write(self.outgoing);
        outgoing.clear();
        for Datagram { peer, bytes } in io.read(self.heard).iter() {
            if *peer != self.host {
                continue;
            }
            if let Some(piece) = decode_piece(bytes) {
                if self.joined.is_some()
                    && let Some(state) = self.pieces.add(piece)
                {
                    io.send(self.states, state);
                }
                continue;
            }
            match decode(bytes) {
                Ok(Some(message)) => self.hear(io, message, now),
                Ok(None) => {}
                Err(version) => self.hear(io, ToGuest::Refused { run: self.run, why: format!("it speaks version {version}, not {}: build both from the same okami", crate::VERSION) }, now),
            }
        }
        if self.joined.as_ref().is_some_and(|joined| now.saturating_duration_since(joined.heard) > SILENCE) {
            log::warn!("network: {} isn't heard any more: playing alone, and asking to join again", self.host);
            self.follow(io, BTreeSet::from([HOSTS_PLAYER]));
            (self.joined, self.pieces) = (None, Pieces::default());
            io.send(self.role, Role::Alone);
            io.send(self.timing, Timing::Variable);
        }
        if self.say_at.is_none_or(|at| at <= now) {
            self.say_at = Some(now + TELL_EVERY);
            let message = match self.joined {
                Some(_) => ToHost::Here { run: self.run },
                None => ToHost::Join { run: self.run, build: self.build.clone() },
            };
            outgoing.push(Datagram { peer: self.host, bytes: encode(&message) });
        }
    }
}
