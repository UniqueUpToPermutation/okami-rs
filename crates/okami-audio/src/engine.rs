//! [`BlockAudioEngine`]: the [`AudioEngine`] implementation, on blocks.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard},
};

use okami_block::{BlockId, BuildError, Engine, EngineError, EngineSnapshot, InterfaceId, Key, Workstream, WorkstreamId};
use okami_core::{Clock, Timestamp};

use crate::{
    AudioConfig, AudioEngine, AudioStream, AudioWorld, DeviceError, NodeDesc, NodeId, OutputDevice, ParamInfo,
    ParamKey, ParamKind, ParamValue, PinInfo, SPEAKER_INPUTS, Signal, Stats,
    driver::{AudioDriver, StatsHandle},
    patch::{Audio, Endpoint, PatchSpec},
};

/// What can go wrong talking to an [`AudioEngine`]. Nothing here is fatal:
/// whatever was playing keeps playing.
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("no node {0:?}")]
    UnknownNode(NodeId),
    #[error("{node:?} has no parameter {name:?} (available: {available})")]
    UnknownParam { node: NodeId, name: String, available: String },
    #[error("{node:?}'s parameter {name:?} is {found:?}, not {expected:?}")]
    ParamKindMismatch { node: NodeId, name: String, expected: ParamKind, found: ParamKind },
    #[error("{node:?} has no {direction} called {name:?} (available: {available})")]
    UnknownPin { node: NodeId, direction: &'static str, name: String, available: String },
    #[error("{node:?} has no {direction} number {index}")]
    NoSuchPin { node: NodeId, direction: &'static str, index: u16 },
    #[error("can't wire {from:?} ({from_signal:?}) into {to:?} ({to_signal:?})")]
    SignalMismatch { from: NodeId, from_signal: Signal, to: NodeId, to_signal: Signal },
    /// The world's wiring can't be built (e.g. a cycle, or two wires into
    /// one audio input). The previous wiring keeps playing.
    #[error("the patch can't be built: {0}")]
    Patch(String),
    /// The audio thread hasn't picked up earlier changes yet (or isn't
    /// running). Submit again later.
    #[error("the audio thread hasn't caught up with earlier changes yet")]
    Busy,
    #[error("the engine is already playing")]
    AlreadyStarted,
    #[error(transparent)]
    Device(#[from] DeviceError),
}

struct Node {
    /// The UUID of the node's block: stable for the node's lifetime, so
    /// the block keeps its state (echoes) across rewiring.
    block: BlockId,
    desc: NodeDesc,
}

/// The audio engine: nodes are blocks in a real-time `okami_block`
/// workstream, which the sound card's callback steps.
///
/// * [`submit`](AudioEngine::submit) turns a changed set of nodes or wires
///   into a rebuild of the block tree, swapped in on the audio thread
///   between two steps (nodes keep their state); parameter changes are sent
///   to the blocks directly. Nothing here ever waits for the audio thread.
/// * [`start`](Self::start) plays it on a sound card; or, without one,
///   [`render`](Self::render) computes it offline.
pub struct BlockAudioEngine {
    config: AudioConfig,
    /// The block engine this audio workstream lives in: its own, or one
    /// shared with other modules (`okami-engine`). Locked only on control
    /// threads (the UI, the engine host), never by the audio callback,
    /// which owns the stepping side.
    engine: Arc<Mutex<Engine>>,
    workstream: WorkstreamId,
    /// Until `start` moves it to the audio thread.
    driver: Option<AudioDriver>,
    stats: StatsHandle,
    nodes: BTreeMap<NodeId, Node>,
    /// The spec the workstream was last rebuilt from.
    applied: PatchSpec,
    /// The last spec that failed to build, and why: not retried until the
    /// world changes.
    failed: Option<(PatchSpec, String)>,
    /// Parameter values the blocks have been sent.
    sent: HashMap<(NodeId, ParamKey), ParamValue>,
}

impl BlockAudioEngine {
    /// An engine with no nodes. For a sound card, use its
    /// [`OutputDevice::audio_config`].
    pub fn new(config: AudioConfig) -> Self {
        Self::in_engine(config, Arc::new(Mutex::new(Engine::new())), "audio")
    }

    /// Like [`new`](Self::new), adding the audio workstream (labelled
    /// `label`) to a block engine shared with others, so their workstreams
    /// can exchange mail with it and inspection sees them all. The audio
    /// thread never locks `engine`.
    pub fn in_engine(config: AudioConfig, engine: Arc<Mutex<Engine>>, label: &str) -> Self {
        let applied = PatchSpec::default();
        let workstream =
            Workstream::build_realtime(Audio::new(config, applied.clone())).expect("an empty patch always builds");
        let mut guard = lock(&engine);
        let id = guard.add(label, workstream);
        guard.set_icon(id, "unmute").expect("just added");
        // The sound card's callback: a compute-heavy thread of its own, so
        // the parallel pool leaves it a core.
        guard.set_heavy_thread(id, true).expect("just added");
        let root = guard.root::<Audio>(id).expect("just added");
        let output = root.output;
        let output = guard.get(output).expect("built").input;
        let driver = AudioDriver::new(guard.take(id).expect("just added"), output, config);
        drop(guard);
        Self {
            config,
            stats: driver.stats(),
            engine,
            workstream: id,
            driver: Some(driver),
            nodes: BTreeMap::new(),
            applied,
            failed: None,
            sent: HashMap::new(),
        }
    }

    /// Play on `device`: the audio computation moves to its thread. Sound
    /// stops when the returned stream is dropped. `clock` must be the clock
    /// the program's events are stamped with. Can be done once; if the device fails
    /// to start (other than a sample-rate mismatch, checked first), the
    /// engine can't be started again.
    pub fn start(&mut self, device: OutputDevice, clock: Clock) -> Result<AudioStream, AudioError> {
        let device_rate = device.audio_config().sample_rate;
        if device_rate != self.config.sample_rate {
            return Err(DeviceError::SampleRateMismatch { driver: self.config.sample_rate, device: device_rate }.into());
        }
        let driver = self.driver.take().ok_or(AudioError::AlreadyStarted)?;
        Ok(device.start(driver, clock)?)
    }

    /// Compute the stretch of time ending at `now` into `output`
    /// (interleaved, `channels` samples per frame), without a sound card:
    /// for tests, offline bouncing, or keeping a device-less engine
    /// running. Silence once [`start`](Self::start)ed. Never allocates.
    pub fn render(&mut self, output: &mut [f32], channels: usize, now: Timestamp) {
        match &mut self.driver {
            Some(driver) => driver.render(output, channels, now),
            None => output.fill(0.0),
        }
    }

    /// Free what the audio thread has finished with. [`submit`] does this;
    /// call it when rendering offline without submitting.
    ///
    /// [`submit`]: AudioEngine::submit
    pub fn collect_garbage(&mut self) {
        crate::sounds::sweep_left();
        self.engine().collect_garbage();
    }

    /// The block engine's structure (workstreams, blocks, links), for
    /// inspection tools like the VS Code extension (`okami-vscode`). Plain
    /// data; allocates, so take one only when [`revision`](Self::revision)
    /// moved.
    ///
    /// Deliberately not on [`AudioEngine`]: it shows this implementation's
    /// blocks, which the trait hides.
    pub fn snapshot(&self) -> EngineSnapshot {
        self.engine().snapshot()
    }

    /// Changes whenever the block structure does (a node or wire change
    /// that rebuilt the tree). Cheap.
    pub fn revision(&self) -> u64 {
        self.engine().revision()
    }

    /// The audio workstream's ID in its block engine.
    pub fn workstream(&self) -> WorkstreamId {
        self.workstream
    }

    fn engine(&self) -> MutexGuard<'_, Engine> {
        lock(&self.engine)
    }

    /// The block tree the world describes.
    fn spec(&self, world: &AudioWorld) -> Result<PatchSpec, AudioError> {
        let nodes = self.nodes.values().map(|n| (n.block, n.desc)).collect();
        let mut wires = Vec::with_capacity(world.wires().len());
        for &(from, to) in world.wires() {
            // Wires to or from destroyed nodes are skipped, like draws of
            // destroyed meshes.
            let Some(source) = self.nodes.get(&from.node) else { continue };
            let Some(out) = source.desc.outputs().get(usize::from(from.index)) else {
                return Err(AudioError::NoSuchPin { node: from.node, direction: "output", index: from.index });
            };
            let (end, input) = if to.node == NodeId::SPEAKERS {
                (Endpoint::Speakers, SPEAKER_INPUTS.get(usize::from(to.index)))
            } else {
                let Some(target) = self.nodes.get(&to.node) else { continue };
                let input = target.desc.inputs().get(usize::from(to.index));
                (Endpoint::Pin(target.block, input.map_or(Key::new(0), |i| Key::named(&i.name))), input)
            };
            let Some(input) = input else {
                return Err(AudioError::NoSuchPin { node: to.node, direction: "input", index: to.index });
            };
            if out.signal != input.signal {
                return Err(AudioError::SignalMismatch {
                    from: from.node,
                    from_signal: out.signal,
                    to: to.node,
                    to_signal: input.signal,
                });
            }
            wires.push((Endpoint::Pin(source.block, Key::named(&out.name)), end));
        }
        Ok(PatchSpec { nodes, wires })
    }

    /// Rebuild the block tree if the world's nodes or wires changed.
    fn apply_wiring(&mut self, world: &AudioWorld) -> Result<(), AudioError> {
        let spec = self.spec(world)?;
        if spec == self.applied {
            return Ok(());
        }
        if let Some((failed, why)) = &self.failed
            && *failed == spec
        {
            return Err(AudioError::Patch(why.clone()));
        }
        // Bound first: a guard in a `match` scrutinee would stay locked
        // (and borrow `self`) for the whole match.
        let rebuilt = self.engine().rebuild(self.workstream, Audio::new(self.config, spec.clone()));
        match rebuilt {
            Ok(()) => {
                self.applied = spec;
                self.failed = None;
                Ok(())
            }
            Err(EngineError::Build(BuildError::Busy)) => Err(AudioError::Busy),
            Err(err) => {
                let why = err.to_string();
                self.failed = Some((spec, why.clone()));
                Err(AudioError::Patch(why))
            }
        }
    }

    /// Send parameter values that changed since they were last sent.
    fn apply_params(&mut self, world: &AudioWorld) {
        for setting in world.params() {
            let Some(node) = self.nodes.get(&setting.node) else { continue };
            let slot = (setting.node, setting.param);
            if self.sent.get(&slot) == Some(&setting.value) {
                continue;
            }
            let input = InterfaceId { block: node.block, key: setting.param.0 };
            let result = match setting.value {
                ParamValue::F32(value) => self.engine().set_id(input, value),
            };
            // On error (the node's block isn't built yet because its rebuild
            // failed or is waiting, or the queue is full), try again at the
            // next submit.
            if result.is_ok() {
                self.sent.insert(slot, setting.value);
            }
        }
    }
}

impl AudioEngine for BlockAudioEngine {
    fn config(&self) -> AudioConfig {
        self.config
    }

    fn create_node(&mut self, desc: &NodeDesc) -> Result<NodeId, AudioError> {
        let id = NodeId::next();
        self.nodes.insert(id, Node { block: BlockId::random(), desc: *desc });
        Ok(id)
    }

    fn update_node(&mut self, id: NodeId, desc: &NodeDesc) -> Result<(), AudioError> {
        let node = self.nodes.get_mut(&id).ok_or(AudioError::UnknownNode(id))?;
        node.desc = *desc;
        Ok(())
    }

    fn destroy_node(&mut self, id: NodeId) {
        if self.nodes.remove(&id).is_some() {
            self.sent.retain(|(node, _), _| *node != id);
        }
    }

    fn node_inputs(&self, node: NodeId) -> Option<&[PinInfo]> {
        if node == NodeId::SPEAKERS {
            return Some(SPEAKER_INPUTS);
        }
        self.nodes.get(&node).map(|n| n.desc.inputs())
    }

    fn node_outputs(&self, node: NodeId) -> Option<&[PinInfo]> {
        if node == NodeId::SPEAKERS {
            return Some(&[]);
        }
        self.nodes.get(&node).map(|n| n.desc.outputs())
    }

    fn node_params(&self, node: NodeId) -> Option<&[ParamInfo]> {
        if node == NodeId::SPEAKERS {
            return Some(&[]);
        }
        self.nodes.get(&node).map(|n| n.desc.params())
    }

    fn submit(&mut self, world: &AudioWorld) -> Result<(), AudioError> {
        let wiring = self.apply_wiring(world);
        self.apply_params(world);
        self.engine().collect_garbage();
        wiring
    }

    fn stats(&self) -> Stats {
        self.stats.read()
    }
}

/// Lock the shared engine. A thread that panicked while holding it leaves
/// it usable (control-side data only), so poisoning is ignored: the show
/// goes on.
fn lock(engine: &Mutex<Engine>) -> MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
