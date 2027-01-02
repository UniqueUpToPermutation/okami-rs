//! okami's ready-made characters. The **first person character** (docs/design/first-person.md): run,
//! crouch, jump and look around, with the mouse captured. A game gets
//! it by registering this crate and placing its prefab,
//! `engine:prefabs/first_person.prefab.toml`.
//!
//! ```ignore
//! okami_sim::register_with_game(&mut registry, |game| {
//!     okami_character::game(game)?;
//!     // ... the game's own blocks
//!     Ok(())
//! });
//! okami_character::controllers(&mut registry);
//! ```
//!
//! ```text
//!  ui:   window ─ keys, mouse ─▶ FirstPersonController ── signals ──┐
//!           ▲ captured                                              ▼
//!  sim:  CaptureCursor     FirstPersonWalk ─ BodyCommands ─▶ MoveKinematicBodies
//!                            │ Collider (crouching)                 │ how far it went
//!                            └─ this step's look ─▶ FirstPersonLook ◀┘
//!                                                    │ the eyes' and body's Transform
//!                          OwnView: the camera on this program's own player
//! ```
//!
//! The **third person character** (docs/design/third-person.md §3) comes with the
//! same two calls: `engine:prefabs/third_person.prefab.toml`, [`ThirdPerson`], its
//! model under it ([`ThirdPersonBody`]) posed by an animation tree.
//!
//! How each moves is on its [`FirstPerson`] or [`ThirdPerson`], edited in Properties; how it's
//! going, in components too ([`FirstPersonState`],
//! [`ThirdPersonState`]), so a step gone back to and
//! stepped again goes the same.

mod components;
mod controller;
mod motion;
mod own;
mod third;
mod walk;

pub use components::{FirstPerson, FirstPersonBody, FirstPersonEyes, FirstPersonState, StairStep};
pub use controller::{FirstPersonController, FirstPersonSignal};
pub use okami_visual::okami_asset::import::engine::FIRST_PERSON as PREFAB;
pub use okami_visual::okami_asset::import::engine::THIRD_PERSON as THIRD_PERSON_PREFAB;
pub use own::{CaptureCursor, OwnView, ThirdPersonView};
pub use third::{
    CameraRig, ThirdPerson, ThirdPersonBody, ThirdPersonCamera, ThirdPersonController, ThirdPersonLook, ThirdPersonSignal, ThirdPersonState, ThirdPersonWalk,
};
pub use walk::{FirstPersonLook, FirstPersonWalk};

use okami_engine::{ModuleError, Registry};
use okami_sim::Game;

/// What the sim runs for the characters: their components, signals and blocks.
/// For a game to call among its own.
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    register_components().map_err(|err| -> ModuleError { err.to_string().into() })?;
    game.signals::<FirstPersonSignal>();
    game.signals::<ThirdPersonSignal>();
    game.add("first person walk", FirstPersonWalk::default);
    game.add("first person look", FirstPersonLook::default);
    game.add("first person view", OwnView::default);
    game.add("third person walk", ThirdPersonWalk::default);
    game.add("third person look", ThirdPersonLook::default);
    game.add("third person view", ThirdPersonView::default);
    game.add("character cursor", CaptureCursor::default);
    Ok(())
}

/// Their controllers, for the program to run beside the window.
pub fn controllers(registry: &mut Registry) {
    registry.controller("first person", FirstPersonController::default);
    registry.controller("third person", ThirdPersonController::default);
}

fn register_components() -> Result<(), okami_ecs::ComponentError> {
    // (A lock another thread panicked with is still good: only names in it.)
    let mut registry = okami_ecs::ComponentRegistry::global().write().unwrap_or_else(|p| p.into_inner());
    registry.add_with_defaults::<FirstPerson>("FirstPerson")?;
    registry.add_with_defaults::<FirstPersonEyes>("FirstPersonEyes")?;
    registry.add_with_defaults::<FirstPersonBody>("FirstPersonBody")?;
    registry.add_state::<FirstPersonState>("FirstPersonState")?;
    registry.add_state::<StairStep>("StairStep")?;
    registry.add_with_defaults::<ThirdPerson>("ThirdPerson")?;
    registry.add_with_defaults::<ThirdPersonCamera>("ThirdPersonCamera")?;
    registry.add_with_defaults::<ThirdPersonBody>("ThirdPersonBody")?;
    registry.add_state::<ThirdPersonState>("ThirdPersonState")?;
    registry.add_state::<CameraRig>("CameraRig")?;
    registry.set_icons(&[
        ("FirstPerson", "game"),
        ("FirstPersonEyes", "eye"),
        ("FirstPersonBody", "account"),
        ("ThirdPerson", "person-add"),
        ("ThirdPersonCamera", "screen-normal"),
        ("ThirdPersonBody", "organization"),
    ])
}
