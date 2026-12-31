//! The `audio` module: a [`BlockAudioEngine`] in the shared block engine,
//! playing on a sound card: the project's **buses**, and what the game plays
//! on them (mailed to [`SOUNDS`](okami_audio::SOUNDS): okami-sim's `Sound`s).
//!
//! ```toml
//! [modules.audio]
//! device = "default"   # an output whose name contains this; "default"; or "none" (silent)
//!
//! [modules.audio.buses.effects]    # sounds name it: bus = "effects"
//! volume_db = -3.0
//! output = "master"                # another bus; not given: master
//! filters = [                      # in order
//!     { kind = "listener_3d" },    # or listener_2d: places each sound; only first
//!     { kind = "low_pass", cutoff = 8000.0, resonance = 0.2 },
//!     { kind = "delay", time = 0.25, feedback = 0.3, mix = 0.2 },
//!     { kind = "gain", db = 2.0 },
//! ]
//!
//! [modules.audio.buses.master]     # always there; what the speakers play
//! volume_db = -2.0
//! ```
//!
//! Its workstream (labelled with the module's name) is stepped by the
//! sound card's callback, not by a runtime thread: real-time audio runs
//! on the device's own thread.

use okami_audio::{AudioConfig, AudioEngine, AudioStream, BUSES, BlockAudioEngine, Buses, OutputDevice, build_buses, bus_names};
use serde::Deserialize;

use crate::{Configure, Context, Module, ModuleError};

/// `[modules.audio]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AudioSettings {
    pub device: String,
    pub buses: Buses,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { device: "default".into(), buses: Buses::new() }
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
        let mut audio = BlockAudioEngine::in_engine(config, cx.shared_engine(), cx.name());
        let world = build_buses(&mut audio, &self.settings.buses)?;
        audio.submit(&world)?;

        self.audio = Some(audio);
        self.device = device;
        Ok(())
    }

    fn start(&mut self, cx: &mut Context<'_>) -> Result<(), ModuleError> {
        let audio = self.audio.as_mut().ok_or("not configured")?;
        // Whoever plays sounds hears which buses there are. (Nobody does: fine.)
        if let Ok(names) = cx.engine().sender_tag(BUSES) {
            names.send(bus_names(&self.settings.buses).into());
        }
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
