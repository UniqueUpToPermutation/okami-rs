//! Asking to play with others, and hearing how that goes: between the game (a menu's behaviours:
//! `host_game`, `join_game`, `leave_game`, `multiplayer`) and whatever does it (okami-net's
//! `network` module). With nothing that does, asking changes nothing and
//! [`Multiplayer::available`] stays false.

use okami_block::Tag;

/// What the game asks for: the network asks for this mail
/// (`#[inbox(requests = MULTIPLAYER_REQUESTS)] asked: Inbox<MultiplayerRequest>`).
pub const MULTIPLAYER_REQUESTS: Tag<MultiplayerRequest> = Tag::named("okami_sim::multiplayer_requests");

/// Where the sim hears how it goes (`#[outbox(requests = MULTIPLAYER)] state: Outbox<Multiplayer>`),
/// each time it changes.
pub const MULTIPLAYER: Tag<Multiplayer> = Tag::named("okami_sim::multiplayer");

/// Who to play with from now on. The last asked for wins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultiplayerRequest {
    /// Nobody.
    Leave,
    /// Whoever joins.
    Host,
    /// Whoever plays in the game hosted at this address.
    Join(String),
}

/// How playing with others goes.
///
/// (Whether this program is *in* another's game is the world's to say, [`okami_ecs::World::role`]: what the sim
/// does goes by that, and it may be a step apart from this.)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Multiplayer {
    /// Something here can do it.
    pub available: bool,
    /// What's being done: hosting, joining (or joined), or neither.
    pub doing: MultiplayerMode,
    /// Where others can join this one; or the host's address, as it was asked for.
    pub address: String,
    /// How many play, this program's own player too.
    pub players: u32,
    /// How many can (`[modules.sim] max_players`).
    pub limit: u32,
    /// Why it isn't going well, in words for whoever plays. Empty: it is.
    pub problem: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MultiplayerMode {
    #[default]
    Alone,
    Hosting,
    Joining,
}
