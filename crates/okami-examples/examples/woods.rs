//! How long a frame of a big wood takes (docs/design/lod.md §8): trees painted
//! as they are on a terrain, a point each that a point brush makes a prefab at.
//!
//! ```text
//! cargo run --release -p okami-examples --example woods                     1,000, 10,000 and 100,000 trees
//! cargo run --release -p okami-examples --example woods -- 20000            that many
//! ```
//!
//! Without a window: the real content, sim and renderer, a step of each at a
//! time, 1280 × 720. Each wood twice: with the example `wood`'s tree, which is
//! meshes near by and a card far away, and with a tree of a single mesh, what
//! the least an entity per tree can cost is seen by. The camera stands in the
//! middle; `still`, then `turning`, then with something new in the scene every frame, `spawning`.
//!
//! - **sim**, **render**: the CPU's time for the sim's step, and for the
//!   renderer's up to handing its work to the GPU. One after the other in a
//!   frame, as in a game with a step per frame.
//! - **GPU**: from there until the picture is finished. They overlap a little
//!   in a game, so a frame takes at least the longer of CPU and GPU.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use okami_examples::{headless::Headless, project_dir, wood};
use okami_visual::{RenderSceneGlobals, wgpu};

const SIZE: (u32, u32) = (1280, 720);
/// A tree every so many square metres, as in the example `wood`.
const AREA: f32 = 30.0;
/// Frames measured, or as many as fit in this time.
const FRAMES: usize = 60;
const AT_MOST: Duration = Duration::from_secs(20);

fn main() {
    let mut counts: Vec<u32> = std::env::args().skip(1).map(|a| a.replace([',', '_'], "").parse().expect("how many trees")).collect();
    if counts.is_empty() {
        counts = vec![1_000, 10_000, 100_000];
    }
    println!("{}\n", adapter());
    println!("| Trees | Each | Entities | Loading, longest step | | Sim ms | Render ms | CPU ms | GPU ms |");
    println!("|---|---|---|---|---|---|---|---|---|");
    for &count in &counts {
        for (tree, each) in [("one", "1 mesh"), ("whole", "5 meshes, card")] {
            if let Err(err) = measure(count, tree, each) {
                println!("| {count} | {each} | {err} |");
            }
        }
    }
}

/// What draws, as the renderer picks it.
fn adapter() -> String {
    let gpu = okami_visual::Gpu::new_blocking(okami_visual::Gpu::create_instance(), None).expect("a GPU");
    let info = gpu.adapter.get_info();
    let software = if info.device_type == wgpu::DeviceType::Cpu { " (no GPU: drawn in software, which is most of the Render column here; only Sim says anything)" } else { "" };
    format!("{} by {:?}{software}", info.name, info.backend)
}

fn measure(count: u32, tree: &str, each: &str) -> Result<(), String> {
    let mut row = format!("| {count} | {each} |");
    for moving in ["still", "turning", "spawning"] {
        let turning = moving == "turning";
        let dir = project(count, tree, turning);
        let mut engine = Headless::start(&dir, wood::game, SIZE, &dir.join("out"), 1)?;
        let started = Instant::now();
        // Loaded once there are as many entities as there'll be.
        let (mut before, mut same, mut longest) = (0, 0, Duration::ZERO);
        while same < 20 {
            let at = Instant::now();
            engine.round()?;
            longest = longest.max(at.elapsed());
            let entities = engine.sim().world().entities().count();
            let there = entities as u32 > count;
            same = if there && entities == before { same + 1 } else { 0 };
            before = entities;
            if started.elapsed() > Duration::from_secs(300) {
                return Err(format!("{entities} entities after 5 minutes"));
            }
        }
        if moving != "still" {
            row = "| | | | |".into();
        } else {
            let _ = write!(row, " {before} | {:.1} s, {:.0} ms |", started.elapsed().as_secs_f32(), longest.as_secs_f32() * 1e3);
        }
        let (mut sim, mut render, mut gpu) = (vec![], vec![], vec![]);
        let began = Instant::now();
        while sim.len() < FRAMES && began.elapsed() < AT_MOST {
            if moving == "spawning" {
                let mut world = engine.sim().world_mut();
                let new = world.spawn();
                world.insert(new, okami_visual::Transform::default());
            }
            let mut at = Instant::now();
            engine.round_by(|label| {
                match label {
                    "sim" => sim.push(at.elapsed()),
                    "render" => render.push(at.elapsed()),
                    _ => {}
                }
                at = Instant::now();
            })?;
            engine.pixels()?;
            gpu.push(at.elapsed());
        }
        let [sim, render, gpu] = [sim, render, gpu].map(median);
        println!("{row} {} | {sim:.1} | {render:.1} | {:.1} | {gpu:.1} |", moving, sim + render);
        if std::env::var_os("OKAMI_PICTURES").is_some() && moving == "still" {
            std::fs::write(dir.join("picture.rgba"), engine.pixels()?).map_err(|e| e.to_string())?;
        }
        assert!(engine.scene().world().storage::<RenderSceneGlobals>().is_some());
    }
    Ok(())
}

/// In milliseconds.
fn median(mut times: Vec<Duration>) -> f32 {
    times.sort_unstable();
    times.get(times.len() / 2).map_or(f32::NAN, |t| t.as_secs_f32() * 1e3)
}

/// The example `wood` with another scene: `count` trees.
fn project(count: u32, tree: &str, turning: bool) -> PathBuf {
    let name = format!("{count} {tree} {}", if turning { "turning" } else { "still" });
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/woods").join(name);
    copy(&project_dir("wood"), &dir);
    std::fs::write(dir.join("content/scenes/main.scene.toml"), scene(count, tree, turning)).unwrap();
    dir
}

fn scene(count: u32, tree: &str, turning: bool) -> String {
    let side = (count as f32 * AREA).sqrt();
    let mut positions = String::new();
    // A low-discrepancy sequence (R2): spread evenly, never on a grid.
    for i in 0..count {
        let at = |step: f64| ((0.5 + f64::from(i) * step).fract() as f32 - 0.5) * side;
        let (x, z) = (at(0.754_877_666_246_692_7), at(0.569_840_290_998_053_2));
        // (A clearing round the camera.)
        let out = if x.hypot(z) < 6.0 { 8.0 } else { 0.0 };
        let _ = write!(positions, "[{:.2},0,{:.2}],", x + out, z);
    }
    let animation = if turning {
        "[[animation]]\nname = \"turn\"\nlength = 4\nloop = true\nautoplay = true\n\
         [[track]]\nanimation = \"turn\"\nentity = \"camera\"\nfield = \"Transform\"\n\
         keys = [{ time = 0, rotation_degrees = [-9, 0, 0], interpolation = \"linear\" }, { time = 1, rotation_degrees = [-9, 90, 0], interpolation = \"linear\" }, \
         { time = 2, rotation_degrees = [-9, 180, 0], interpolation = \"linear\" }, { time = 3, rotation_degrees = [-9, 270, 0], interpolation = \"linear\" }, \
         { time = 4, rotation_degrees = [-9, 360, 0], interpolation = \"linear\" }]\n"
    } else {
        ""
    };
    format!(
        r##"
[[entity]]
name = "camera"
[entity.Transform]
translation = [0, 9, 0]
rotation_degrees = [-9, 0, 0]
[entity.Camera]
tonemap = "aces"
far = 2000.0
[[entity]]
name = "sun"
[entity.Transform]
rotation_degrees = [-38.0, 40.0, 0.0]
[entity.Light]
kind = "directional"
color = [1.0, 0.92, 0.78]
intensity = 1.5
shadows = true
[entity.Ambient]
color = [0.6, 0.72, 1.0]
intensity = 0.55
[[entity]]
name = "ground"
[entity.Transform]
rotation_degrees = [-90.0, 0.0, 0.0]
scale = [{scale}, {scale}, 1.0]
[entity.MeshDraw]
mesh = "parts/parts.gen.toml#shapes.ground"
material = "parts/parts.gen.toml#grass.material"
[[entity]]
name = "trees"
[entity.Transform]
[entity.PointBrushes]
brush = 1
palette.1 = {{ type = "prefab", prefab = "#trees.{tree}" }}
[entity.Points]
positions = [{positions}]
{animation}
[generators.trees.nodes]
ball = {{ op = "entity", components = {{ Transform = {{ translation = [0, 3, 0], scale = [1.6, 3.0, 1.6] }}, MeshDraw = {{ mesh = "parts/parts.gen.toml#shapes.ball", material = "parts/parts.gen.toml#paint.material", color = [0.13, 0.3, 0.06, 1] }} }} }}
[generators.trees.outputs]
one = "ball"
whole = {{ op = "with_billboard", prefab = {{ op = "prefab", path = "prefabs/tree.prefab.toml" }}, from = 30.0 }}
"##,
        scale = (side / 400.0).max(1.0),
    )
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        match entry.path() {
            path if path.is_dir() => copy(&path, &to.join(entry.file_name())),
            path => drop(std::fs::copy(path, to.join(entry.file_name())).unwrap()),
        }
    }
}
