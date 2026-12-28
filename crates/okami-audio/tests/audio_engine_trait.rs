//! The `AudioEngine` trait can be implemented without a sound card or
//! blocks, so code that builds patches can be written once against the
//! trait and tested anywhere.

use std::collections::HashMap;

use okami_audio::{
    AudioConfig, AudioEngine, AudioError, AudioWorld, NodeDesc, NodeId, ParamInfo, PinInfo, SPEAKER_INPUTS,
    Stats,
};

/// A fake engine that records what it was asked to do.
#[derive(Default)]
struct Recording {
    nodes: HashMap<NodeId, NodeDesc>,
    /// Wire count of each submitted world.
    submits: Vec<usize>,
}

impl AudioEngine for Recording {
    fn config(&self) -> AudioConfig {
        AudioConfig::new(48_000)
    }
    fn create_node(&mut self, desc: &NodeDesc) -> Result<NodeId, AudioError> {
        let id = NodeId::next();
        self.nodes.insert(id, *desc);
        Ok(id)
    }
    fn update_node(&mut self, id: NodeId, desc: &NodeDesc) -> Result<(), AudioError> {
        *self.nodes.get_mut(&id).ok_or(AudioError::UnknownNode(id))? = *desc;
        Ok(())
    }
    fn destroy_node(&mut self, id: NodeId) {
        self.nodes.remove(&id);
    }
    fn node_inputs(&self, node: NodeId) -> Option<&[PinInfo]> {
        if node == NodeId::SPEAKERS {
            return Some(SPEAKER_INPUTS);
        }
        self.nodes.get(&node).map(|d| d.inputs())
    }
    fn node_outputs(&self, node: NodeId) -> Option<&[PinInfo]> {
        self.nodes.get(&node).map(|d| d.outputs())
    }
    fn node_params(&self, node: NodeId) -> Option<&[ParamInfo]> {
        self.nodes.get(&node).map(|d| d.params())
    }
    fn submit(&mut self, world: &AudioWorld) -> Result<(), AudioError> {
        self.submits.push(world.wires().len());
        Ok(())
    }
    fn stats(&self) -> Stats {
        Stats::default()
    }
}

/// Patch-building code written against the trait.
fn build_patch(audio: &mut impl AudioEngine, world: &mut AudioWorld) -> Result<NodeId, AudioError> {
    let gain = audio.create_node(&NodeDesc::Gain)?;
    let delay = audio.create_node(&NodeDesc::Delay)?;
    let filter = audio.create_node(&NodeDesc::LowPass)?;
    let cutoff = audio.param::<f32>(filter, "cutoff")?;
    world.connect(gain, audio.input(delay, "input")?);
    world.connect(delay, filter);
    world.connect(audio.output(filter, "out")?, NodeId::SPEAKERS);
    world.set_param(filter, cutoff, 1200.0);
    audio.submit(world)?;
    Ok(filter)
}

#[test]
fn patches_can_be_built_against_the_trait() {
    let mut fake = Recording::default();
    let mut world = AudioWorld::new();
    let filter = build_patch(&mut fake, &mut world).unwrap();

    assert_eq!(fake.nodes.len(), 3);
    assert_eq!(fake.submits, [3]);
    assert_eq!(world.params().len(), 1);
    assert_eq!(world.params()[0].node, filter);

    // Default methods check names against the fake's lists.
    assert!(matches!(fake.param::<f32>(filter, "nope"), Err(AudioError::UnknownParam { .. })));
    assert!(matches!(fake.param::<f32>(NodeId::next(), "cutoff"), Err(AudioError::UnknownNode(_))));
}

#[test]
fn worlds_are_plain_data() {
    // Send + Sync + Clone + comparable: buildable on a simulation thread.
    fn assert_plain<T: Send + Sync + Clone + PartialEq + 'static>() {}
    assert_plain::<AudioWorld>();
    assert_plain::<NodeId>();
    assert_plain::<NodeDesc>();
}
