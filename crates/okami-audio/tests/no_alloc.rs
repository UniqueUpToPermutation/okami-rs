//! The audio thread must never allocate: allocation can take a lock inside
//! the allocator and stall for an unbounded time. This test installs an
//! allocator that **aborts** on any allocation inside `assert_no_alloc`, and
//! drives the engine through everything it does live: chunking, every node
//! kind, parameter changes, and rewiring swapped in mid-performance.
//!
//! (It's its own test binary because the global allocator is per binary.)

use std::time::Duration;

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use okami_audio::{AudioConfig, AudioEngine, AudioWorld, BlockAudioEngine, NodeDesc, NodeId};
use okami_core::Timestamp;

#[global_allocator]
static ALLOCATOR: AllocDisabler = AllocDisabler;

const CONFIG: AudioConfig = AudioConfig { sample_rate: 48_000, max_block: 128 };

#[test]
fn the_audio_path_never_allocates() {
    let mut audio = BlockAudioEngine::new(CONFIG);
    let low_pass = audio.create_node(&NodeDesc::LowPass).unwrap();
    let delay = audio.create_node(&NodeDesc::Delay).unwrap();
    // No node makes sound: silence goes through, by the same code as sound.
    let mut gains: Vec<NodeId> = vec![audio.create_node(&NodeDesc::Gain).unwrap()];
    let cutoff = audio.param::<f32>(low_pass, "cutoff").unwrap();
    let delay_time = audio.param::<f32>(delay, "time").unwrap();
    let volume = audio.param::<f32>(gains[0], "db").unwrap();

    // 480 frames: not a multiple of max_block, like a WASAPI period.
    let mut out = vec![0.0f32; 480 * 2];
    let period = Duration::from_secs_f64(480.0 / 48_000.0);
    let mut now = Timestamp::ZERO + Duration::from_secs(1);
    let mut world = AudioWorld::new();

    for i in 0..300u32 {
        // Control-side work (may allocate: it's not the audio thread).
        // Every 60 buffers, a different number of gains: a rebuild.
        if i % 60 == 30 {
            let wanted = 1 + (i as usize / 60) % 3;
            while gains.len() < wanted {
                gains.push(audio.create_node(&NodeDesc::Gain).unwrap());
            }
            while gains.len() > wanted {
                audio.destroy_node(gains.pop().unwrap());
            }
        }
        // gain(s) → low-pass → delay → speakers.
        world.clear();
        for &gain in &gains {
            world.connect(gain, low_pass);
            world.set_param(gain, volume, (i % 13) as f32 - 6.0);
        }
        world.connect(low_pass, delay);
        world.connect(delay, NodeId::SPEAKERS);
        world.set_param(low_pass, cutoff, 200.0 + 50.0 * (i % 100) as f32);
        world.set_param(delay, delay_time, 0.05 + 0.005 * (i % 50) as f32);
        audio.submit(&world).unwrap();

        assert_no_alloc(|| audio.render(&mut out, 2, now));
        now = now + period;
    }

    let stats = audio.stats();
    assert_eq!(stats.callbacks, 300);
    assert_eq!(stats.disabled_blocks, 0);
}
