//! [`Guest`]: the end that joins.

use std::{
    collections::{BTreeSet, VecDeque},
    time::Duration,
    hash::{BuildHasher, RandomState},
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
};

use okami_block::{Block, In, Io, Out, Outbox, Ports, Tag};
use okami_core::Instant;
use okami_ecs::Role;
use okami_sim::{CHANGE_SCENE, ChangeScene, HOSTS_STATE, INPUT_SPARE, InputSpare, PLAYERS, PlayerChange, ROLE, SceneState, StateHeld, StepInput, TIMING, Timing};

use crate::connection::{End, LINK, Link};
use crate::{Build, Datagram, HEARD, HELD, GUESTS_OUTGOING, INPUTS, Pieces, SILENCE, TELL_EVERY, ToGuest, ToHost, decode, decode_piece, encode, encode_inputs, fits, host::HOSTS_PLAYER};

/// How long until the player's input is said again, if the host hasn't said that it has it: a
/// tick, about, since one lost is heard that much later.
const SAY_AGAIN: Duration = Duration::from_millis(15);

/// Not answered for this long, it says so. (It goes on asking.)
const NO_ANSWER: Duration = Duration::from_secs(2);

/// How being a guest goes.
pub const GUEST: Tag<GuestState> = Tag::named("okami_net::guest");

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GuestState {
    /// How many play there (0: it isn't in).
    pub players: u32,
    /// Why it isn't in, in words. Empty: it is, or it has only just asked.
    pub problem: String,
}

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

/// While this program is to be in another's game ([`LINK`]), joins it: asks until it's answered, then plays what the host plays, as
/// the player it was given.
///
/// - Welcomed, it tells the sim which player is its own ([`ROLE`]), and to tick at the
///   host's rate ([`TIMING`]).
/// - It follows what the host says is: the scene ([`CHANGE_SCENE`]) and who's playing
///   ([`PLAYERS`]). Only what's newer than the last heard counts.
/// - The state of each of the host's ticks goes on to the sim, once all its pieces are here
///   ([`HOSTS_STATE`]).
/// - What its own player did ([`INPUTS`]) goes to the host each tick, again and again until it has it, and with it
///   which state the sim has. How early it
///   came there goes back to the sim ([`INPUT_SPARE`]).
/// - The host silent for [`SILENCE`]: the game goes on alone, and it asks again.
/// - As it ends, the sim hears that it's alone.
#[derive(Ports)]
pub struct Guest {
    #[input(requests = LINK)]
    pub link: In<Link>,
    /// Of the link it last saw.
    number: u64,
    /// It's to be in `host`'s game.
    on: bool,
    build: Arc<Build>,
    host: SocketAddr,
    #[output(provides = GUEST)]
    pub state: Out<GuestState>,
    /// Since when it asks.
    asking: Instant,
    /// Of this time it asked to join: answers to an earlier one are ignored.
    run: u64,
    #[input(requests = HEARD)]
    pub heard: In<Vec<Datagram>>,
    #[output(provides = GUESTS_OUTGOING)]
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
    /// What the player did, from the sim.
    #[input(requests = INPUTS)]
    pub inputs: In<Vec<StepInput>>,
    /// The state the sim has: told with that.
    #[input(requests = HELD)]
    pub held: In<Option<StateHeld>>,
    /// How early it comes there, to the sim.
    #[outbox(requests = INPUT_SPARE)]
    pub spare: Outbox<InputSpare>,
    /// The tick the sim is at.
    tick: u64,
    /// What the host hasn't said it has, and how many it has.
    unheard: VecDeque<StepInput>,
    has: u64,
    /// When that's said again.
    input_at: Option<Instant>,
    joined: Option<Joined>,
    /// When it asks, or says it's here, again (`None`: at once).
    say_at: Option<Instant>,
    /// Why the host won't have us, said once.
    refused: Option<String>,
}

impl Default for Guest {
    fn default() -> Self {
        Self {
            link: In::default(),
            number: 0,
            on: false,
            build: Arc::default(),
            // (Nobody, until there's a link.)
            host: (Ipv4Addr::UNSPECIFIED, 0).into(),
            state: Out::default(),
            asking: Instant::now(),
            run: 0,
            heard: In::default(),
            outgoing: Out::default(),
            role: Outbox::default(),
            timing: Outbox::default(),
            players: Outbox::default(),
            scene: Outbox::default(),
            states: Outbox::default(),
            pieces: Pieces::default(),
            inputs: In::default(),
            held: In::default(),
            spare: Outbox::default(),
            tick: 0,
            unheard: VecDeque::new(),
            has: 0,
            input_at: None,
            joined: None,
            say_at: None,
            refused: None,
        }
    }
}

impl Guest {
    /// Another end than before: what there was is over.
    fn begin(&mut self, io: &Io, end: &End, now: Instant) {
        self.alone(io);
        self.on = false;
        if let End::Guest { build, host } = end {
            (self.on, self.build, self.host, self.asking) = (true, build.clone(), *host, now);
            // The standard library's one source of randomness: its hash maps' keys.
            self.run = RandomState::new().hash_one(0);
            (self.say_at, self.input_at, self.refused) = (None, None, None);
        }
    }

    /// Not in the host's game any more, if it was: the sim plays on alone.
    fn alone(&mut self, io: &Io) {
        self.follow(io, BTreeSet::from([HOSTS_PLAYER]));
        self.pieces = Pieces::default();
        if self.joined.take().is_some() {
            io.send(self.role, Role::Alone);
            io.send(self.timing, Timing::Variable);
        }
    }

    fn state(&self, now: Instant) -> GuestState {
        match (&self.joined, &self.refused) {
            (Some(joined), _) => GuestState { players: joined.players.len() as u32, problem: String::new() },
            (None, Some(why)) => GuestState { players: 0, problem: format!("can't join: {why}") },
            (None, None) if self.on && now.saturating_duration_since(self.asking) > NO_ANSWER => {
                GuestState { players: 0, problem: "no answer yet".into() }
            }
            _ => GuestState::default(),
        }
    }

    fn hear(&mut self, io: &Io, message: ToGuest, now: Instant) {
        match message {
            // (Welcomed already: it's the answer to having asked twice.)
            ToGuest::Welcome { run, player, tick_rate, input } if run == self.run && self.joined.is_none() => {
                log::info!("network: joined {} as player {player}", self.host);
                io.send(self.role, Role::Client { player });
                io.send(self.timing, Timing::Fixed { rate: Some(tick_rate) });
                // Alone, the first plays.
                self.joined = Some(Joined { heard: now, number: 0, play: None, players: BTreeSet::from([HOSTS_PLAYER]) });
                (self.say_at, self.refused) = (None, None);
                (self.unheard, self.has, self.tick) = (VecDeque::new(), input, 0);
            }
            ToGuest::Got { run, input, tick, spare } if run == self.run => {
                if let Some(ticks) = spare {
                    io.send(self.spare, InputSpare { tick, ticks });
                }
                let new = usize::try_from(input.saturating_sub(self.has)).unwrap_or(usize::MAX);
                // (More than it was told: nonsense.)
                if new <= self.unheard.len() {
                    self.unheard.drain(..new);
                    self.has += new as u64;
                }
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
        let link = io.read(self.link);
        if self.number != link.number {
            self.number = link.number;
            self.begin(io, &link.end, now);
        }
        *io.write(self.state) = self.state(now);
        if !self.on {
            return;
        }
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
            self.alone(io);
            self.asking = now;
        }
        if self.joined.is_some() {
            for input in io.read(self.inputs).iter() {
                self.tick = self.tick.max(input.tick);
                self.input_at = None;
                if input.bytes.is_empty() {
                    // Only which tick it's at.
                } else if fits(input) {
                    self.unheard.push_back(input.clone());
                } else {
                    log::warn!("network: a signal of {} bytes is too big to send", input.bytes.len());
                }
            }
            // At once each tick; and again soon, while there's something the host hasn't got.
            let again = self.input_at.map_or(!io.read(self.inputs).is_empty(), |at| at <= now && !self.unheard.is_empty());
            if again {
                self.input_at = Some(now + SAY_AGAIN);
                outgoing.push(Datagram { peer: self.host, bytes: encode_inputs(self.run, self.tick, *io.read(self.held), self.has, &self.unheard) });
            }
        }
        if self.say_at.is_none_or(|at| at <= now) {
            self.say_at = Some(now + TELL_EVERY);
            let message = match self.joined {
                Some(_) => ToHost::Here { run: self.run },
                None => ToHost::Join { run: self.run, build: (*self.build).clone() },
            };
            outgoing.push(Datagram { peer: self.host, bytes: encode(&message) });
        }
    }
}
