//! The audio blocks. Each is an `okami_block::Block` that reads its step's
//! timing from `io.context::<AudioContext>()`.
//!
//! - [`LowPass`], [`Delay`], [`Gain`]: audio → audio, with knobs.
//! - [`ReceiveSounds`], [`BusSounds`]: what the game plays, bus by bus.
//! - [`AudioOut`]: where the device listens.

mod effects;
mod sounds;

pub use effects::{Delay, Gain, LowPass};
pub use sounds::{BusSounds, ReceiveSounds};

use okami_block::{Block, In, Out, Ports, SHOULD_LOOP};

use crate::{AudioBuf, AudioConfig};

/// The speakers: what the sound card plays. Everything wired to its `in`
/// input is summed (stereo), and after each step the driver copies that
/// sum to the device, made safe for speakers on the way (a broken value
/// becomes silence, anything louder than full scale is clipped). It does
/// no processing of its own.
///
/// Its `should_loop` is always `true`, so the audio keeps playing until
/// the engine stops it. The driver stops stepping, and plays silence, once
/// no block of the workstream asks for another step.
///
/// (For code: expose it from the root and hand its input to the
/// [`AudioDriver`](crate::AudioDriver).)
#[derive(Ports)]
pub struct AudioOut {
    config: AudioConfig,
    #[input(name = "in", default = AudioBuf::new(self.config), merge = Sum)]
    pub input: In<AudioBuf>,
    /// Asks for another step (always): the audio plays until the engine
    /// stops it. The driver stops stepping, and outputs silence, once no
    /// block of the workstream asks any more.
    #[output(initial = true, provides = SHOULD_LOOP)]
    pub should_loop: Out<bool>,
}

impl AudioOut {
    pub fn new(config: AudioConfig) -> Self {
        Self { config, input: In::default(), should_loop: Out::default() }
    }
}

#[okami_block::block]
impl Block for AudioOut {}

/// Glides towards a target instead of jumping. A parameter that jumps from
/// one step to the next makes an audible click ("zipper noise").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Smoothed {
    value: f32,
    coef: f32,
}

impl Smoothed {
    /// Starts at `value`; covers ~63% of a change every `seconds`.
    pub fn new(value: f32, seconds: f32, sample_rate: f32) -> Self {
        Self { value, coef: (-1.0 / (seconds * sample_rate).max(1.0)).exp() }
    }

    /// Where it is now.
    pub fn value(&self) -> f32 {
        self.value
    }

    /// Advance one sample towards `target`.
    pub fn next(&mut self, target: f32) -> f32 {
        self.value = target + (self.value - target) * self.coef;
        self.value
    }
}
