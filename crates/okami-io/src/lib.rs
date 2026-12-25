//! okami's connection to the outside world.
//!
//! * [`midi`]: MIDI inputs (timestamped, hot-pluggable) and outputs.
//! * [`devices`]: the MIDI inputs as a block, [`MidiDevices`](devices::MidiDevices),
//!   the root of a `midi` workstream, feeding whatever provides
//!   [`MIDI_IN`](devices::MIDI_IN) (the audio engine).
//!
//! Neither is there in the browser (docs/design/web.md); the tag is.
//!
//! Asset loading (images, samples) is planned here too; see
//! `docs/agents/architecture.md`.

#[cfg(not(target_arch = "wasm32"))]
pub mod devices;
#[cfg(not(target_arch = "wasm32"))]
pub mod midi;

pub use okami_core;

use okami_block::Tag;
use okami_core::MidiEvent;

/// Live MIDI: provided by the inbox that plays it (the audio engine's
/// `MidiSource`), requested by `MidiDevices`' `events` outbox, so the
/// engine links them.
pub const MIDI_IN: Tag<MidiEvent> = Tag::named("okami_io::midi_in");
