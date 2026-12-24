//! The `sim` engine module: registration and settings.

use okami_engine::{EngineConfig, ModuleConfig, Project, Registry, Runtime, Settings};

fn project(settings: &str) -> Project {
    let modules = vec![ModuleConfig {
        name: "sim".into(),
        kind: "sim".into(),
        settings: Settings::new(toml::from_str(settings).unwrap()),
    }];
    let config = EngineConfig { modules, vscode: None, update_rate: 100.0, workers: None };
    Project::in_memory(std::env::temp_dir(), "test", config)
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    okami_sim::register(&mut registry);
    registry
}

#[test]
fn registered_as_sim() {
    assert_eq!(registry().kinds().collect::<Vec<_>>(), ["sim"]);
}

#[test]
fn adds_the_sim_workstream() {
    let mut runtime = Runtime::start(project("worlds = 3\nclear_color = [1.0, 0.0, 0.0]"), &registry());
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    assert!(runtime.startup());
    assert_eq!(runtime.threads().collect::<Vec<_>>(), [okami_sim::WORKSTREAM]);
    // `worlds`, the setting's old name, still works.
    // Without a renderer it publishes `deltas` deltas, then waits; shutting
    // down wakes it.
    runtime.shut_down();
}

#[test]
fn fewer_than_two_deltas_is_an_error() {
    let runtime = Runtime::start(project("deltas = 1"), &registry());
    assert_eq!(runtime.failed().len(), 1);
    assert!(runtime.failed()[0].error.contains("at least 2"), "{:?}", runtime.failed());
}

#[test]
fn any_number_of_deltas_above_two_is_fine() {
    // The render inbox never drops a delta, so there's no upper bound.
    let mut runtime = Runtime::start(project("deltas = 1000"), &registry());
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    runtime.shut_down();
}

#[test]
fn unknown_settings_are_errors() {
    let runtime = Runtime::start(project("rate = 60"), &registry());
    assert_eq!(runtime.failed().len(), 1, "{:?}", runtime.failed());
}

#[derive(okami_block::Ports, Default)]
struct Nop;
#[okami_block::block]
impl okami_block::Block for Nop {}

#[test]
fn the_game_adds_its_blocks_when_the_sim_is_configured() {
    let called = std::rc::Rc::new(std::cell::Cell::new(false));
    let mut registry = Registry::new();
    let seen = called.clone();
    okami_sim::register_with_game(&mut registry, move |game| {
        assert_eq!(game.context().name(), "sim");
        game.add("nop", || Nop);
        seen.set(true);
        Ok(())
    });
    let mut runtime = Runtime::start(project("fixed_dt = 0.01"), &registry);
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    assert!(called.get());
    runtime.shut_down();
}

#[test]
fn a_default_scene_needs_content() {
    let runtime = Runtime::start(project("scene = \"scenes/main.scene.toml\""), &registry());
    assert_eq!(runtime.failed().len(), 1);
    assert!(runtime.failed()[0].error.contains("add content before the sim"), "{:?}", runtime.failed());
}
