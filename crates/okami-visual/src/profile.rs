//! **Render profiles** (docs/design/render-profiles.md): the settings a scene
//! may be drawn with other than the project's. The project names them, each
//! only what it changes; a scene names the one it wants ([`RenderProfile`]).

use std::{collections::BTreeMap, sync::Arc};

use okami_ecs::Component;

use crate::{AntialiasingSettings, ShadowSettings};

/// Which of the project's render profiles (`[profiles]` in `config/render.toml`) the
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
/// `config/engine.toml`, or a profile's.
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

/// What a profile can set: everything that can differ from scene to scene.
/// The rest of `config/render.toml` is the window's (`vsync`) or blocks made once
/// (`layers`, `passes`).
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct RenderOptions {
    pub shadows: ShadowSettings,
    pub terrain: TerrainSettings,
    pub antialiasing: AntialiasingSettings,
}

impl RenderOptions {
    /// These with what `profile` says over them, table by table.
    pub fn with(&self, profile: &toml::Table) -> Result<Self, String> {
        let mut table = toml::Table::try_from(self).map_err(|err| err.to_string())?;
        overlay(&mut table, profile);
        table.try_into().map_err(|err: toml::de::Error| err.message().to_owned())
    }
}

fn overlay(under: &mut toml::Table, over: &toml::Table) {
    for (key, value) in over {
        match (under.get_mut(key), value) {
            (Some(toml::Value::Table(under)), toml::Value::Table(over)) => overlay(under, over),
            _ => drop(under.insert(key.clone(), value.clone())),
        }
    }
}

/// The project's profiles by name, each whole: the project's options with
/// the profile's over them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Profiles(Arc<BTreeMap<String, RenderOptions>>);

impl Profiles {
    /// `profiles` as the file has them, over `project`'s options.
    pub fn new(project: &RenderOptions, profiles: &BTreeMap<String, toml::Table>) -> Result<Self, String> {
        let whole = |(name, profile): (&String, &toml::Table)| {
            let options = project.with(profile).map_err(|err| format!("`profiles.{name}`: {err}"))?;
            Ok((name.clone(), options))
        };
        profiles.iter().map(whole).collect::<Result<_, String>>().map(|all| Self(Arc::new(all)))
    }

    pub fn get(&self, name: &str) -> Option<&RenderOptions> {
        self.0.get(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &RenderOptions)> {
        self.0.iter().map(|(name, options)| (name.as_str(), options))
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Antialiasing, runtime::RenderSettings};

    fn read(text: &str) -> Result<RenderSettings, String> {
        toml::from_str(text).map_err(|err: toml::de::Error| err.message().to_owned())
    }

    #[test]
    fn a_profile_changes_only_what_it_says() {
        let settings = read(
            "[shadows]\ndistance = 60\ncascades = 2\n[terrain]\ndetail = 1.5\n[antialiasing]\nmode = \"fxaa\"\n\
             [profiles.outdoors.antialiasing]\nmode = \"msaa\"\nsamples = 8\n[profiles.outdoors.shadows]\ndistance = 700\n[profiles.plain]\n",
        )
        .unwrap();
        let live = settings.live();
        assert_eq!(live.profiles.names().collect::<Vec<_>>(), ["outdoors", "plain"]);
        assert_eq!(live.profiles.get("plain"), Some(&live.options));
        let outdoors = live.profiles.get("outdoors").unwrap();
        assert_eq!((outdoors.shadows.distance, outdoors.shadows.cascades, outdoors.terrain.detail), (700.0, 2, 1.5));
        assert_eq!(live.options.shadows.distance, 60.0);
        assert_eq!((live.options.antialiasing.mode, outdoors.antialiasing.mode), (Antialiasing::Fxaa, Antialiasing::Msaa));
        assert_eq!((live.options.antialiasing.samples, outdoors.antialiasing.samples), (4, 8));
    }

    #[test]
    fn a_profiles_mistakes_name_it() {
        let wrong = |text: &str, says: &str| {
            let err = read(text).unwrap_err();
            assert!(err.contains("`profiles.low") && err.contains(says), "{err}");
        };
        // The window's, not a scene's.
        wrong("[profiles.low]\nvsync = false\n", "unknown field `vsync`");
        wrong("[profiles.low.shadows]\ndistence = 3\n", "unknown field `distence`");
        wrong("[profiles.low.shadows]\ndistance = \"far\"\n", "invalid type");
        wrong("[profiles.low.shadows]\nlayers = [\"gun\"]\n", "no layer \"gun\"");
    }
}
