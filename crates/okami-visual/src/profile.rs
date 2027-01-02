//! **Render profiles** (docs/design/profiles.md): the settings a scene
//! may be drawn with other than the project's. The project names them, each
//! only what it changes; a scene names the one it wants ([`RenderProfile`]).

use std::{collections::BTreeMap, sync::Arc};

use okami_ecs::Component;

use crate::{AntialiasingSettings, MeshSettings, OcclusionSettings, ShadowSettings};

/// Which of the project's render profiles (`config/profiles/render/<name>.toml`) the
/// scene is drawn with: shadows that reach further outdoors, finer ground, or
/// less of both on a slow machine.
///
/// On any entity of the scene (its first one counts); without one, or with an
/// empty name, the scene is drawn with the project's own settings. It can
/// change while the game runs. A profile the project hasn't got is as none
/// (the log says so).
///
/// In a scene file: `[entity.RenderProfile]` with `name = "outdoors"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RenderProfile {
    /// Empty: the project's settings as they are.
    pub name: String,
}

impl RenderProfile {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl Component for RenderProfile {}

/// How every terrain is drawn: `[terrain]` in the project's
/// `config/render.toml`, or a profile's.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct TerrainSettings {
    /// Times each [`Terrain`](crate::terrain::Terrain)'s own `detail`: at 2,
    /// fine ground reaches twice as far, for about four times the patches. The
    /// two together are never less than 1.
    pub detail: f32,
}

impl Default for TerrainSettings {
    fn default() -> Self {
        Self { detail: 1.0 }
    }
}

/// What a scene gets of the profile it asks for: everything that can differ from
/// scene to scene. The rest of `config/render.toml` is the window's (`vsync`) or blocks made once
/// (`layers`, `passes`).
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct RenderOptions {
    pub shadows: ShadowSettings,
    pub terrain: TerrainSettings,
    pub meshes: MeshSettings,
    pub antialiasing: AntialiasingSettings,
    pub occlusion: OcclusionSettings,
}

/// The project's profiles by name, each whole: the project's options with
/// what the profile changes over them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Profiles(Arc<BTreeMap<String, Profile>>);

#[derive(Debug, Clone, PartialEq)]
struct Profile {
    options: RenderOptions,
    /// It changes more, which the renderer is started with (`vsync`, its passes).
    more: bool,
}

impl Profiles {
    /// By name: what scenes asking for each are drawn with, and whether
    /// it changes more than that, which only counts if the project starts with it.
    pub fn new(profiles: impl IntoIterator<Item = (String, RenderOptions, bool)>) -> Self {
        Self(Arc::new(profiles.into_iter().map(|(name, options, more)| (name, Profile { options, more })).collect()))
    }

    pub fn get(&self, name: &str) -> Option<&RenderOptions> {
        self.0.get(name).map(|profile| &profile.options)
    }

    /// Whether profile `name` changes something a scene asking for it doesn't get.
    pub(crate) fn has_more(&self, name: &str) -> bool {
        self.0.get(name).is_some_and(|profile| profile.more)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use okami_engine::{ConfigFiles, Settings};

    use crate::{Antialiasing, runtime::RenderSettings};

    /// `low`'s text over the project's.
    fn read(project: &str, low: &str) -> Result<RenderSettings, String> {
        let settings = ConfigFiles { settings: project.parse().unwrap(), profiles: [("low".to_owned(), low.parse().unwrap())].into(), start: None };
        RenderSettings::read(&settings.read().unwrap())
    }

    #[test]
    fn a_profile_changes_only_what_it_says() {
        let project = "[shadows]\ndistance = 60\ncascades = 2\n[terrain]\ndetail = 1.5\n[antialiasing]\nmode = \"fxaa\"\n";
        let live = read(project, "[shadows]\ndistance = 700\n[antialiasing]\nmode = \"msaa\"\nsamples = 8\n").unwrap().live();
        assert_eq!(live.profiles.names().collect::<Vec<_>>(), ["low"]);
        let low = live.profiles.get("low").unwrap();
        assert_eq!((low.shadows.distance, low.shadows.cascades, low.terrain.detail), (700.0, 2, 1.5));
        assert_eq!(live.options.shadows.distance, 60.0);
        assert_eq!((live.options.antialiasing.mode, low.antialiasing.mode), (Antialiasing::Fxaa, Antialiasing::Msaa));
        assert_eq!((live.options.antialiasing.samples, low.antialiasing.samples), (4, 8));
        assert!(!live.profiles.has_more("low"));
        assert_eq!(read(project, "").unwrap().profiles.get("low"), Some(&live.options));
        // What the renderer is started with isn't a scene's to change: known, to be said.
        let started = read(project, "vsync = false\n").unwrap();
        assert!(started.vsync && started.profiles.has_more("low"));
    }

    #[test]
    fn a_profiles_mistakes_name_its_file() {
        let wrong = |text: &str, says: &str| {
            let err = read("", text).unwrap_err();
            assert!(err.starts_with("config/profiles/render/low.toml: ") && err.contains(says), "{err}");
        };
        wrong("vsink = false\n", "unknown field `vsink`");
        wrong("[shadows]\ndistence = 3\n", "unknown field `distence`");
        wrong("[shadows]\ndistance = \"far\"\n", "invalid type");
        wrong("[shadows]\nlayers = [\"gun\"]\n", "no layer \"gun\"");
        // In the file, as they were once: where they go now.
        let old = "[profiles.low.shadows]\ndistance = 3\n".parse().unwrap();
        let err = RenderSettings::read(&Settings::new(old)).unwrap_err();
        assert!(err.contains("config/profiles/render/<name>.toml"), "{err}");
    }
}
