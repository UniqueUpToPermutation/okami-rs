//! The project's binary. `cargo run -p app` (from anywhere in the project)
//! starts the engine with the modules listed in `config/engine.toml`.
//! Started by VS Code's scene editor (`OKAMI_EDITOR` set), it is the editor's
//! helper instead: the scene being edited, drawn with this project's
//! components and content (okami-editor).
//!
//! The registry is what config can ask for: okami's built-in modules (the
//! engine's `audio`, okami-ui's `winit` window, okami-content's `content`,
//! okami-visual's `render`, okami-sim's `sim`) plus this project's own. Add
//! a module crate to the workspace (`crates/`), depend on it here, and
//! register it.

fn main() -> std::process::ExitCode {
    let mut registry = okami_engine::Registry::builtin();
    okami_ui::register(&mut registry);
    okami_content::register(&mut registry);
    okami_visual::register(&mut registry);
    // What the sim runs: okami's first person character, for scenes that place
    // it, and your game's own blocks and components.
    okami_sim::register_with_game(&mut registry, |game| {
        okami_character::game(game)?;
        Ok(())
    });
    okami_character::controllers(&mut registry);
    okami_editor::main(registry)
}
