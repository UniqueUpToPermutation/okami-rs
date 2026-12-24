//! MIDI inputs as a **block**: [`MidiDevices`], the root of a `midi`
//! workstream (owner, 2026-12-05: MIDI "in its own workstream"; device
//! handling in a small workstream of its own, each input's callback
//! posting straight to audio).
//!
//! ```text
//!  midi   MidiDevices: opens every input, hot-plugs about once a second
//!           │ events (outbox, requests MIDI_IN), sent by each input's callback
//!           ▼
//!  audio  MidiSource (its inbox provides MIDI_IN) → synth → …
//! ```
//!
//! midir calls back on threads of its own (the OS's MIDI threads), which
//! no library lets us replace. So each input's callback stamps the event
//! and sends it through the block's own `events` outbox with an
//! [`okami_block::Forwarder`]: straight into the inboxes it's linked to,
//! with no hop through this workstream's thread, and the link is in the
//! graph like any other. Listing and opening ports (which allocates, locks
//! and can take milliseconds) happens here, never on the audio thread.

use std::time::Duration;

use okami_block::{Block, Forwarder, Io, Out, Outbox, Ports, SHOULD_LOOP, Tag, Waited};
use okami_core::{Clock, MidiEvent, PortId};

use crate::midi::{MidiInputs, MidiSink};

/// Live MIDI: provided by the inbox that plays it (the audio engine's
/// `MidiSource`), requested by [`MidiDevices`]' `events` outbox, so the
/// engine links them.
pub const MIDI_IN: Tag<MidiEvent> = Tag::named("okami_io::midi_in");

/// How often [`MidiDevices`] looks for inputs plugged in or out by
/// default.
pub const REFRESH: Duration = Duration::from_millis(500);

/// A MIDI input that's open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MidiInput {
    /// Stable for the device's name across unplugging and replugging.
    pub port: PortId,
    pub name: String,
}

impl MidiSink for Forwarder<MidiEvent> {
    fn send(&mut self, event: MidiEvent) {
        Forwarder::send(self, event);
    }
}

/// The MIDI keyboards and controllers plugged into this computer: keeps
/// every input open (or only those whose names contain one of
/// [`only`](Self::only)'s patterns), opening ones plugged in and closing
/// ones unplugged, checked about twice a second.
///
/// Played notes don't pass through this workstream: each input's callback
/// (a thread of the OS's) stamps the event with the engine clock and sends
/// it straight through the `events` outbox to the audio workstream's
/// `MidiSource` (linked by the [`MIDI_IN`] tag), so this block's pace adds
/// no latency. Listing and opening ports, which is slow and allocates,
/// happens here and never on the audio thread.
///
/// Mails the open inputs to `inputs` whenever they change (the app's
/// device list). Sleeps between checks, woken at once to shut down.
#[derive(Ports)]
pub struct MidiDevices {
    clock: Clock,
    refresh: Duration,
    filters: Vec<String>,
    /// Made on the first step, when the outbox can be forwarded.
    devices: Option<MidiInputs<Forwarder<MidiEvent>>>,
    /// The open inputs, as last mailed.
    open: Vec<MidiInput>,
    /// Every event from every input, sent by the inputs' callbacks.
    #[outbox(requests = MIDI_IN)]
    pub events: Outbox<MidiEvent>,
    /// The open inputs, each time they change (and once at the start).
    #[outbox]
    pub inputs: Outbox<Vec<MidiInput>>,
    #[output(provides = SHOULD_LOOP)]
    pub again: Out<bool>,
}

impl MidiDevices {
    /// Events are stamped with `clock`: share it with everything that
    /// compares times (audio, the sim).
    pub fn new(clock: Clock) -> Self {
        Self {
            clock,
            refresh: REFRESH,
            filters: Vec::new(),
            devices: None,
            open: Vec::new(),
            events: Outbox::default(),
            inputs: Outbox::default(),
            again: Out::default(),
        }
    }

    /// Only open inputs whose names contain `pattern` (case-insensitive;
    /// call again to allow several). Empty: all.
    pub fn only(mut self, pattern: &str) -> Self {
        if !pattern.is_empty() {
            self.filters.push(pattern.to_owned());
        }
        self
    }

    /// Look for inputs plugged in or out this often.
    pub fn refresh_every(mut self, refresh: Duration) -> Self {
        self.refresh = refresh;
        self
    }
}

#[okami_block::block]
impl Block for MidiDevices {
    fn process(&mut self, io: &Io) {
        let devices = self.devices.get_or_insert_with(|| {
            let forward = io.forward(self.events);
            self.filters.iter().fold(MidiInputs::new(self.clock, forward), |inputs, f| inputs.only(f))
        });
        devices.refresh();
        let open: Vec<MidiInput> =
            devices.connected().iter().map(|i| MidiInput { port: i.port(), name: i.name().to_owned() }).collect();
        if io.step() == 0 || open != self.open {
            io.send(self.inputs, open.clone());
            self.open = open;
        }
        *io.write(self.again) = io.sleep(self.refresh) != Waited::Interrupted;
    }
}

#[cfg(test)]
mod tests {
    use okami_block::{Block, Delivery, Engine, Inbox, Ports, Workstream};

    use super::*;

    /// Stands in for the audio engine's `MidiSource`.
    #[derive(Ports, Default)]
    struct Player {
        #[inbox(provides = MIDI_IN)]
        midi: Inbox<MidiEvent>,
    }
    #[okami_block::block]
    impl Block for Player {}

    /// Talks to the real MIDI system; fine with no devices attached.
    #[test]
    fn links_to_the_player_by_tag_and_mails_the_open_inputs() {
        let mut engine = Engine::new();
        let devices = MidiDevices::new(Clock::new()).only("no device is called this").refresh_every(Duration::ZERO);
        let midi = engine.add("midi", Workstream::build(devices).unwrap());
        engine.add("audio", Workstream::build(Player::default()).unwrap());
        engine.check_tags().unwrap();
        assert!(engine.snapshot().mail_links.iter().any(|l| l.by_tag), "events → the player, by tag");

        let outbox = engine.root::<MidiDevices>(midi).unwrap().inputs;
        let inputs = engine.listen(outbox, Delivery::default()).unwrap();
        let ws = engine.workstream_mut(midi).unwrap();
        ws.step();
        assert!(ws.should_loop());
        ws.step();
        assert!(ws.failures().is_empty(), "{:?}", ws.failures());
        // Once at the start (none open), then only on a change.
        assert_eq!(inputs.drain().collect::<Vec<_>>(), [Vec::<MidiInput>::new()]);
    }
}
