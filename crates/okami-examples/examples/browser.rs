//! The smallest thing that runs in a browser (docs/design/web.md): the
//! window, the sim and the renderer, no content, everything drawn as debug
//! drawing. A box turns; hold a mouse button down to turn it red. On one
//! thread, natively too:
//!
//! `cargo run -p okami-examples --example browser`

use std::process::ExitCode;

use glam::{Mat4, Vec3, Vec4};
use okami_block::{Block, In, Inbox, Io, Out, Ports};
use okami_core::{PointerEvent, PointerEventKind};
use okami_ecs::{Query, Spawn, Store};
use okami_engine::{EngineConfig, Project, input::POINTER_INPUT};
use okami_sim::{SIM_STEP, SimStep};
use okami_visual::{Camera, DebugDraw, RenderSceneGlobals, Transform};

const CONFIG: &str = r#"
[engine]
modules = ["winit", "render", "sim"]
threads = false
"#;

/// Makes the camera on its first step, then draws the box over a floor.
#[derive(Ports, Default)]
struct TurningBox {
    #[input(requests = SIM_STEP)]
    step: In<SimStep>,
    #[inbox(capacity = 64, requests = POINTER_INPUT)]
    pointer: Inbox<PointerEvent>,
    #[input]
    cameras: In<Query<(Camera,)>>,
    #[output]
    spawn: Out<Spawn>,
    #[output]
    camera: Out<Store<Camera>>,
    #[output]
    place: Out<Store<Transform>>,
    #[output]
    globals: Out<Store<RenderSceneGlobals>>,
    #[output]
    draw: Out<DebugDraw>,
    made: bool,
    pressed: bool,
}

#[okami_block::block]
impl Block for TurningBox {
    fn process(&mut self, io: &Io) {
        if !std::mem::replace(&mut self.made, true) {
            let camera = io.write(self.spawn).spawn();
            io.write(self.camera).set(camera, Camera::default());
            io.write(self.place).set(camera, Transform::looking_at(Vec3::new(0.0, 2.0, 5.0), Vec3::ZERO));
            // No scene file, so nothing else gives the world a background.
            let clear_color = Vec4::new(0.02, 0.03, 0.06, 1.0);
            io.write(self.globals).set(camera, RenderSceneGlobals { clear_color, ..Default::default() });
        }
        for event in io.receive(self.pointer) {
            if let PointerEventKind::Button { pressed, .. } = event.kind {
                self.pressed = pressed;
            }
        }
        // Debug drawing is some scene's; here the world's only entity's.
        let cameras = io.read(self.cameras);
        let Some((scene, _)) = cameras.view().iter().next() else { return };
        let turn = Mat4::from_rotation_y(io.read(self.step).time as f32) * Mat4::from_scale(Vec3::splat(1.5));
        let color = if self.pressed { Vec4::new(1.0, 0.2, 0.15, 1.0) } else { Vec4::new(0.3, 0.8, 1.0, 1.0) };
        let mut draw = io.write(self.draw);
        let draw = draw.scene(scene);
        draw.box_lines_width(turn, 6.0, color);
        draw.grid(Vec3::NEG_Y, 10, 1.0, Vec4::new(0.5, 0.5, 0.6, 0.6));
    }
}

fn main() -> ExitCode {
    let mut registry = okami_engine::Registry::new();
    okami_ui::register(&mut registry);
    okami_visual::register(&mut registry);
    okami_sim::register_with_game(&mut registry, |game| {
        game.add("turning box", TurningBox::default);
        Ok(())
    });
    let config = EngineConfig::parse(CONFIG).expect("the config above");
    okami_engine::run(Project::in_memory(".", "okami in a browser", config), &registry)
}
