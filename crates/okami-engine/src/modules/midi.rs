//! The `midi` module: every MIDI input, as the `midi` workstream on a
//! thread of its own (okami-io's [`MidiDevices`]). Its events go to
//! whatever provides [`MIDI_IN`] (the `audio` module's synth), straight
//! from each input's callback; the workstream itself only opens inputs
//! and hot-plugs them.
//!
//! ```toml
//! [modules.midi]
//! only = ""   # only MIDI inputs whose names contain this ("": all)
//! ```
//!
//! In the browser there are no MIDI inputs (docs/design/web.md): the module
//! adds nothing and says so in the log, so a project's config needn't change.
//!
//! [`MIDI_IN`]: okami_io::MIDI_IN

use serde::Deserialize;

use crate::{Configure, Module, ModuleError};

/// `[modules.midi]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MidiSettings {
    pub only: String,
}

pub struct MidiModule {
    #[cfg_attr(target_arch = "wasm32", expect(dead_code, reason = "no inputs to choose from"))]
    settings: MidiSettings,
}

impl MidiModule {
    pub fn new(settings: MidiSettings) -> Self {
        Self { settings }
    }
}

impl Module for MidiModule {
    #[cfg(target_arch = "wasm32")]
    fn configure(&mut self, _: &mut Configure<'_>) -> Result<(), ModuleError> {
        log::info!("midi: no MIDI inputs in the browser");
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        use crate::Schedule;
        use okami_block::Workstream;
        use okami_io::devices::MidiDevices;

        let devices = MidiDevices::new(cx.clock()).only(&self.settings.only);
        let id = cx.add_workstream(cx.name(), Workstream::build(devices)?, Schedule::Thread)?;
        cx.engine().set_icon(id, "piano")?;
        Ok(())
    }
}
