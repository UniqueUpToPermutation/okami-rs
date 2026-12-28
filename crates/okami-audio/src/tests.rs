//! Block-level tests (the blocks and driver are private), rendered offline: `AudioDriver::render`
//! with chosen timestamps, so timing is exact and no sound card is needed.
//! Patches run in a real-time workstream controlled by an `Engine`, as in
//! the app.

use std::time::Duration;

use okami_block::{Block, Child, Engine, Io, LinkError, Linker, Out, Ports, Workstream};
use okami_core::Timestamp;

use crate::{
    AudioBuf, AudioConfig, AudioContext,
    blocks::{AudioOut, Gain},
    driver::AudioDriver,
};

const RATE: u32 = 48_000;
/// Frames per simulated device buffer.
const BUFFER: usize = 256;
/// A small `max_block`, so device buffers are processed in several steps.
const CONFIG: AudioConfig = AudioConfig { sample_rate: RATE, max_block: 64 };

// ---- timing helpers -----------------------------------------------------------------

/// Time of the first device buffer's end. Later buffers follow on.
const T0: Duration = Duration::from_secs(1);

fn buffer_end(index: u64) -> Timestamp {
    Timestamp::ZERO + T0 + frames(index * BUFFER as u64)
}

fn frames(n: u64) -> Duration {
    Duration::from_nanos((n * 1_000_000_000).div_ceil(u64::from(RATE)))
}

// ---- knobs and output ---------------------------------------------------------------

/// A constant → gain → output.
#[derive(Ports)]
struct Louder {
    #[child(init = Constant::new([1.0, 1.0]))]
    source: Child<Constant>,
    #[child(init = Gain::new(CONFIG))]
    gain: Child<Gain>,
    #[child(init = AudioOut::new(CONFIG))]
    output: Child<AudioOut>,
}

#[okami_block::block]
impl Block for Louder {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.source].out, l[self.gain].input)?;
        l.connect(l[self.gain].out, l[self.output].input)
    }
}

#[test]
fn knobs_glide_to_where_they_are_set() {
    let mut engine = Engine::new();
    let root = Louder { source: Child::default(), gain: Child::default(), output: Child::default() };
    let id = engine.add("audio", Workstream::build_realtime(root).unwrap());
    let root = engine.root::<Louder>(id).unwrap();
    let output = engine.get(root.output).unwrap().input;
    let db = engine.get(root.gain).unwrap().db;
    let mut driver = AudioDriver::new(engine.take(id).unwrap(), output, CONFIG);
    // The left channel of each buffer from `first`, 20 of them (~100 ms).
    let mut render = |first: u64| {
        let mut out = vec![0.0; BUFFER * 2];
        let mut left = Vec::new();
        for index in first..first + 20 {
            driver.render(&mut out, 2, buffer_end(index));
            left.extend(out.chunks(2).map(|f| f[0]));
        }
        left
    };

    // Set from the control side, while the driver owns the workstream.
    engine.set(db, 0.0).unwrap();
    let up = render(0);
    assert!((up[up.len() - 1] - 1.0).abs() < 1e-3, "0 dB passes the sound unchanged: {}", up[up.len() - 1]);
    engine.set(db, -60.0).unwrap();
    let down = render(20);
    // Smoothing approaches zero exponentially: inaudible, not exactly 0.
    assert!(down[down.len() - 1].abs() < 1e-3, "-60 dB is (nearly) silence: {}", down[down.len() - 1]);
    for samples in [up, down] {
        assert!(samples.windows(2).all(|w| (w[1] - w[0]).abs() < 0.01), "no jump: it would click");
    }
}

/// Outputs a constant (left, right).
#[derive(Ports)]
pub(crate) struct Constant {
    value: [f32; 2],
    // The most frames any test's config has in a step.
    #[output(initial = AudioBuf::new(AudioConfig::new(RATE)))]
    out: Out<AudioBuf>,
}

impl Constant {
    pub(crate) fn new(value: [f32; 2]) -> Self {
        Self { value, out: Out::default() }
    }
}

#[okami_block::block]
impl Block for Constant {
    fn process(&mut self, io: &Io) {
        let Some(ctx) = io.context::<AudioContext>() else { return };
        let mut out = io.write(self.out);
        let [l, r] = out.write(ctx.frames);
        l.fill(self.value[0]);
        r.fill(self.value[1]);
    }
}

#[derive(Ports)]
struct TwoConstants {
    a: [f32; 2],
    b: [f32; 2],
    #[child(init = Constant::new(self.a))]
    first: Child<Constant>,
    #[child(init = Constant::new(self.b))]
    second: Child<Constant>,
    #[child(init = AudioOut::new(CONFIG))]
    output: Child<AudioOut>,
}

#[okami_block::block]
impl Block for TwoConstants {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.first].out, l[self.output].input)?;
        l.connect(l[self.second].out, l[self.output].input)
    }
}

fn constants(a: [f32; 2], b: [f32; 2]) -> AudioDriver {
    let root = TwoConstants { a, b, first: Child::default(), second: Child::default(), output: Child::default() };
    let ws = Workstream::build_realtime(root).unwrap();
    let output = ws.get(ws.root::<TwoConstants>().unwrap().output).unwrap().input;
    AudioDriver::new(ws, output, CONFIG)
}

#[test]
fn the_output_sums_its_inputs() {
    let mut driver = constants([0.25, 0.1], [0.5, 0.2]);
    let mut out = vec![0.0; BUFFER * 2];
    driver.render(&mut out, 2, buffer_end(0));
    assert!(out.chunks(2).all(|f| (f[0] - 0.75).abs() < 1e-6 && (f[1] - 0.3).abs() < 1e-6));
}

#[test]
fn output_is_speaker_safe() {
    let mut driver = constants([f32::NAN, 10.0], [0.0, 0.0]);
    let mut out = vec![0.0; BUFFER * 2];
    driver.render(&mut out, 2, buffer_end(0));
    assert!(out.chunks(2).all(|f| f == [0.0, 1.0]));
}

#[test]
fn mono_and_multichannel_devices() {
    let mut driver = constants([0.2, 0.4], [0.0, 0.0]);
    let mut mono = vec![0.0; BUFFER];
    driver.render(&mut mono, 1, buffer_end(0));
    assert!(mono.iter().all(|s| (s - 0.3).abs() < 1e-6));
    let mut quad = vec![9.0; BUFFER * 4];
    driver.render(&mut quad, 4, buffer_end(1));
    assert!(quad.chunks(4).all(|f| f == [0.2, 0.4, 0.0, 0.0]));
}

#[test]
fn a_panicking_block_is_switched_off_and_counted() {
    #[derive(Ports)]
    struct Faulty {
        #[output(initial = AudioBuf::new(CONFIG))]
        out: Out<AudioBuf>,
    }
    #[okami_block::block]
    impl Block for Faulty {
        fn process(&mut self, _: &Io) {
            panic!("bug in a block");
        }
    }
    #[derive(Ports)]
    struct Root {
        #[child(init = Faulty { out: Out::default() })]
        faulty: Child<Faulty>,
        #[child(init = Constant::new([0.5, 0.5]))]
        good: Child<Constant>,
        #[child(init = AudioOut::new(CONFIG))]
        output: Child<AudioOut>,
    }
    #[okami_block::block]
    impl Block for Root {
        fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
            l.connect(l[self.faulty].out, l[self.output].input)?;
            l.connect(l[self.good].out, l[self.output].input)
        }
    }
    let root = Root { faulty: Child::default(), good: Child::default(), output: Child::default() };
    let ws = Workstream::build_realtime(root).unwrap();
    let output = ws.get(ws.root::<Root>().unwrap().output).unwrap().input;
    let mut driver = AudioDriver::new(ws, output, CONFIG);
    let stats = driver.stats();
    let mut out = vec![0.0; BUFFER * 2];
    driver.render(&mut out, 2, buffer_end(0));
    assert_eq!(out[2 * (BUFFER - 1)], 0.5, "the rest keeps playing");
    let read = stats.read();
    assert_eq!((read.disabled_blocks, read.callbacks, read.frames), (1, 1, BUFFER as u32));
}

#[test]
fn the_audio_workstream_declares_a_heavy_thread_and_asks_to_loop() {
    let engine = std::sync::Arc::new(std::sync::Mutex::new(Engine::new()));
    let _audio = crate::BlockAudioEngine::in_engine(AudioConfig::new(RATE), engine.clone(), "audio");
    // The sound card's callback: the parallel pool leaves a core for it.
    assert_eq!(engine.lock().unwrap().heavy_threads(), 1);

    // `AudioOut` asks for another step: the driver keeps playing.
    let config = AudioConfig::new(RATE);
    let mut ws = Workstream::build_realtime(crate::patch::Audio::new(config, Default::default())).unwrap();
    let context = AudioContext { sample_rate: RATE as f32, frames: 64, start: Timestamp::ZERO, end: Timestamp::ZERO + frames(64) };
    ws.step_with(&context);
    assert!(ws.should_loop());
}
