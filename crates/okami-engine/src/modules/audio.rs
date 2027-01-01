//! The `audio` module: a [`BlockAudioEngine`] in the shared block engine,
//! playing on a sound card: the project's **buses**, and what the game plays
//! on them: an `audio scene` workstream ([`okami_audio::scene`]) keeps a copy of the
//! scene's `Sound`s and listeners, and tells the sound card's what plays.
//!
//! ```toml
//! # config/audio.toml
//! device = "default"   # an output whose name contains this; "default"; or "none" (silent)
//!
//! [buses.effects]    # sounds name it: bus = "effects"
//! volume_db = -3.0
//! output = "master"                # another bus; not given: master
//! filters = [                      # in order
//!     { kind = "listener_3d" },    # or listener_2d: places each sound; only first
//!     { kind = "low_pass", cutoff = 8000.0, resonance = 0.2 },
//!     { kind = "delay", time = 0.25, feedback = 0.3, mix = 0.2 },
//!     { kind = "gain", db = 2.0 },
//! ]
//!
//! [buses.master]     # always there; what the speakers play
//! volume_db = -2.0
//! ```
//!
//! Its profiles (`config/profiles/audio/<name>.toml`, docs/design/profiles.md)
//! each change some of that, for scenes with an
//! [`AudioProfile`](okami_audio::scene::AudioProfile) naming it: the module goes over to
//! the profile's buses while sounds play on.
//!
//! Its workstream (labelled with the module's name) is stepped by the
//! sound card's callback, not by a runtime thread: real-time audio runs
//! on the device's own thread.

use std::collections::BTreeMap;

use okami_audio::{AudioConfig, AudioEngine, AudioError, AudioStream, AudioWorld, BlockAudioEngine, BusNodes, Buses, OutputDevice, bus_names, check_buses, scene};
use okami_block::{Delivery, MailReceiver};
use serde::Deserialize;

use crate::{AUDIO_CONFIG, Configure, Context, Module, ModuleError, Schedule, Settings, Stage, profile_file};

/// `config/audio.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AudioSettings {
    pub device: String,
    pub buses: Buses,
    /// Each profile's settings, whole (but for these).
    #[serde(skip)]
    pub profiles: BTreeMap<String, AudioSettings>,
}

impl AudioSettings {
    /// The project's, its profiles too, checked. An error names the file.
    pub fn read(settings: &Settings) -> Result<Self, String> {
        let checked = |file: String, settings: &Self| check_buses(&settings.buses).map_err(|err| format!("{file}: {err}"));
        let mut read: Self = settings.parse().map_err(|err| format!("{AUDIO_CONFIG}: {}", err.message()))?;
        checked(AUDIO_CONFIG.into(), &read)?;
        read.profiles = settings.parse_profiles("audio")?;
        for (name, profile) in &read.profiles {
            checked(profile_file("audio", name), profile)?;
        }
        Ok(read)
    }
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { device: "default".into(), buses: Buses::new(), profiles: BTreeMap::new() }
    }
}

pub struct AudioModule {
    settings: AudioSettings,
    audio: Option<BlockAudioEngine>,
    device: Option<OutputDevice>,
    stream: Option<AudioStream>,
    nodes: BusNodes,
    /// The profiles the scene asks for.
    asked: Option<MailReceiver<String>>,
    /// The buses to go over to, until the audio thread has taken them.
    next: Option<AudioWorld>,
}

impl AudioModule {
    pub fn new(settings: AudioSettings) -> Self {
        Self { settings, audio: None, device: None, stream: None, nodes: BusNodes::default(), asked: None, next: None }
    }

    /// The audio engine, once configured: create nodes and submit worlds
    /// through the [`AudioEngine`](okami_audio::AudioEngine) trait.
    pub fn audio(&mut self) -> Option<&mut BlockAudioEngine> {
        self.audio.as_mut()
    }

    /// Go over to the buses of profile `name` (empty: the project's own).
    fn change_to(&mut self, name: &str) {
        let Some(audio) = &mut self.audio else { return };
        let settings = self.settings.profiles.get(name).unwrap_or(&self.settings);
        if settings.device != self.settings.device {
            log::warn!("audio: profile \"{name}\" has another device: only heard if the project starts with it ([profiles] in config/engine.toml)");
        }
        match self.nodes.world(audio, &settings.buses) {
            Ok(world) => self.next = Some(world),
            Err(err) => log::error!("audio: profile \"{name}\": {err}"),
        }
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
        let world = self.nodes.world(&mut audio, &self.settings.buses)?;
        audio.submit(&world)?;
        let profiles = self.settings.profiles.iter().map(|(name, settings)| (name.clone(), bus_names(&settings.buses))).collect();
        let heard = scene::workstream_with_profiles(bus_names(&self.settings.buses), profiles)?;
        let id = cx.add_workstream(scene::WORKSTREAM, heard, Schedule::Turn(Stage::Draw))?;
        cx.engine().set_icon(id, "unmute")?;
        self.asked = Some(cx.engine().listen_tag(scene::PROFILE, Delivery::Latest)?);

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
        if let Some(name) = self.asked.as_ref().and_then(MailReceiver::try_recv) {
            self.change_to(&name);
        }
        let Some(audio) = &mut self.audio else { return };
        if let Some(world) = self.next.take() {
            match audio.submit(&world) {
                Ok(()) => {}
                // The change before isn't taken yet: at the next update.
                Err(AudioError::Busy) => self.next = Some(world),
                Err(err) => log::error!("audio: {err}"),
            }
        }
        audio.collect_garbage();
    }

    fn stop(&mut self) {
        self.stream = None; // sound stops here
    }
}
