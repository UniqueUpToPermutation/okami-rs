//! What a game sets on materials, drawn between a sim's fixed ticks
//! (docs/design/multiplayer.md §1): on its way from one tick's value to the
//! next's, unless the material says it changes at once.

use std::{path::PathBuf, time::{Duration, Instant}};

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Query, Store};
use okami_examples::headless::{Headless, Pace};
use okami_sim::{SIM_STEP, SimStep};
use okami_visual::{InstanceValues, MaterialValues, Param, sprite::SpriteDraw};

const CONFIG: &str = r#"
[engine]
modules = ["content", "sim"]
[modules.sim]
scene = "scenes/main.scene.toml"
"#;

/// A sprite filling the view: red and green its own values, blue the
/// material's.
const SCENE: &str = r##"
[[entity]]
name = "main"
[entity.Transform]
[entity.Scene2D]

[[entity]]
name = "camera"
parent = "main"
[entity.Transform]
translation = [0, 0, 10]
[entity.Camera]
projection = "orthographic"
height = 1.0
tonemap = "none"

[[entity]]
name = "patch"
parent = "main"
[entity.Transform]
[entity.SpriteDraw]
material = "#patch.material"
size = [10, 10]

[generators.patch.parameters]
smooth = { type = "f32", per = "instance" }
sudden = { type = "f32", per = "instance", smooth = false }
shared = { type = "f32" }

[generators.patch.outputs.material]
kind = "material"
domain = "sprite"
color = { op = "vec3", x = "smooth", y = "sudden", z = "shared" }
"##;

/// Every value from 0 to 1 and back, a tick each.
#[derive(Ports, Default)]
struct Flips {
    #[input(requests = SIM_STEP)]
    step: In<SimStep>,
    #[input]
    sprites: In<Query<(SpriteDraw,)>>,
    #[input]
    materials: In<Query<(MaterialValues,)>>,
    #[output]
    set_values: Out<Store<InstanceValues>>,
    #[output]
    set_materials: Out<Store<MaterialValues>>,
}

#[okami_block::block]
impl Block for Flips {
    fn process(&mut self, io: &Io) {
        let on = (io.read(self.step).index % 2) as f32;
        for (sprite, (draw,)) in io.read(self.sprites).view().iter() {
            let values = InstanceValues::new().with(Param::new("smooth"), on).with(Param::new("sudden"), on);
            io.write(self.set_values).set(sprite, values);
            for (root, (values,)) in io.read(self.materials).view().iter() {
                let mut values = values.clone();
                values.set(&draw.material, Param::new("shared"), on);
                io.write(self.set_materials).set(root, values);
            }
        }
    }
}

#[test]
fn material_values_are_drawn_between_ticks_unless_they_change_at_once() {
    let _alone = crate::alone();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("between");
    let write = |path: &str, text: &str| {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("okami.toml", "[project]\nname = \"between\"\n");
    write("config/engine.toml", CONFIG);
    write("content/scenes/main.scene.toml", SCENE);

    let game = |game: &mut okami_sim::Game<'_>| {
        game.add("flips", Flips::default);
        Ok(())
    };
    let mut engine = Headless::start_at(&dir, game, |_| {}, (16, 16), &dir.join("out"), Pace::Ticks(10.0)).unwrap();
    let began = Instant::now();
    let mut seen: Vec<(Instant, [u8; 3])> = Vec::new();
    // Until the sprite's drawn (something lit), then a second and a half.
    let mut lit: Option<Instant> = None;
    while lit.is_none_or(|lit| lit.elapsed() < Duration::from_millis(1500)) {
        assert!(began.elapsed() < Duration::from_secs(20), "nothing was drawn");
        engine.round().unwrap();
        let pixels = engine.pixels().unwrap();
        let middle = &pixels[(8 * 16 + 8) * 4..][..3];
        if middle[1] == 255 {
            lit.get_or_insert_with(Instant::now);
        }
        if lit.is_some() {
            seen.push((Instant::now(), [middle[0], middle[1], middle[2]]));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    // Fading is judged by the rounds that came in time: after a longer wait than the picture may
    // be late by (0.1 s: a slow machine), the newest tick is all there is to show.
    let in_time: Vec<[u8; 3]> =
        seen.windows(2).filter(|w| w[1].0 - w[0].0 < Duration::from_millis(60)).map(|w| w[1].1).collect();
    let seen: Vec<[u8; 3]> = seen.into_iter().map(|(_, p)| p).collect();
    let part_way = |channel: usize| in_time.iter().filter(|p| (30..225).contains(&p[channel])).count();
    assert!(part_way(0) * 4 >= in_time.len(), "an entity's value fades: {in_time:?} of {seen:?}");
    assert!(part_way(2) * 4 >= in_time.len(), "a material's too: {in_time:?} of {seen:?}");
    assert!(seen.iter().all(|p| p[1] == 0 || p[1] == 255), "`smooth = false` changes at once: {seen:?}");
    assert!(seen.iter().any(|p| p[1] == 0), "and does change");
}
