//! The block tree behind [`BlockAudioEngine`](crate::BlockAudioEngine):
//!
//! ```text
//! audio  Audio        the workstream's root: links the patch to the output
//! ├─ patch  Patch     data-defined (design §6) from a PatchSpec: MIDI source + nodes
//! └─ output AudioOut  what the device plays; sums everything linked to it
//! ```
//!
//! The whole tree is rebuilt whenever the spec changes; blocks keep their
//! state, since their IDs derive from the root's, which stays.

use okami_block::{Block, BlockId, Child, InterfaceId, Key, LinkError, Linker, Ports, Registrar};

use crate::{
    AudioConfig, NodeDesc,
    blocks::{AudioOut, Delay, Gain, LowPass, MidiFilter, MidiSource, TestSynth, Transpose},
};

/// One end of a wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Endpoint {
    /// An interface of a node's block.
    Pin(BlockId, Key),
    /// The [`AudioOut`] (a sibling of the patch, under the root).
    Speakers,
}

/// Which blocks exist (by UUID) and which interfaces are wired.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct PatchSpec {
    pub nodes: Vec<(BlockId, NodeDesc)>,
    pub wires: Vec<(Endpoint, Endpoint)>,
}

/// The audio workstream's root, stepped by the sound card: one step per
/// buffer the device asks for. It holds the patch and the speakers
/// (`output`) and wires the patch's speaker wires to them; it does no
/// processing itself.
///
/// Real-time: nothing in this workstream may allocate, lock or wait.
/// Changing the patch builds a new tree elsewhere and swaps it in between
/// two buffers; blocks that stay keep their state (sounding notes, echo
/// tails).
#[derive(Ports)]
pub(crate) struct Audio {
    config: AudioConfig,
    spec: PatchSpec,
    /// Node interfaces wired to the speakers (taken out of the spec: the
    /// patch doesn't own the output).
    speakers: Vec<Endpoint>,
    #[child(init = Patch::new(self.config, std::mem::take(&mut self.spec)))]
    pub patch: Child<Patch>,
    #[child(init = AudioOut::new(self.config))]
    pub output: Child<AudioOut>,
}

impl Audio {
    pub fn new(config: AudioConfig, mut spec: PatchSpec) -> Self {
        let (speakers, wires) = spec.wires.into_iter().partition(|(_, to)| *to == Endpoint::Speakers);
        spec.wires = wires;
        let speakers = speakers.into_iter().map(|(from, _)| from).collect();
        Self { config, spec, speakers, patch: Child::default(), output: Child::default() }
    }
}

#[okami_block::block]
impl Block for Audio {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        // The nodes' interfaces float up through the patch, so they can be
        // linked from here by ID (decision 14).
        let output = InterfaceId { block: l.id_of(self.output), key: Key::named("input") };
        for &from in &self.speakers {
            let Endpoint::Pin(block, key) = from else { continue };
            l.connect_ids(InterfaceId { block, key }, output)?;
        }
        Ok(())
    }
}

/// The patch: the nodes placed by whoever drives the engine (or the module's
/// built-in synth patch), wired as you wired them, and the
/// [`MidiSource`] where live MIDI enters. Each "MIDI in" node is a filter
/// fed from that source. Its wires to the speakers are made by the root.
#[derive(Ports)]
pub(crate) struct Patch {
    config: AudioConfig,
    spec: PatchSpec,
    #[child]
    pub source: Child<MidiSource>,
    /// "MIDI in" nodes: fed from `source`.
    filters: Vec<Child<MidiFilter>>,
}

impl Patch {
    pub fn new(config: AudioConfig, spec: PatchSpec) -> Self {
        Self { config, spec, source: Child::default(), filters: Vec::new() }
    }
}

#[okami_block::block]
impl Block for Patch {
    fn register(&mut self, r: &mut Registrar) {
        let config = self.config;
        for &(id, desc) in &self.spec.nodes {
            let label = desc.title();
            match desc {
                NodeDesc::MidiIn { port, channel } => {
                    self.filters.push(r.child_with_id(id, label, MidiFilter::new(port, channel)));
                }
                NodeDesc::TestSynth => drop(r.child_with_id(id, label, TestSynth::new(config))),
                NodeDesc::Transpose => drop(r.child_with_id(id, label, Transpose::new())),
                NodeDesc::Gain => drop(r.child_with_id(id, label, Gain::new(config))),
                NodeDesc::LowPass => drop(r.child_with_id(id, label, LowPass::new(config))),
                NodeDesc::Delay => drop(r.child_with_id(id, label, Delay::new(config))),
            }
        }
    }

    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        for &filter in &self.filters {
            l.connect(l[self.source].out, l[filter].input)?;
        }
        for &(from, to) in &self.spec.wires {
            // Speaker wires were taken out by `Audio::new`.
            let (Endpoint::Pin(fb, fk), Endpoint::Pin(tb, tk)) = (from, to) else { continue };
            l.connect_ids(InterfaceId { block: fb, key: fk }, InterfaceId { block: tb, key: tk })?;
        }
        Ok(())
    }
}
