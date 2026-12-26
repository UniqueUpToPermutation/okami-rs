//! [`Host`]: the end others join.

use std::{collections::BTreeMap, net::SocketAddr};

use okami_block::{Block, In, Inbox, Io, Out, Outbox, Ports};
use okami_core::Instant;
use okami_ecs::Role;
use okami_sim::{PLAYERS, PlayerChange, ROLE, SCENE_PLAYING, TIMING, Timing};

use crate::{Datagram, HEARD, OUTGOING, SILENCE, TELL_EVERY, ToGuest, ToHost, decode, encode};

/// The host's own player.
pub const HOSTS_PLAYER: u32 = 1;

/// More than this many at once are refused: numbers past the scene's players only watch.
const MOST_GUESTS: usize = 32;

struct Guest {
    /// Which run of their program it is.
    run: u64,
    player: u32,
    heard: Instant,
}

/// Lets others join this game: gives each a player's number, tells the sim who came and
/// went, and tells them all what's played.
///
/// - On its first step it tells the sim that it hosts ([`ROLE`]), and to tick
///   at the server's rate from now on ([`TIMING`]).
/// - Whoever asks gets the lowest number free, from 2. Their player is switched on
///   ([`PLAYERS`]). Asking again (the answer was lost) gets the same.
/// - Every [`TELL_EVERY`], and at once when it changes, everybody hears which scene
///   is played and who's playing.
/// - Who isn't heard for [`SILENCE`], or says goodbye, is gone: their number is free again.
#[derive(Ports)]
pub struct Host {
    project: String,
    tick_rate: f64,
    #[input(requests = HEARD)]
    pub heard: In<Vec<Datagram>>,
    /// The scene each time one starts, from the sim.
    #[inbox(capacity = 16, requests = SCENE_PLAYING)]
    pub scenes: Inbox<String>,
    #[output(provides = OUTGOING)]
    pub outgoing: Out<Vec<Datagram>>,
    #[outbox(requests = ROLE)]
    pub role: Outbox<Role>,
    #[outbox(requests = TIMING)]
    pub timing: Outbox<Timing>,
    #[outbox(requests = PLAYERS)]
    pub players: Outbox<PlayerChange>,
    guests: BTreeMap<SocketAddr, Guest>,
    scene: Option<String>,
    /// How many scenes have started: the same one again is another play of it.
    play: u64,
    /// Of the last thing told.
    number: u64,
    /// When everybody is told again (`None`: at once).
    tell_at: Option<Instant>,
    hosting: bool,
}

impl Host {
    /// Of a game of `project`, ticking `tick_rate` times a second.
    pub fn new(project: impl Into<String>, tick_rate: f64) -> Self {
        Self {
            project: project.into(),
            tick_rate,
            heard: In::default(),
            scenes: Inbox::default(),
            outgoing: Out::default(),
            role: Outbox::default(),
            timing: Outbox::default(),
            players: Outbox::default(),
            guests: BTreeMap::new(),
            scene: None,
            play: 0,
            number: 0,
            tell_at: None,
            hosting: false,
        }
    }

    /// The answer to `peer` asking to join.
    fn join(&mut self, io: &Io, peer: SocketAddr, run: u64, project: &str, now: Instant) -> ToGuest {
        if project != self.project {
            return ToGuest::Refused { run, why: format!("this is {:?}, not {project:?}", self.project) };
        }
        if self.guests.get(&peer).is_some_and(|guest| guest.run != run) {
            // Their program was started again before we noticed it had gone.
            self.gone(io, peer, "started again");
        }
        if !self.guests.contains_key(&peer) {
            if self.guests.len() >= MOST_GUESTS {
                return ToGuest::Refused { run, why: "it's full".into() };
            }
            let taken = |n: &u32| self.guests.values().any(|guest| guest.player == *n);
            let player = (HOSTS_PLAYER + 1..).find(|n| !taken(n)).unwrap_or(u32::MAX);
            log::info!("network: {peer} joined as player {player}");
            self.guests.insert(peer, Guest { run, player, heard: now });
            io.send(self.players, PlayerChange::Joined(player));
            self.tell_at = None;
        }
        let player = self.guests.get_mut(&peer).map_or(u32::MAX, |guest| {
            guest.heard = now;
            guest.player
        });
        ToGuest::Welcome { run, player, tick_rate: self.tick_rate }
    }

    fn gone(&mut self, io: &Io, peer: SocketAddr, why: &str) {
        if let Some(guest) = self.guests.remove(&peer) {
            log::info!("network: player {} ({peer}) left: {why}", guest.player);
            io.send(self.players, PlayerChange::Left(guest.player));
            self.tell_at = None;
        }
    }
}

#[okami_block::block]
impl Block for Host {
    fn process(&mut self, io: &Io) {
        let now = Instant::now();
        let mut outgoing = io.write(self.outgoing);
        outgoing.clear();
        if !std::mem::replace(&mut self.hosting, true) {
            io.send(self.role, Role::Host { player: HOSTS_PLAYER });
            io.send(self.timing, Timing::Fixed { rate: Some(self.tick_rate) });
        }
        for scene in io.receive(self.scenes) {
            self.scene = Some(scene);
            self.play += 1;
            self.tell_at = None;
        }
        for Datagram { peer, bytes } in io.read(self.heard).iter() {
            match decode(bytes) {
                Ok(Some(ToHost::Join { run, project })) => {
                    let answer = self.join(io, *peer, run, &project, now);
                    outgoing.push(Datagram { peer: *peer, bytes: encode(&answer) });
                }
                Ok(Some(ToHost::Here { run })) => {
                    if let Some(guest) = self.guests.get_mut(peer).filter(|guest| guest.run == run) {
                        guest.heard = now;
                    }
                }
                Ok(Some(ToHost::Leave)) => self.gone(io, *peer, "goodbye"),
                Ok(None) => {}
                Err(version) => {
                    log::warn!("network: {peer} speaks version {version}, not {}: build both from the same okami", crate::VERSION);
                    // Of our version: they say the same.
                    outgoing.push(Datagram { peer: *peer, bytes: encode(&ToGuest::Refused { run: 0, why: "another version".into() }) });
                }
            }
        }
        let silent = |guest: &Guest| now.saturating_duration_since(guest.heard) > SILENCE;
        let silent: Vec<SocketAddr> = self.guests.iter().filter(|(_, g)| silent(g)).map(|(&peer, _)| peer).collect();
        silent.into_iter().for_each(|peer| self.gone(io, peer, "not heard any more"));

        if self.tell_at.is_none_or(|at| at <= now) {
            self.tell_at = Some(now + TELL_EVERY);
            self.number += 1;
            let mut players: Vec<u32> = self.guests.values().map(|guest| guest.player).chain([HOSTS_PLAYER]).collect();
            players.sort_unstable();
            outgoing.extend(self.guests.iter().map(|(&peer, guest)| {
                let (scene, players) = (self.scene.clone(), players.clone());
                let told = ToGuest::Now { run: guest.run, number: self.number, play: self.play, scene, players };
                Datagram { peer, bytes: encode(&told) }
            }));
        }
    }
}
