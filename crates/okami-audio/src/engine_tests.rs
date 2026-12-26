//! The public interface, offline: `BlockAudioEngine::render` with chosen
//! timestamps instead of a sound card. In the crate, not `tests/`, for a
//! sound source: [`NodeDesc::Constant`] exists only in its own tests.

use std::time::Duration;

use okami_core::Timestamp;

use crate::{AudioConfig, AudioEngine, AudioError, AudioWorld, BlockAudioEngine, NodeDesc, NodeId};

const CONFIG: AudioConfig = AudioConfig { sample_rate: 48_000, max_block: 512 };

/// Renders `buffers` 10 ms buffers starting at buffer `first`; returns the
/// peak level.
fn peak(audio: &mut BlockAudioEngine, first: u64, buffers: u64) -> f32 {
    let mut out = vec![0.0; 480 * 2];
    let mut peak = 0.0f32;
    for i in first..first + buffers {
        audio.render(&mut out, 2, Timestamp::ZERO + Duration::from_millis(1000 + 10 * i));
        audio.collect_garbage();
        peak = out.iter().fold(peak, |p, s| p.max(s.abs()));
    }
    peak
}

/// The nodes wired in a row, the last into the speakers.
fn chain(nodes: &[NodeId]) -> AudioWorld {
    let mut world = AudioWorld::new();
    for pair in nodes.windows(2) {
        world.connect(pair[0], pair[1]);
    }
    world.connect(nodes[nodes.len() - 1], NodeId::SPEAKERS);
    world
}

fn with_source() -> (BlockAudioEngine, NodeId) {
    let mut audio = BlockAudioEngine::new(CONFIG);
    let source = audio.create_node(&NodeDesc::Constant).unwrap();
    (audio, source)
}

#[test]
fn a_source_wired_to_the_speakers_plays() {
    let (mut audio, source) = with_source();
    audio.submit(&chain(&[source])).unwrap();
    assert!(peak(&mut audio, 0, 5) > 0.4);
    // Unwired from the speakers: silence.
    audio.submit(&AudioWorld::new()).unwrap();
    assert!(peak(&mut audio, 5, 5) < 1e-6);
}

#[test]
fn rewiring_keeps_echoes_sounding() {
    let (mut audio, source) = with_source();
    let delay = audio.create_node(&NodeDesc::Delay).unwrap();
    audio.submit(&chain(&[source, delay])).unwrap();
    peak(&mut audio, 0, 5);

    // The source unplugged and a filter put behind the delay: a rebuild.
    // What the delay holds survives it, and comes back 0.35 s later.
    let filter = audio.create_node(&NodeDesc::LowPass).unwrap();
    audio.submit(&chain(&[delay, filter])).unwrap();
    assert!(peak(&mut audio, 5, 10) < 1e-3, "nothing goes in any more");
    assert!(peak(&mut audio, 15, 35) > 0.01, "the echo, through the filter");
}

#[test]
fn params_reach_nodes_and_persist() {
    let (mut audio, source) = with_source();
    let gain = audio.create_node(&NodeDesc::Gain).unwrap();
    let volume = audio.param::<f32>(gain, "db").unwrap();
    let mut world = chain(&[source, gain]);
    world.set_param(gain, volume, -60.0);
    audio.submit(&world).unwrap();
    peak(&mut audio, 0, 20); // let the gain glide down
    assert!(peak(&mut audio, 20, 5) < 1e-3, "-60 dB silences it");

    // A world that doesn't mention the parameter keeps its value.
    audio.submit(&chain(&[source, gain])).unwrap();
    assert!(peak(&mut audio, 25, 5) < 1e-3);
}

#[test]
fn a_bad_world_keeps_the_previous_wiring_playing() {
    let (mut audio, source) = with_source();
    let (a, b) = (audio.create_node(&NodeDesc::Gain).unwrap(), audio.create_node(&NodeDesc::Delay).unwrap());
    let good = chain(&[source, a, b]);
    audio.submit(&good).unwrap();
    assert!(peak(&mut audio, 0, 10) > 0.01);

    // A cycle: refused, and refused again while the world is the same.
    let mut cycle = good.clone();
    cycle.connect(b, a);
    for _ in 0..2 {
        let err = audio.submit(&cycle).unwrap_err();
        assert!(matches!(&err, AudioError::Patch(why) if why.contains("cycle")), "{err}");
    }
    assert!(peak(&mut audio, 10, 5) > 0.01, "the good wiring still plays");

    // Back to good: fine again.
    audio.submit(&good).unwrap();
}

#[test]
fn destroyed_nodes_are_skipped() {
    let (mut audio, source) = with_source();
    let world = chain(&[source]);
    audio.submit(&world).unwrap();
    assert!(peak(&mut audio, 0, 5) > 0.01);

    audio.destroy_node(source);
    audio.submit(&world).unwrap(); // still names it
    assert!(peak(&mut audio, 5, 5) < 1e-6);
    assert!(audio.node_params(source).is_none());
}

#[test]
fn updating_a_node_changes_what_it_is() {
    let (mut audio, source) = with_source();
    let world = chain(&[source]);
    audio.submit(&world).unwrap();
    assert!(peak(&mut audio, 0, 5) > 0.01);
    // The same ID and wires, now a gain with nothing going in.
    audio.update_node(source, &NodeDesc::Gain).unwrap();
    audio.submit(&world).unwrap();
    assert!(peak(&mut audio, 5, 5) < 1e-6);
}

#[test]
fn named_handles_are_checked() {
    let mut audio = BlockAudioEngine::new(CONFIG);
    let delay = audio.create_node(&NodeDesc::Delay).unwrap();
    assert!(audio.param::<f32>(delay, "feedback").is_ok());
    let err = audio.param::<f32>(delay, "cutof").unwrap_err();
    assert!(matches!(&err, AudioError::UnknownParam { available, .. } if available == "time, feedback, mix"), "{err}");

    assert_eq!(audio.output(delay, "out").unwrap().index, 0);
    assert!(matches!(audio.input(delay, "sidechain"), Err(AudioError::UnknownPin { .. })));
    assert!(matches!(audio.input(NodeId::SPEAKERS, "input"), Ok(pin) if pin.node == NodeId::SPEAKERS));

    audio.destroy_node(delay);
    assert!(matches!(audio.param::<f32>(delay, "mix"), Err(AudioError::UnknownNode(_))));
}
