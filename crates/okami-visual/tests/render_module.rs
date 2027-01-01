//! The `render` engine module, without a real window: its startup block
//! needs one, so without it startup fails and the engine never runs.
//! (Drawing into a window is checked by running a project; see
//! docs/agents/okami-visual.md.)

use okami_block::{Block, Engine, Inbox, Io, Out, Ports, Workstream};
use okami_ecs::{Ecs, World, WorldTransform};
use okami_engine::{
    Configure, EngineConfig, Module, ModuleConfig, ModuleError, Project, Registry, Runtime, Settings,
    window::{WINDOW, WindowPort},
};
use okami_visual::{
    RenderDelta, RenderSceneGlobals, Transform,
    okami_asset::{
        ContentPort, Material, Mesh, Registry as AssetRegistry, Shader, ShaderData, ShaderKind, mesh::MeshData,
    },
    glam::{Vec3, Vec4},
    static_mesh::MeshDraw,
};

/// A window module whose window couldn't be opened: its startup block
/// provides `WINDOW` but leaves it `None` (without failing itself).
struct NoWindow;

#[derive(Ports, Default)]
struct EmptyWindow {
    #[output(provides = WINDOW)]
    window: Out<WindowPort>,
}

#[okami_block::block]
impl Block for EmptyWindow {
    fn process(&mut self, _io: &Io) {}
}

impl Module for NoWindow {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        cx.add_startup(EmptyWindow::default());
        Ok(())
    }
}

fn project(modules: &[(&str, &str)]) -> Project {
    let modules = modules
        .iter()
        .map(|(name, settings)| ModuleConfig {
            name: (*name).into(),
            kind: (*name).into(),
            settings: Settings::new(toml::from_str(settings).unwrap()),
        })
        .collect();
    let config = EngineConfig { modules, vscode: None, update_rate: 100.0, workers: None, threads: true, profiles: Default::default() };
    Project::in_memory(std::env::temp_dir(), "test", config)
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    okami_visual::register(&mut registry);
    registry.add("window", |_| Ok(Box::new(NoWindow)));
    registry
}

#[test]
fn registered_as_render() {
    let mut registry = Registry::new();
    okami_visual::register(&mut registry);
    assert_eq!(registry.kinds().collect::<Vec<_>>(), ["render"]);
}

fn assert_no_window(runtime: &mut Runtime) {
    assert!(runtime.failed().is_empty(), "{:?}", runtime.failed());
    assert!(!runtime.startup(), "startup should fail without a window");
    assert_eq!(runtime.failed().len(), 1, "{:?}", runtime.failed());
    assert_eq!(runtime.failed()[0].module, "render");
    assert!(runtime.failed()[0].error.contains("no window to draw into"), "{:?}", runtime.failed());
    // The render thread never started.
    assert_eq!(runtime.threads().count(), 0);
}

#[test]
fn without_a_window_module_startup_fails() {
    // Order doesn't matter any more: the tag links whatever is listed.
    let mut runtime = Runtime::start(project(&[("render", "")]), &registry());
    assert_no_window(&mut runtime);
}

#[test]
fn without_an_open_window_startup_fails() {
    let mut runtime = Runtime::start(project(&[("render", ""), ("window", "")]), &registry());
    assert_no_window(&mut runtime);
}

#[test]
fn settings_are_checked() {
    let runtime = Runtime::start(project(&[("window", ""), ("render", "vsinc = false")]), &registry());
    assert_eq!(runtime.failed().len(), 1);
    assert!(runtime.failed()[0].error.contains("vsinc"), "{:?}", runtime.failed());
}

/// A stand-in sim: takes applied deltas back (tag `DRAWN`), counting
/// them and checking they come back emptied.
#[derive(Ports, Default)]
struct Sim {
    #[inbox(provides = okami_visual::runtime::DRAWN)]
    drawn: Inbox<RenderDelta>,
    #[output]
    returned: Out<u32>,
    #[output(initial = true)]
    all_cleared: Out<bool>,
}

#[okami_block::block]
impl Block for Sim {
    fn process(&mut self, io: &Io) {
        for delta in io.receive(self.drawn) {
            *io.write(self.returned) += 1;
            *io.write(self.all_cleared) &= delta.is_empty();
        }
    }
}

#[test]
fn the_render_workstream_applies_every_delta_in_order_and_hands_them_back() {
    use okami_visual::{
        RenderParallel,
        runtime::{FRAME_DELTA, workstream_with},
    };
    let scene = Ecs::new();
    let mut engine = Engine::new();
    let render = engine.add("render", workstream_with(&scene, &Default::default()).unwrap());
    let sim = engine.add("sim", Workstream::build(Sim::default()).unwrap());
    engine.check_tags().unwrap();
    // Only the uploader's asset inboxes wait for a provider (content, in a
    // real engine: no assets here), and what VS Code says.
    let unresolved = engine.unresolved_tags();
    assert!(unresolved.iter().all(|u| u.path.starts_with("render/prepare frame/gpu uploader/") || u.path.contains("/show bounds/")), "{unresolved:?}");

    // The passes read the scene through query pins, fed by database load.
    let parallel = engine.parallel::<RenderParallel>(render).unwrap();
    let prep = engine.get(parallel.meshes.unwrap()).unwrap().prep;
    let meshes = engine.get(prep).unwrap().draws;
    let globals = engine.get(parallel.frame).unwrap().globals;
    let sim_root = engine.root::<Sim>(sim).unwrap();
    let (returned, all_cleared) = (sim_root.returned, sim_root.all_cleared);
    let sender = engine.sender_tag(FRAME_DELTA).unwrap();

    // The sim's scene, in a world of its own; deltas say what changed.
    let mut sim_world = World::new();
    let root = sim_world.spawn();
    sim_world.insert(root, RenderSceneGlobals { clear_color: Vec4::new(0.25, 0.0, 0.0, 1.0), ..Default::default() });
    let (a, b) = (sim_world.spawn(), sim_world.spawn());
    let registry = AssetRegistry::new();
    let shader = registry.insert(
        &ContentPort::made_in_code(|_| {}),
        "gen:shader",
        Shader { kind: ShaderKind::Mesh },
        ShaderData { source: String::new() },
    );
    let mesh = Mesh::insert(&registry, &ContentPort::made_in_code(|_| {}), "gen:cube", MeshData::cube(1.0));
    let material = Material::new(shader).insert(&registry, &ContentPort::made_in_code(|_| {}), "gen:material");
    let draw = MeshDraw::new(mesh, material);
    sim_world.insert(a, draw.clone());
    sim_world.insert(b, draw);
    let collect = |world: &mut World| {
        let mut delta = RenderDelta::new();
        world.collect(&mut delta);
        delta
    };

    // The first step doesn't wait: one (empty) frame, even without a sim.
    engine.step_all();
    assert_eq!(engine.workstream(render).unwrap().read(meshes).unwrap().len(), 0);
    // After that, stepped here only once there's mail: its Begin would park.
    sender.send(collect(&mut sim_world));
    engine.step_all();
    let render_globals = |engine: &Engine| {
        let globals = engine.workstream(render).unwrap().read(globals).unwrap();
        globals.view().iter().next().map(|(_, (g, _))| g.into_owned()).unwrap()
    };
    assert_eq!(render_globals(&engine).clear_color.x, 0.25);
    assert_eq!(engine.workstream(render).unwrap().read(meshes).unwrap().len(), 2);
    assert_eq!(*engine.workstream(sim).unwrap().read(returned).unwrap(), 0, "the newest delta is held");

    // Two deltas before the next frame: both apply, in order (none may be
    // skipped: each holds changes the other doesn't).
    sim_world.insert(a, WorldTransform(Transform::from_translation(Vec3::X).to_matrix()));
    sim_world.get_mut::<RenderSceneGlobals>(root).unwrap().time = 1.0;
    let moved = collect(&mut sim_world);
    sim_world.despawn(b);
    sim_world.get_mut::<RenderSceneGlobals>(root).unwrap().time = 2.0;
    let gone = collect(&mut sim_world);
    assert!(moved.changes::<RenderSceneGlobals>().is_some_and(|c| c.len() == 1));
    sender.send(moved);
    sender.send(gone);
    engine.step_all(); // render steps first, so the sim collects what came back in the same step
    {
        let world = scene.world();
        assert_eq!(world.get::<WorldTransform>(a).unwrap().matrix().w_axis.truncate(), Vec3::X, "the sim's id");
        assert!(!world.contains(b));
    }
    assert_eq!(render_globals(&engine).time, 2.0);
    assert_eq!(render_globals(&engine).clear_color.x, 0.25, "kept: no later delta changed it");
    assert_eq!(engine.workstream(render).unwrap().read(meshes).unwrap().len(), 1);
    assert_eq!(*engine.workstream(sim).unwrap().read(returned).unwrap(), 2);
    assert!(*engine.workstream(sim).unwrap().read(all_cleared).unwrap());
}
