//! What's said over the network ([`ToHost`], [`ToGuest`]), and how it's written in
//! a datagram.

use crate::Build;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Changes with what a message means: two programs of different versions don't
/// play together.
pub const VERSION: u16 = 2;

/// The most bytes in one datagram: what passes any usual network whole (1,500 less
/// what the networks on the way add). A bigger one is cut up on the way, and lost
/// if any piece is.
pub const MAX_DATAGRAM: usize = 1200;

/// In front of every datagram, then the version: anything else isn't ours.
const MAGIC: [u8; 4] = *b"okam";

/// From whoever joins.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToHost {
    /// Let me play. Said again until answered. `run` is of this run of the program,
    /// drawn at random: the same address with another is somebody new.
    /// `build`: what it is, to be let in only if it's the same game.
    Join { run: u64, build: Build },
    /// Still here.
    Here { run: u64 },
    /// Gone. May be lost: then silence says it.
    Leave,
}

/// From the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToGuest {
    /// You're player `player`, at `tick_rate` ticks a second. For the one of that `run`.
    Welcome { run: u64, player: u32, tick_rate: f64 },
    /// Not with you, and why.
    Refused { run: u64, why: String },
    /// What is now: the `play`th scene the host has started, and everybody
    /// playing. `number` grows: an older one arriving late is dropped.
    Now { run: u64, number: u64, play: u64, scene: Option<String>, players: Vec<u32> },
}

/// `message` as a datagram.
pub fn encode(message: &impl Serialize) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend(VERSION.to_le_bytes());
    // Plain data with no maps keyed by anything odd: writing to memory can't fail.
    if let Err(err) = serde_json::to_writer(&mut bytes, message) {
        log::error!("network: a message can't be written: {err}");
    }
    bytes
}

/// The message in a datagram; `Err`: another version's. `Ok(None)`: not a message
/// (anybody can send anything here).
pub fn decode<M: DeserializeOwned>(bytes: &[u8]) -> Result<Option<M>, u16> {
    let Some(rest) = bytes.strip_prefix(&MAGIC) else { return Ok(None) };
    let Some((version, body)) = rest.split_first_chunk::<2>() else { return Ok(None) };
    match u16::from_le_bytes(*version) {
        VERSION => Ok(serde_json::from_slice(body).ok()),
        other => Err(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_survives_and_nonsense_is_nothing() {
        let join = ToHost::Join { run: u64::MAX, build: Build { project: "demo".into(), ..Build::default() } };
        assert_eq!(decode(&encode(&join)), Ok(Some(join.clone())));
        for nonsense in [&b""[..], b"okam", b"okam\x01", b"okam\x02\x00{", b"hello there"] {
            assert_eq!(decode::<ToHost>(nonsense), Ok(None), "{nonsense:?}");
        }
        assert_eq!(decode::<ToGuest>(&encode(&join)), Ok(None), "the other end's");
        let mut other = encode(&join);
        other[4] = 99;
        assert_eq!(decode::<ToHost>(&other), Err(99));
    }
}
