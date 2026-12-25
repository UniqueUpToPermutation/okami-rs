//! The `audio` module: a [`BlockAudioEngine`] in the shared block engine,
//! playing on a sound card. Its MIDI comes from the `midi` module: the
//! patch's MIDI source provides `okami_io::MIDI_IN`, so the `midi`
//! workstream is linked to it by tag.
//!
//! ```toml
//! [modules.audio]
//! device = "default"   # an output whose name contains this; "default"; or "none" (silent)
//! patch = "synth"      # "synth": MIDI → test synth → gain → speakers; "empty": nothing
//! gain_db = -6.0      # output level of the "synth" patch, in dB
//! ```
//!
//! Its workstream (labelled with the module's name) is stepped by the
//! sound card's callback, not by a runtime thread: real-time audio runs
//! on the device's own thread.

use okami_audio::{AudioConfig, AudioEngine, AudioStream, AudioWorld, BlockAudioEngine, NodeDesc, NodeId, OutputDevice};
use serde::Deserialize;

use crate::{Configure, Context, Module, ModuleError};

/// `[modules.audio]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AudioSettings {
    pub device: String,
    pub patch: Patch,
    pub gain_db: f32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { device: "default".into(), patch: Patch::Synth, gain_db: -6.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Patch {
    /// MIDI in (any input) → test synth → gain → speakers.
    Synth,
    /// No nodes: for projects that build their own.
    Empty,
}

pub struct AudioModule {
    settings: AudioSettings,
    audio: Option<BlockAudioEngine>,
    device: Option<OutputDevice>,
    stream: Option<AudioStream>,
    world: AudioWorld,
}

impl AudioModule {
    pub fn new(settings: AudioSettings) -> Self {
        Self {
            settings,
            audio: None,
            device: None,
            stream: None,
            world: AudioWorld::new(),
        }
    }

    /// The audio engine, once configured: create nodes and submit worlds
    /// through the [`AudioEngine`] trait.
    pub fn audio(&mut self) -> Option<&mut BlockAudioEngine> {
        self.audio.as_mut()
    }
}

impl Module for AudioModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let device = match self.settings.device.as_str() {
            "none" => None,
            "default" | "" => Some(OutputDevice::open_default()),
            pattern => Some(OutputDevice::open(pattern)),
        };
        // No device is not fatal: the engine still builds (and shows up when
        // inspecting), silently.
        let device = match device.transpose() {
            Ok(device) => device,
            Err(err) => {
                log::error!("audio: no output device ({err}); running silently");
                None
            }
        };
        let config = device.as_ref().map_or(AudioConfig::new(48_000), OutputDevice::audio_config);
        let mut audio = BlockAudioEngine::in_engine(config, cx.shared_engine(), cx.name());

        if self.settings.patch == Patch::Synth {
            let midi = audio.create_node(&NodeDesc::MidiIn { port: None, channel: None })?;
            let synth = audio.create_node(&NodeDesc::TestSynth)?;
            let gain = audio.create_node(&NodeDesc::Gain)?;
            self.world.connect(midi, synth);
            self.world.connect(synth, gain);
            self.world.connect(gain, NodeId::SPEAKERS);
            let level = audio.param::<f32>(gain, "db")?;
            self.world.set_param(gain, level, self.settings.gain_db);
            audio.submit(&self.world)?;
        }
        self.audio = Some(audio);
        self.device = device;
        Ok(())
    }

    fn start(&mut self, cx: &mut Context<'_>) -> Result<(), ModuleError> {
        let audio = self.audio.as_mut().ok_or("not configured")?;
        if let Some(device) = self.device.take() {
            let stream = audio.start(device, cx.clock())?;
            log::info!("audio: playing on {} at {} Hz", stream.name(), stream.sample_rate());
            self.stream = Some(stream);
        }
        Ok(())
    }

    fn update(&mut self, _cx: &mut Context<'_>) {
        if let Some(audio) = &mut self.audio {
            // Re-submit: applies anything still pending (e.g. Busy earlier).
            let _ = audio.submit(&self.world);
        }
    }

    fn stop(&mut self) {
        self.stream = None; // sound stops here
    }
}
