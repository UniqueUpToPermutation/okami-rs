//! The `audio` module: a [`BlockAudioEngine`] in the shared block engine,
//! playing on a sound card. It has no nodes, so it plays silence, until
//! something creates them ([`AudioModule::audio`]).
//!
//! ```toml
//! [modules.audio]
//! device = "default"   # an output whose name contains this; "default"; or "none" (silent)
//! ```
//!
//! Its workstream (labelled with the module's name) is stepped by the
//! sound card's callback, not by a runtime thread: real-time audio runs
//! on the device's own thread.

use okami_audio::{AudioConfig, AudioStream, BlockAudioEngine, OutputDevice};
use serde::Deserialize;

use crate::{Configure, Context, Module, ModuleError};

/// `[modules.audio]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AudioSettings {
    pub device: String,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { device: "default".into() }
    }
}

pub struct AudioModule {
    settings: AudioSettings,
    audio: Option<BlockAudioEngine>,
    device: Option<OutputDevice>,
    stream: Option<AudioStream>,
}

impl AudioModule {
    pub fn new(settings: AudioSettings) -> Self {
        Self { settings, audio: None, device: None, stream: None }
    }

    /// The audio engine, once configured: create nodes and submit worlds
    /// through the [`AudioEngine`](okami_audio::AudioEngine) trait.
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
        let audio = BlockAudioEngine::in_engine(config, cx.shared_engine(), cx.name());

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
            audio.collect_garbage();
        }
    }

    fn stop(&mut self) {
        self.stream = None; // sound stops here
    }
}
