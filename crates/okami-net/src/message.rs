//! What's said over the network ([`ToHost`], [`ToGuest`]), and how it's written in
//! a datagram.

use std::collections::BTreeMap;

use okami_sim::{SceneState, StateHeld, StepInput};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::Build;

/// Changes with what a message means: two programs of different versions don't
/// play together.
pub const VERSION: u16 = 7;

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
    /// `input`: how many of its inputs the host has (more than none if only the guest
    /// thought it was gone).
    Welcome { run: u64, player: u32, tick_rate: f64, input: u64 },
    /// The host has that many of its inputs ([`Inputs`]): no need to say them again. And
    /// what it heard of the guest's tick `tick` came `spare` ticks before the last moment (less
    /// than 0: too late; `None`: nothing's played yet).
    Got { run: u64, input: u64, tick: u64, spare: Option<i64> },
    /// Not with you, and why.
    Refused { run: u64, why: String },
    /// What is now: the `play`th scene the host has started, and everybody
    /// playing. `number` grows: an older one arriving late is dropped.
    Now { run: u64, number: u64, play: u64, scene: Option<String>, players: Vec<u32> },
}

/// A piece of a tick's state, from the host. States are too big for one datagram, so each
/// goes in as many as it takes; if one is lost, that tick's is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub play: u64,
    pub tick: u64,
    /// Which one this is, of how many.
    pub index: u16,
    pub count: u16,
    pub bytes: Vec<u8>,
}

/// In front of a [`Piece`], where another message's JSON begins.
const PIECE: u8 = 0;
/// A piece's datagram, but for its bytes: magic, version, [`PIECE`], play, tick, index, count.
const PIECE_HEAD: usize = 4 + 2 + 1 + 8 + 8 + 2 + 2;

/// `state` in datagrams. None: it's too big for any number of them.
pub fn encode_state(state: &SceneState) -> Vec<Vec<u8>> {
    let pieces: Vec<&[u8]> = state.bytes.chunks(MAX_DATAGRAM - PIECE_HEAD).collect();
    let Ok(count) = u16::try_from(pieces.len()) else {
        log::warn!("network: a state of {} bytes is too big to send", state.bytes.len());
        return Vec::new();
    };
    let datagram = |(index, piece): (u16, &[u8])| {
        let mut bytes = Vec::with_capacity(PIECE_HEAD + piece.len());
        bytes.extend(MAGIC);
        bytes.extend(VERSION.to_le_bytes());
        bytes.push(PIECE);
        bytes.extend(state.play.to_le_bytes());
        bytes.extend(state.tick.to_le_bytes());
        bytes.extend(index.to_le_bytes());
        bytes.extend(count.to_le_bytes());
        bytes.extend(piece);
        bytes
    };
    (0..count).zip(pieces).map(datagram).collect()
}

/// The piece in a datagram, if it's one (of this version).
pub fn decode_piece(bytes: &[u8]) -> Option<Piece> {
    let rest = bytes.strip_prefix(&MAGIC)?.strip_prefix(&VERSION.to_le_bytes())?.strip_prefix(&[PIECE])?;
    let (play, rest) = rest.split_first_chunk::<8>()?;
    let (tick, rest) = rest.split_first_chunk::<8>()?;
    let (index, rest) = rest.split_first_chunk::<2>()?;
    let (count, bytes) = rest.split_first_chunk::<2>()?;
    let (index, count) = (u16::from_le_bytes(*index), u16::from_le_bytes(*count));
    let (play, tick) = (u64::from_le_bytes(*play), u64::from_le_bytes(*tick));
    (index < count).then(|| Piece { play, tick, index, count, bytes: bytes.to_vec() })
}

/// Puts states together again from their pieces, come in any order.
#[derive(Debug, Default)]
pub struct Pieces {
    /// By play and tick.
    states: BTreeMap<(u64, u64), Unfinished>,
}

/// A state of which some pieces haven't come.
#[derive(Debug)]
struct Unfinished {
    pieces: Vec<Option<Vec<u8>>>,
    missing: usize,
}

/// States not all here yet, at most: an older one has lost a piece.
const MOST_UNFINISHED: usize = 8;

impl Pieces {
    /// The state `piece` was the last of.
    pub fn add(&mut self, piece: Piece) -> Option<SceneState> {
        let at = (piece.play, piece.tick);
        let count = usize::from(piece.count);
        let state = self.states.entry(at).or_insert_with(|| Unfinished { pieces: vec![None; count], missing: count });
        // (Another count: nonsense.)
        let place = state.pieces.get_mut(usize::from(piece.index))?;
        if place.replace(piece.bytes).is_none() {
            state.missing -= 1;
        }
        if state.missing == 0 {
            let Unfinished { pieces, .. } = self.states.remove(&at)?;
            let bytes: Vec<u8> = pieces.into_iter().flatten().flatten().collect();
            return Some(SceneState { play: at.0, tick: at.1, bytes: bytes.into() });
        }
        while self.states.len() > MOST_UNFINISHED {
            self.states.pop_first();
        }
        None
    }
}

/// What a guest's player did, to the host. None may be lost (who lets go of a key would run
/// for ever), so each is said again until the host has it ([`ToGuest::Got`]). Said each tick, without
/// any too: how early it comes says how far ahead the guest has to be, and which state it has what it
/// needn't be told again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inputs {
    pub run: u64,
    /// The tick the guest is at.
    pub tick: u64,
    /// The host's state it has.
    pub held: Option<StateHeld>,
    /// The first one's number: how many the guest said before it.
    pub first: u64,
    pub inputs: Vec<StepInput>,
}

/// In front of [`Inputs`], as [`PIECE`] is of a piece.
const INPUTS: u8 = 1;
/// Their datagram, but for the inputs: magic, version, [`INPUTS`], run, tick, the state's
/// play and tick (one more; 0: none), first.
const INPUTS_HEAD: usize = 4 + 2 + 1 + 8 + 8 + 8 + 8 + 8;
/// An input, but for its bytes: play, tick, how many bytes.
const INPUT_HEAD: usize = 8 + 8 + 2;

/// Whether `input` can be sent at all: it goes in one datagram.
pub fn fits(input: &StepInput) -> bool {
    INPUTS_HEAD + INPUT_HEAD + input.bytes.len() <= MAX_DATAGRAM
}

/// As many of `inputs` as go in a datagram, the first being number `first`.
pub fn encode_inputs<'a>(
    run: u64,
    tick: u64,
    held: Option<StateHeld>,
    first: u64,
    inputs: impl IntoIterator<Item = &'a StepInput>,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(MAX_DATAGRAM);
    bytes.extend(MAGIC);
    bytes.extend(VERSION.to_le_bytes());
    bytes.push(INPUTS);
    bytes.extend(run.to_le_bytes());
    bytes.extend(tick.to_le_bytes());
    bytes.extend(held.map_or(0, |held| held.play).to_le_bytes());
    bytes.extend(held.map_or(0, |held| held.tick + 1).to_le_bytes());
    bytes.extend(first.to_le_bytes());
    for input in inputs {
        if bytes.len() + INPUT_HEAD + input.bytes.len() > MAX_DATAGRAM {
            break;
        }
        bytes.extend(input.play.to_le_bytes());
        bytes.extend(input.tick.to_le_bytes());
        bytes.extend((input.bytes.len() as u16).to_le_bytes());
        bytes.extend(&*input.bytes);
    }
    bytes
}

/// The inputs in a datagram, if that's what it is (of this version).
pub fn decode_inputs(bytes: &[u8]) -> Option<Inputs> {
    let rest = bytes.strip_prefix(&MAGIC)?.strip_prefix(&VERSION.to_le_bytes())?.strip_prefix(&[INPUTS])?;
    let (run, rest) = rest.split_first_chunk::<8>()?;
    let (at, rest) = rest.split_first_chunk::<8>()?;
    let (play, rest) = rest.split_first_chunk::<8>()?;
    let (held, rest) = rest.split_first_chunk::<8>()?;
    let held = u64::from_le_bytes(*held).checked_sub(1).map(|tick| StateHeld { play: u64::from_le_bytes(*play), tick });
    let (first, mut rest) = rest.split_first_chunk::<8>()?;
    let mut inputs = Vec::new();
    while !rest.is_empty() {
        let (play, after) = rest.split_first_chunk::<8>()?;
        let (tick, after) = after.split_first_chunk::<8>()?;
        let (length, after) = after.split_first_chunk::<2>()?;
        let (bytes, after) = after.split_at_checked(u16::from_le_bytes(*length).into())?;
        inputs.push(StepInput { play: u64::from_le_bytes(*play), tick: u64::from_le_bytes(*tick), bytes: bytes.into() });
        rest = after;
    }
    Some(Inputs { run: u64::from_le_bytes(*run), tick: u64::from_le_bytes(*at), held, first: u64::from_le_bytes(*first), inputs })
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
    fn a_state_goes_in_pieces_in_any_order_twice() {
        let state = |tick, length: usize| SceneState { play: 3, tick, bytes: (0..length).map(|i| i as u8).collect() };
        let (big, small) = (state(7, 5000), state(8, 1));
        let datagrams = encode_state(&big);
        assert_eq!(datagrams.len(), 5);
        assert!(datagrams.iter().all(|d| d.len() <= MAX_DATAGRAM && decode::<ToGuest>(d) == Ok(None)));
        let mut pieces = Pieces::default();
        let mut add = |datagram: &Vec<u8>| pieces.add(decode_piece(datagram).unwrap());
        for datagram in datagrams[1..].iter().rev().chain(&datagrams[2..]) {
            assert_eq!(add(datagram), None);
        }
        assert_eq!(add(&encode_state(&small)[0]), Some(small), "the next one is whole first");
        assert_eq!(add(&datagrams[0]), Some(big));
        // Never finished: forgotten in the end.
        (10..200).for_each(|tick| assert_eq!(add(&encode_state(&state(tick, 5000))[0]), None));
        assert_eq!(pieces.states.len(), MOST_UNFINISHED);
        assert_eq!(decode_piece(&encode(&ToHost::Leave)), None);
        assert_eq!(decode_piece(&datagrams[0][..20]), None);
    }

    #[test]
    fn inputs_go_as_many_as_fit() {
        let input = |tick, length| StepInput { play: 2, tick, bytes: vec![tick as u8; length].into() };
        let inputs = [input(5, 40), input(5, 0), input(9, 1000), input(10, 200)];
        let held = Some(StateHeld { play: 2, tick: 0 });
        let bytes = encode_inputs(77, 12, held, 3, &inputs);
        assert!(bytes.len() <= MAX_DATAGRAM);
        assert_eq!(decode_inputs(&bytes), Some(Inputs { run: 77, tick: 12, held, first: 3, inputs: inputs[..3].to_vec() }));
        assert_eq!((decode_piece(&bytes), decode::<ToHost>(&bytes)), (None, Ok(None)));
        assert_eq!((decode_inputs(&bytes[..bytes.len() - 1]), decode_inputs(&encode(&ToHost::Leave))), (None, None));
        let biggest = MAX_DATAGRAM - INPUTS_HEAD - INPUT_HEAD;
        assert_eq!([biggest, biggest + 1].map(|n| fits(&input(1, n))), [true, false]);
        assert_eq!(decode_inputs(&encode_inputs(1, 0, None, 0, &[input(1, biggest)])).unwrap().inputs.len(), 1);
    }

    #[test]
    fn a_message_survives_and_nonsense_is_nothing() {
        let join = ToHost::Join { run: u64::MAX, build: Build { project: "demo".into(), ..Build::default() } };
        assert_eq!(decode(&encode(&join)), Ok(Some(join.clone())));
        for nonsense in [&b""[..], b"okam", b"okam\x01", b"okam\x07\x00{", b"hello there"] {
            assert_eq!(decode::<ToHost>(nonsense), Ok(None), "{nonsense:?}");
        }
        assert_eq!(decode::<ToGuest>(&encode(&join)), Ok(None), "the other end's");
        let mut other = encode(&join);
        other[4] = 99;
        assert_eq!(decode::<ToHost>(&other), Err(99));
    }
}
