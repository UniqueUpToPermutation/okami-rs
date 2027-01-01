//! [`Visualize`]: the debug visualizers, of the scene as the file has it.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Parent, Query, WorldTransform};
use okami_engine::visualizers::{self, Visualizers};
use okami_sim::{
    Collider, NavIndex,
    visualizers::{draw_collider, draw_nav_graph},
};
use okami_visual::{DebugDraw, TextureCollection, glam::Mat4, terrain::Terrain};

use super::{PLAY_PHASE, Play, SHOWN_VISUALIZERS};

/// Every collider, where its entity is, and the terrain it may be of.
type Colliders = Query<(Collider, Option<WorldTransform>, Option<Terrain>, Option<TextureCollection>)>;

/// The visualizers turned on in VS Code's Debugging tab (`visualizers`),
/// drawn of the scene as the file has it, as the sim draws them when it
/// runs (the renderer draws its own; what only the game makes isn't here).
/// Each in the views of its own scene. While playing, the play draws them.
#[derive(Ports, Default)]
pub struct Visualize {
    #[input(requests = SHOWN_VISUALIZERS)]
    pub shown: In<Visualizers>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub graphs: In<Query<(NavIndex, Option<WorldTransform>)>>,
    #[input]
    pub colliders: In<Colliders>,
    #[output]
    pub draw: Out<DebugDraw>,
}

#[okami_block::block]
impl Block for Visualize {
    fn process(&mut self, io: &Io) {
        let shown = io.read(self.shown);
        if io.read(self.phase).playing() {
            return;
        }
        let placed = |world: Option<&WorldTransform>| world.map_or(Mat4::IDENTITY, |w| w.matrix());
        let parents = io.read(self.parents);
        let parents = parents.view();
        if shown.has(visualizers::NAVIGATION) {
            let mut draw = io.write(self.draw);
            for (entity, (graph, world)) in io.read(self.graphs).view().iter() {
                draw_nav_graph(draw.scene(parents.scene_of(entity)), graph, placed(world));
            }
        }
        if shown.has(visualizers::COLLIDERS) {
            let mut draw = io.write(self.draw);
            for (entity, (collider, world, terrain, textures)) in io.read(self.colliders).view().iter() {
                let ground = terrain.zip(textures.and_then(TextureCollection::heights));
                draw_collider(draw.scene(parents.scene_of(entity)), collider, ground, placed(world));
            }
        }
    }
}
