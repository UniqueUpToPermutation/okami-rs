//! [`Host`]: the end others join.

use std::{collections::{BTreeMap, HashSet}, net::SocketAddr, sync::Arc};

use okami_block::{Block, In, Inbox, Io, Out, Outbox, Ports, Tag};
use okami_core::Instant;
use okami_ecs::Role;
use okami_sim::{PLAYERS, PLAYERS_INPUT, PlayerChange, PlayersInput, ROLE, SCENE_PLAYING, ScenePlaying, SceneState, SharedScene, StateHeld, TIMING, Timing};

use crate::connection::{End, LINK, Link};
use crate::{Build, Datagram, HEARD, HOSTS_OUTGOING, Inputs, SILENCE, STATES, TELL_EVERY, ToGuest, ToHost, decode, decode_inputs, encode, encode_state};

/// The host's own player.
pub const HOSTS_PLAYER: u32 = 1;

/// How many play in the game hosted here (0: none is).
pub const HOSTING: Tag<u32> = Tag::named("okami_net::hosting");

struct Guest {
    /// Which run of their program it is.
    run: u64,
    player: u32,
    heard: Instant,
    /// How many of its inputs are here.
    input: u64,
    /// The state it has, as it said last.
    held: Option<StateHeld>,
}

/// While this program hosts ([`LINK`]), lets others join its game: gives each a player's number, tells the sim who came and
/// went, and tells them all what's played.
///
/// - As it begins it tells the sim that it hosts ([`ROLE`]), and to tick
///   at the server's rate from now on ([`TIMING`]).
/// - Whoever asks gets the lowest number free, from 2. Their player is switched on
///   ([`PLAYERS`]). Asking again (the answer was lost) gets the same.
/// - Every [`TELL_EVERY`], and at once when it changes, everybody hears which scene
///   is played and who's playing.
/// - Each tick's state goes to everybody as it comes from the sim ([`STATES`]), but for what they
///   have: each says which state that is, and is sent what has changed since.
/// - What a guest's player did goes to the sim ([`PLAYERS_INPUT`]), each once and in order, and the
///   guest is told that it's here, and how early it came.
/// - Who isn't heard for [`SILENCE`], or says goodbye, is gone: their number is free again.
/// - As it ends, the sim hears that they've all gone, and that it's played alone.
#[derive(Ports, Default)]
pub struct Host {
    #[input(requests = LINK)]
    pub link: In<Link>,
    /// Of the link it last saw.
    number: u64,
    build: Arc<Build>,
    tick_rate: f64,
    /// The host's own among them. (Those past the scene's players only watch.)
    max_players: u32,
    #[input(requests = HEARD)]
    pub heard: In<Vec<Datagram>>,
    /// The scene each time one starts, from the sim.
    #[inbox(capacity = 16, requests = SCENE_PLAYING)]
    pub scenes: Inbox<ScenePlaying>,
    /// The states to send, each tick's.
    #[input(requests = STATES)]
    pub states: In<Vec<SharedScene>>,
    #[output(provides = HOSTS_OUTGOING)]
    pub outgoing: Out<Vec<Datagram>>,
    #[output(provides = HOSTING)]
    pub playing: Out<u32>,
    #[outbox(requests = ROLE)]
    pub role: Outbox<Role>,
    #[outbox(requests = TIMING)]
    pub timing: Outbox<Timing>,
    #[outbox(requests = PLAYERS)]
    pub players: Outbox<PlayerChange>,
    /// What the guests' players do.
    #[outbox(requests = PLAYERS_INPUT)]
    pub input: Outbox<PlayersInput>,
    guests: BTreeMap<SocketAddr, Guest>,
    scene: Option<String>,
    /// Which play of a scene that is: the same one again is another.
    play: u64,
    /// The tick of the last state sent.
    tick: Option<u64>,
    /// Of the last thing told.
    told: u64,
    /// When everybody is told again (`None`: at once).
    tell_at: Option<Instant>,
    hosting: bool,
    /// The runs that weren't let in.
    refused: HashSet<u64>,
}

impl Host {
    /// Another end than before: what there was is over.
    fn begin(&mut self, io: &Io, end: &End) {
        if std::mem::take(&mut self.hosting) {
            for guest in std::mem::take(&mut self.guests).into_values() {
                io.send(self.players, PlayerChange::Left(guest.player));
            }
            io.send(self.role, Role::Alone);
            io.send(self.timing, Timing::Variable);
        }
        if let End::Host { build, tick_rate, max_players } = end {
            (self.build, self.tick_rate, self.max_players, self.hosting) = (build.clone(), *tick_rate, *max_players, true);
            (self.tick, self.tell_at) = (None, None);
            self.refused.clear();
            io.send(self.role, Role::Host { player: HOSTS_PLAYER });
            io.send(self.timing, Timing::Fixed { rate: Some(self.tick_rate) });
        }
    }

    /// The answer to `peer` asking to join.
    fn join(&mut self, io: &Io, peer: SocketAddr, run: u64, build: &Build, now: Instant) -> ToGuest {
        if let Some(why) = self.build.refuses(build) {
            // (It goes on asking: said once for each run.)
            if self.refused.len() > 1000 {
                self.refused.clear(); // anybody can send any number of them
            }
            if self.refused.insert(run) {
                log::warn!("network: {peer} can't join: {why}");
            }
            return ToGuest::Refused { run, why };
        }
        if self.guests.get(&peer).is_some_and(|guest| guest.run != run) {
            // Their program was started again before we noticed it had gone.
            self.gone(io, peer, "started again");
        }
        if !self.guests.contains_key(&peer) {
            if self.guests.len() as u32 + 1 >= self.max_players {
                return ToGuest::Refused { run, why: format!("it's full ({} players at most)", self.max_players) };
            }
            let taken = |n: &u32| self.guests.values().any(|guest| guest.player == *n);
            let player = (HOSTS_PLAYER + 1..).find(|n| !taken(n)).unwrap_or(u32::MAX);
            log::info!("network: {peer} joined as player {player}");
            if self.build.is_unsure_of(build) {
                log::warn!("network: {peer} runs on {}: whether it's built from the same code can't be told", build.platform);
            }
            self.guests.insert(peer, Guest { run, player, heard: now, input: 0, held: None });
            io.send(self.players, PlayerChange::Joined(player));
            self.tell_at = None;
        }
        let (player, input) = self.guests.get_mut(&peer).map_or((u32::MAX, 0), |guest| {
            // (It begins again: whatever it had, it hasn't now.)
            (guest.heard, guest.held) = (now, None);
            (guest.player, guest.input)
        });
        ToGuest::Welcome { run, player, tick_rate: self.tick_rate, input }
    }

    /// What `peer`'s player did, to the sim: each once, in order. The answer: how many are here.
    fn inputs(&mut self, io: &Io, peer: SocketAddr, Inputs { run, tick, held, first, inputs }: Inputs, now: Instant) -> Option<ToGuest> {
        let guest = self.guests.get_mut(&peer).filter(|guest| guest.run == run)?;
        // (An older one arriving late only has it told something twice.)
        (guest.heard, guest.held) = (now, held);
        for (number, input) in (first..).zip(inputs) {
            // (Those before are here already. None is ever left out: it says all we haven't got.)
            if number == guest.input {
                guest.input += 1;
                io.send(self.input, PlayersInput { player: guest.player, input });
            }
        }
        // The state after tick n is sent as n + 1 begins, so by then only n + 2 can still hear it.
        let spare = self.tick.filter(|_| tick > 0).map(|sent| (tick as i64).saturating_sub(sent as i64 + 2));
        Some(ToGuest::Got { run, input: guest.input, tick, spare })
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
        let link = io.read(self.link);
        if self.number != link.number {
            self.number = link.number;
            self.begin(io, &link.end);
        }
        // (Whichever it is when it begins to host: always heard.)
        for scene in io.receive(self.scenes) {
            (self.scene, self.play) = (Some(scene.scene), scene.play);
            self.tell_at = None;
        }
        *io.write(self.playing) = if self.hosting { self.guests.len() as u32 + 1 } else { 0 };
        if !self.hosting {
            return;
        }
        let states = io.read(self.states);
        self.tick = states.last().map(|state| state.changes.tick()).or(self.tick);
        for Datagram { peer, bytes } in io.read(self.heard).iter() {
            if let Some(inputs) = decode_inputs(bytes) {
                let answer = self.inputs(io, *peer, inputs, now);
                outgoing.extend(answer.map(|answer| Datagram { peer: *peer, bytes: encode(&answer) }));
                continue;
            }
            match decode(bytes) {
                Ok(Some(ToHost::Join { run, build })) => {
                    let answer = self.join(io, *peer, run, &build, now);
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

        // Only the newest: after a stall, those before it are worth nothing.
        if let Some(state) = states.last().filter(|_| !self.guests.is_empty()) {
            let mut made: BTreeMap<Option<u64>, Vec<Vec<u8>>> = BTreeMap::new();
            for (&peer, guest) in &self.guests {
                let has = guest.held.filter(|held| held.play == state.play).map(|held| held.tick);
                let datagrams = made.entry(has).or_insert_with(|| {
                    let bytes = state.changes.since(has).into();
                    encode_state(&SceneState { play: state.play, tick: state.changes.tick(), bytes })
                });
                outgoing.extend(datagrams.iter().map(|bytes| Datagram { peer, bytes: bytes.clone() }));
            }
        }

        if self.tell_at.is_none_or(|at| at <= now) {
            self.tell_at = Some(now + TELL_EVERY);
            self.told += 1;
            let mut players: Vec<u32> = self.guests.values().map(|guest| guest.player).chain([HOSTS_PLAYER]).collect();
            players.sort_unstable();
            *io.write(self.playing) = players.len() as u32;
            outgoing.extend(self.guests.iter().map(|(&peer, guest)| {
                let (scene, players) = (self.scene.clone(), players.clone());
                let told = ToGuest::Now { run: guest.run, number: self.told, play: self.play, scene, players };
                Datagram { peer, bytes: encode(&told) }
            }));
        }
    }
}
