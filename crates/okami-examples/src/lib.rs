//! okami's example scenes as **engine projects** (render-blocks.md V3,
//! scenes.md step 5): each is a folder in `projects/` (`okami.toml`,
//! `config/engine.toml`, `content/` with its scene, graph materials,
//! functions, meshes and textures) and a module here with its **game blocks**, the
//! code that moves it.
//!
//! ```text
//! cargo run -p okami-examples -- static_mesh    the window
//! cargo test -p okami-examples                  golden images
//! ```
//!
//! An example runs the real engine ([`run`]): winit, content, render and
//! sim modules, the game's blocks in the sim. The golden tests run the same
//! content and sim modules with an offscreen renderer, stepped by hand on
//! one thread at a fixed step ([`headless`]).

use std::{path::PathBuf, process::ExitCode};

use okami_engine::ModuleError;
use okami_sim::Game;
use glam::Vec4;

pub mod headless;
pub mod chess;
pub mod csg;
pub mod cutscene;
pub mod doorway;
pub mod fence;
pub mod first_person;
pub mod garden;
pub mod lights;
pub mod locomotion;
pub mod mannequin;
pub mod notes;
pub mod post;
pub mod signals;
pub mod sky;
pub mod sounds;
pub mod sprites;
pub mod static_mesh;
pub mod tentacles;
pub mod terrain;
pub mod text;
pub mod third_person;
pub mod wood;

/// What a scene's module gives the sim: its game blocks (and the
/// components its scene file uses).
pub type GameFn = fn(&mut Game<'_>) -> Result<(), ModuleError>;

/// An example: a project in `projects/` and the game it runs.
pub struct Example {
    /// Its folder's name, and what it's run by.
    pub name: &'static str,
    /// What it shows, in a line.
    pub about: &'static str,
    pub game: GameFn,
}

/// Every example. They share one program (`src/main.rs`), which takes the
/// name: a program each would link the whole engine, and its debug info,
/// once per example.
pub const EXAMPLES: &[Example] = &[
    Example { name: "chess", about: "A chess set imported from glTF, under a low sun", game: chess::game },
    Example { name: "csg", about: "A room made of boxes and a wedge: walls, a doorway, a window, a ramp", game: csg::game },
    Example { name: "cutscene", about: "Walking into a trigger starts a cutscene: a camera flown by an animation as a gate opens", game: cutscene::game },
    Example { name: "doorway", about: "A cutscene with a character: it walks to a door, opens it and goes through, then it's yours", game: doorway::game },
    Example { name: "fence", about: "A fence made of points and edges, and a gate with beams along its edges", game: fence::game },
    Example { name: "first_person", about: "The first person character: stairs, a ramp, crates, a low passage", game: first_person::game },
    Example { name: "garden", about: "A garden made from points and lines: a path, lamps, a fence and trees, by a generator", game: garden::game },
    Example { name: "lights", about: "A sun and three coloured lamps over ridged shapes", game: lights::game },
    Example { name: "locomotion", about: "A character on an animation tree: walking, running, strafing, backing up, turning, a jump", game: locomotion::game },
    Example { name: "mannequin", about: "A character from glTF, idle, walking, jogging, sprinting and strafing", game: mannequin::game },
    Example { name: "notes", about: "A twelve-key keyboard playing a melody", game: notes::game },
    Example { name: "post", about: "Lanterns down a street: fog, glow and a vignette from a prefab under the camera", game: post::game },
    Example { name: "signals", about: "A conductor's beat running along a row of cubes, all behaviours", game: signals::game },
    Example { name: "sky", about: "A procedural sky, its sun circling, over a ring of cubes", game: sky::game },
    Example { name: "sounds", about: "A music box circling the camera, heard where it is, over a chord", game: sounds::game },
    Example { name: "sprites", about: "Sprites: trees standing in a ring, glowing orbs, a spinning decal", game: sprites::game },
    Example { name: "static_mesh", about: "A ring of textured cubes around a breathing sphere", game: static_mesh::game },
    Example { name: "tentacles", about: "Skinned tentacles swaying under a dusk sky", game: tentacles::game },
    Example { name: "terrain", about: "Hills from a heightmap, drawn in patches finer near the camera", game: terrain::game },
    Example { name: "text", about: "MSDF text under a violet sky", game: text::game },
    Example { name: "third_person", about: "The third person character: run, walk, strafe and jump round a course, the camera behind it", game: third_person::game },
    Example { name: "wood", about: "A wood of trees and cabins, far away the flat cards the content build drew of them", game: wood::game },
];

/// The folder of the project named `name` (`projects/<name>`).
pub fn project_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("projects").join(name)
}

/// Run the project `name` in a window, with `game`'s blocks in its sim,
/// until the window closes; or, started by VS Code's scene editor
/// (`OKAMI_EDITOR`), as its helper (okami-editor).
pub fn run(name: &str, game: GameFn) -> ExitCode {
    let mut registry = okami_engine::Registry::builtin();
    okami_ui::register(&mut registry);
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, game);
    // (Heard only where there's such a character.)
    first_person::controllers(&mut registry);
    okami_editor::run_project(&project_dir(name), registry)
}

/// A thing's place in a ring of them (`0..` the ring's size, which the
/// game knows): what a game block moves it by.
///
/// In a scene file: `[entity.Orbit] index = 3`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Orbit {
    pub index: u32,
}

impl okami_ecs::Component for Orbit {}

/// Fully saturated colour from a hue in 0..1 (wraps).
pub fn hue(h: f32) -> Vec4 {
    let h = h.rem_euclid(1.0) * 6.0;
    let channel = |offset: f32| (((h + offset) % 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
    Vec4::new(channel(0.0), channel(4.0), channel(2.0), 1.0)
}

/// The resource at `path` of kind `T`, through content (which must come
/// before the sim): for a game's blocks to hold what they change (a
/// material's parameters).
pub fn load<T: okami_visual::okami_asset::Asset>(
    game: &Game<'_>,
    path: &str,
) -> Result<okami_visual::okami_asset::Resource<T>, ModuleError> {
    let port = okami_visual::okami_asset::ContentPort::<T>::from_engine(&game.context().engine())
        .map_err(|err| -> ModuleError { format!("{path}: nothing loads a {} ({err})", T::KIND).into() })?;
    Ok(okami_visual::okami_asset::registry().load(&port, path))
}

/// Register `T` as a component scene files can hold, named `name`, with
/// `icon` (one of VS Code's, by name) beside it in the scene editor.
pub fn register_component<T>(name: &str, icon: &str) -> Result<(), ModuleError>
where
    T: okami_ecs::Component + Clone + serde::de::DeserializeOwned + serde::Serialize,
{
    let mut registry = okami_ecs::ComponentRegistry::global().write().unwrap_or_else(|p| p.into_inner());
    registry.add::<T>(name).and_then(|()| registry.set_icon(name, icon)).map_err(|err| -> ModuleError { err.to_string().into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project missing from [`EXAMPLES`] couldn't be run, nor opened in
    /// the scene editor.
    #[test]
    fn every_project_is_an_example() {
        let projects = project_dir("");
        let mut folders: Vec<String> = std::fs::read_dir(projects)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.join("okami.toml").is_file())
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        folders.sort();
        let names: Vec<&str> = EXAMPLES.iter().map(|e| e.name).collect();
        assert_eq!(names, folders, "EXAMPLES, sorted by name, and the folders in projects/");
    }
}
