//! The `sim` engine module: registration and settings.

use okami_engine::{EngineConfig, ModuleConfig, Project, Registry, Runtime, Settings};

fn project(settings: &str) -> Project {
    let modules = vec![ModuleConfig {
        name: "sim".into(),
        kind: "sim".into(),
        settings: Settings::new(toml::from_str(settings).unwrap()),
    }];
    let config = EngineConfig { modules, vscode: None, update_rate: 100.0, workers: None, threads: true, profiles: Default::default() };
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
fn no_deltas_is_an_error() {
    let runtime = Runtime::start(project("deltas = 0"), &registry());
    assert_eq!(runtime.failed().len(), 1);
    assert!(runtime.failed()[0].error.contains("at least 1"), "{:?}", runtime.failed());
}

#[test]
fn any_number_of_deltas_is_fine() {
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

/// Counts the steps its Parallel phase takes.
#[derive(okami_block::Ports)]
struct Counts {
    steps: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
#[okami_block::block]
impl okami_block::Block for Counts {
    fn process(&mut self, _io: &okami_block::Io) {
        self.steps.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[test]
fn without_threads_and_a_renderer_the_world_stands_still_instead_of_hanging() {
    let steps = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut registry = Registry::new();
    let count = steps.clone();
    okami_sim::register_with_game(&mut registry, move |game| {
        let count = count.clone();
        game.add("counts", move || Counts { steps: count.clone() });
        Ok(())
    });
    let with_threads = project("deltas = 3");
    let config = EngineConfig { threads: false, ..with_threads.engine().clone() };
    let mut runtime = Runtime::start(Project::in_memory(std::env::temp_dir(), "test", config), &registry);
    assert!(runtime.startup());
    assert_eq!(runtime.turns().collect::<Vec<_>>(), [okami_sim::WORKSTREAM]);
    for _ in 0..10 {
        runtime.round();
    }
    // Its three deltas are sent, and none comes back.
    assert_eq!(steps.load(std::sync::atomic::Ordering::Relaxed), 3);
    assert_eq!(runtime.round_failures().count(), 0);
    assert!(!runtime.finished());
}
