//! Sounds (`SoundClip`): what a `Sound` component plays (okami-sim).

use std::sync::Arc;

use okami_block::Tag;
use okami_core::SoundSamples;

use crate::{Asset, ContentPort, LoadRequest, Loaded, Registry, Release, Resource};

/// A sound, whole in memory. The front end is all there is (its data is
/// `()`): no backend keeps a copy, the audio thread reads these samples.
#[derive(Clone, Debug)]
pub struct SoundClip {
    pub samples: Arc<SoundSamples>,
}

impl SoundClip {
    /// `samples`, made in code, as the sound at `path`; announced through
    /// `port`. If `path` is live, that sound is returned.
    pub fn insert(registry: &Registry, port: &ContentPort<SoundClip>, path: &str, samples: SoundSamples) -> Resource<SoundClip> {
        registry.get(path).unwrap_or_else(|| registry.insert(port, path, SoundClip { samples: Arc::new(samples) }, ()))
    }
}

impl Asset for SoundClip {
    type Data = ();
    const KIND: &'static str = "sound";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::sound::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::sound::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::sound::release");
}
