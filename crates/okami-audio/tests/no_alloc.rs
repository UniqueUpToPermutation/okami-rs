//! The audio thread must never allocate: allocation can take a lock inside
//! the allocator and stall for an unbounded time. This test installs an
//! allocator that **aborts** on any allocation inside `assert_no_alloc`, and
//! drives the engine through everything it does live: chunking, every node
//! kind, sounds, parameter changes, and rewiring swapped in mid-performance.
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
    // Nothing plays: silence goes through, by the same code as sound.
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

/// Sounds starting, moving, ending and being stopped, on buses with a
/// listener, and freed: never by the audio thread, though it's often the
/// last to use them.
#[test]
fn playing_sounds_never_allocates_nor_frees() {
    use std::sync::{Arc, Mutex};

    use okami_audio::{BusId, Listener3d, PlayingSound, SoundId, SOUNDS, SoundFrame, SoundKeeper, build_buses};
    use okami_animation::{Interpolation, Key, SoundCue, Value};
    use okami_core::SoundSamples;

    let engine = Arc::new(Mutex::new(okami_block::Engine::new()));
    let mut audio = BlockAudioEngine::in_engine(CONFIG, engine.clone(), "audio");
    let buses = toml::from_str("[world]\nfilters = [{ kind = \"listener_3d\" }, { kind = \"delay\" }]").unwrap();
    let mut world = build_buses(&mut audio, &buses).unwrap();
    audio.submit(&world).unwrap();
    let mail = engine.lock().unwrap().sender_tag(SOUNDS).unwrap();
    let curves = |n: f32| {
        let key = |time, value| Key::new(time, Value::number(value), Interpolation::Bezier);
        let volume_keys = vec![key(0.0, -n), key(0.005, 0.0), key(0.01, -6.0)];
        let cue = SoundCue { volume_keys, pan_keys: vec![key(0.0, -1.0), key(0.02, 1.0)], ..SoundCue::new("main", 0.0, "a.wav") };
        Arc::new(cue.curves().unwrap())
    };
    let mut keeper = SoundKeeper::default();
    let mut out = vec![0.0f32; 480 * 2];
    let mut now = Timestamp::ZERO + Duration::from_secs(1);
    let mut loudest = 0.0f32;
    for i in 0..600u32 {
        // Others every few buffers; some buffers get two frames, some none.
        for step in 0..(i % 3) {
            let count = (i / 7) % 5 * 40; // up to more than there are voices
            let sounds = (0..count).map(|n| {
                let samples = Arc::new(SoundSamples::new(44_100, vec![vec![0.01; 1000]]).unwrap());
                let (id, bus) = (SoundId::OneOff(u64::from(n + i / 20)), BusId::of(if n % 2 == 0 { "world" } else { "master" }));
                PlayingSound {
                    speed: 1.5,
                    pan: n as f32 / count as f32,
                    looping: n % 3 == 0,
                    curves: (n % 2 == 0).then(|| curves(n as f32)),
                    start: 0.001 * (n % 4) as f32,
                    end: (n % 5 == 0).then_some(0.01),
                    position: Some(glam::Vec3::new(n as f32 - 20.0, step as f32, 0.0)),
                    far: 30.0,
                    ..PlayingSound::new(id, samples, bus)
                }
            });
            let listener_3d = Some(Listener3d { position: glam::Vec3::ZERO, right: glam::Vec3::X });
            mail.send(keeper.send(SoundFrame { sounds: sounds.collect(), listener_2d: None, listener_3d }));
        }
        if i == 300 {
            // Its keeper goes, with sounds still playing; and the blocks are rebuilt.
            keeper = SoundKeeper::default();
            let gain = audio.create_node(&NodeDesc::Gain).unwrap();
            world.connect(gain, NodeId::SPEAKERS);
            audio.submit(&world).unwrap();
        }
        assert_no_alloc(|| audio.render(&mut out, 2, now));
        audio.collect_garbage();
        loudest = out.iter().fold(loudest, |a, s| a.max(s.abs()));
        now = now + Duration::from_millis(10);
    }
    assert!(loudest > 0.01);
    assert_eq!(audio.stats().disabled_blocks, 0);
}
