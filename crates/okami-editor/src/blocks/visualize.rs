//! [`Visualize`]: the debug visualizers, of the scene as the file has it.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Query, WorldTransform};
use okami_engine::visualizers::{self, Visualizers};
use okami_protocol::scene::SceneCommand;
use okami_sim::{
    Collider, NavGraph,
    visualizers::{draw_collider, draw_nav_graph},
};
use okami_visual::{DebugDraw, glam::Mat4};

use super::{COMMANDS, PLAY_PHASE, PlayPhase};

/// The visualizers turned on in VS Code's Debugging tab (`visualizers`),
/// drawn of the scene as the file has it, as the sim draws them when it
/// runs (the renderer draws its own; what only the game makes isn't here).
/// While playing, the play draws them.
#[derive(Ports, Default)]
pub struct Visualize {
    shown: Visualizers,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<SceneCommand>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<PlayPhase>,
    #[input]
    pub graphs: In<Query<(NavGraph, Option<WorldTransform>)>>,
    #[input]
    pub colliders: In<Query<(Collider, Option<WorldTransform>)>>,
    #[output]
    pub draw: Out<DebugDraw>,
}

impl Block for Visualize {
    fn process(&mut self, io: &Io) {
        for command in io.read(self.commands).iter() {
            if let SceneCommand::Visualizers { shown } = command {
                self.shown = shown.iter().cloned().collect();
            }
        }
        if io.read(self.phase).playing() {
            return;
        }
        let placed = |world: Option<&WorldTransform>| world.map_or(Mat4::IDENTITY, |w| w.matrix());
        if self.shown.has(visualizers::NAVIGATION) {
            let mut draw = io.write(self.draw);
            for (_, (graph, world)) in io.read(self.graphs).view().iter() {
                draw_nav_graph(&mut draw, graph, placed(world));
            }
        }
        if self.shown.has(visualizers::COLLIDERS) {
            let mut draw = io.write(self.draw);
            for (_, (collider, world)) in io.read(self.colliders).view().iter() {
                draw_collider(&mut draw, collider, placed(world));
            }
        }
    }
}
