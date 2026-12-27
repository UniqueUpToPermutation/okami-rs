//! # okami-net
//!
//! Playing together (docs/design/multiplayer.md): one program **hosts**, others
//! **join** it, over UDP. The host's sim is the truth, and its player plays in it
//! directly; a program that joined plays the scene the host does, as the player it
//! was given.
//!
//! ```text
//!  network-reader (its own thread)
//!     ReadSocket: waits for a datagram ──mail──▶ network
//!  network (Phased; its own thread)
//!  ├─ begin     AwaitPackets: waits for datagrams, or until something is due
//!  ├─ parallel  Session
//!  │   ├─ connection        which end this is, its socket opened and closed as the game asks
//!  │   ├─ host, guest       (the one it is) who's here, what they're told ──mail──▶ sim (ROLE, TIMING, PLAYERS, CHANGE_SCENE)
//!  │   ├─ pretend network   delays and loses what's sent, to test with
//!  │   ├─ write socket      sends
//!  │   └─ report            how it goes ──mail──▶ sim (MULTIPLAYER)
//!  └─ end       Repeat
//! ```
//!
//! Only `read socket` and `write socket` know it's UDP: a browser's transport
//! would replace those two.
//!
//! **UDP** loses messages, repeats them, and brings them in another order. So nothing
//! here waits for one to arrive: whoever joins asks until it's answered; the host
//! says what is ([`ToGuest::Now`]) again and again, numbered, and an older one than
//! the last heard is dropped; silence for [`SILENCE`] means gone.
//!
//! **The state** of what's shared goes from the host's sim to everybody after each tick
//! ([`okami_sim::SceneState`]), in as many datagrams as it takes ([`Piece`]).
//!
//! **Input** of a guest's player goes to the host ([`okami_sim::StepInput`]), each said again
//! until the host has it ([`Inputs`]).
//!
//! **The same game.** Whoever asks to join says which build it is ([`Build`]: the MD5 of
//! its program, and of its content), and is told why not if the host's is another.
//!
//! The `network` module ([`register`]) opens no socket until it's told to
//! host or join: by the game while it runs (behaviours' `host_game`, `join_game`, `leave_game`:
//! [`okami_sim::MultiplayerRequest`]), or from the start by `[modules.network] host` or `join`, or for one run the environment
//! variables [`HOST_VAR`] and [`JOIN_VAR`].

mod connection;
mod guest;
mod host;
mod message;
mod module;
mod pretend;
mod same;
mod socket;

pub use connection::{ASKED, Connection, End, Farewell, LINK, Link, PROGRESS, Progress, Report, SOCKETS};
pub use guest::{GUEST, Guest, GuestState};
pub use host::{HOSTING, Host};
pub use message::{Inputs, MAX_DATAGRAM, Piece, Pieces, ToGuest, ToHost, VERSION, decode, decode_inputs, decode_piece, encode, encode_inputs, encode_state, fits};
pub use module::{HOST_VAR, JOIN_VAR, NetworkModule, NetworkSettings, PRETEND_VAR, READER, Session, WORKSTREAM};
pub use pretend::{Pretend, PretendNetwork};
pub use same::Build;
pub use socket::{INPUTS, AwaitPackets, Datagram, HEARD, HELD, GUESTS_OUTGOING, HOSTS_OUTGOING, ON_THE_WIRE, ReadSocket, STATES, WriteSocket};

use std::time::Duration;

/// How often the host says what is, and a guest that it's there: also how soon a
/// lost message is made up for.
pub const TELL_EVERY: Duration = Duration::from_millis(100);

/// Nothing heard from the other end for this long: it's gone.
pub const SILENCE: Duration = Duration::from_secs(5);

/// Make the `network` module available to `config/engine.toml`.
pub fn register(registry: &mut okami_engine::Registry) {
    registry.add("network", |settings| Ok(Box::new(NetworkModule::new(settings.parse()?))));
}
