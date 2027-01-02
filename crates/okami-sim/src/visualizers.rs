//! Debug visualizers: what the sim knows, drawn over the scene when turned
//! on in VS Code's Debugging tab.

use glam::{Mat4, UVec2, Vec2, Vec3, Vec4};
use okami_block::{Block, In, Inbox, Io, Out, Ports};
use okami_ecs::{Entity, ParentQuery, Query, WorldTransform};
use okami_engine::visualizers::{self, VISUALIZERS, Visualizers};
use okami_geometry::{CollisionWorld, Heights};
use okami_visual::{DebugDraw, SceneDraw, TextureCollection, terrain::Terrain};

use crate::{COLLISION_WORLD, Collider, Collider2D, ColliderShape, Collision, NavIndex, effective_collider, flattened};

/// Every collider, 3D or 2D, and where its entity is.
type Colliders = Query<(Option<Collider>, Option<Collider2D>, Option<WorldTransform>, Option<Terrain>, Option<TextureCollection>)>;

/// Draws the visualizers that are on ([`Visualizers`]): the entities'
/// navigation graphs ([`draw_nav_graph`]), colliders
/// ([`draw_collider`]) and the collision world's trees
/// ([`draw_collision_trees`]), as the step began, each in its own scene's
/// views.
#[derive(Ports, Default)]
pub struct DrawVisualizers {
    #[inbox(requests = VISUALIZERS)]
    pub chosen: Inbox<Visualizers>,
    /// Which scene each entity is in: its drawing is that scene's.
    #[input]
    pub parents: In<ParentQuery>,
    #[input]
    pub graphs: In<Query<(NavIndex, Option<WorldTransform>)>>,
    #[input]
    pub colliders: In<Colliders>,
    #[input(requests = COLLISION_WORLD)]
    pub collision: In<Collision>,
    #[output]
    pub draw: Out<DebugDraw>,
    #[state]
    shown: Visualizers,
}

#[okami_block::block]
impl Block for DrawVisualizers {
    fn process(&mut self, io: &Io) {
        if let Some(newest) = io.receive(self.chosen).last() {
            self.shown = newest;
        }
        let parents = io.read(self.parents);
        let parents = parents.view();
        if self.shown.has(visualizers::NAVIGATION) {
            let mut draw = io.write(self.draw);
            for (entity, (graph, placed)) in io.read(self.graphs).view().iter() {
                draw_nav_graph(draw.scene(parents.scene_of(entity)), graph, placed.map_or(Mat4::IDENTITY, |w| w.matrix()));
            }
        }
        if self.shown.has(visualizers::COLLIDERS) {
            let mut draw = io.write(self.draw);
            for (entity, (collider, flat, placed, terrain, textures)) in io.read(self.colliders).view().iter() {
                let Some((collider, is_flat)) = effective_collider(collider, flat) else { continue };
                let placed = placed.map_or(Mat4::IDENTITY, |w| w.matrix());
                // A 2D collider where the collision world has it: on z = 0.
                let scene = draw.scene(parents.scene_of(entity));
                draw_collider(scene, &collider, terrain.zip(textures.and_then(TextureCollection::heights)), if is_flat { flattened(placed) } else { placed });
            }
        }
        if self.shown.has(visualizers::COLLISION_TREES) {
            draw_collision_trees(&mut io.write(self.draw), io.read(self.collision).world(), |e| parents.scene_of(e));
        }
    }
}

/// A navigation graph, its entity at `placed`: a point per node, a line per
/// edge; what the scene hides shows faintly through it.
pub fn draw_nav_graph(draw: &mut SceneDraw, graph: &NavIndex, placed: Mat4) {
    let at = |node: u32| placed.transform_point3(graph.nodes()[node as usize].1);
    let color = |alpha: f32| Vec4::new(0.1, 0.9, 1.0, alpha);
    for &(_, a, b) in graph.edges() {
        let (a, b) = (at(a), at(b));
        draw.line(a, b, color(1.0));
        draw.on_top.line_width(a, b, 1.0, color(0.35));
    }
    for node in 0..graph.nodes().len() as u32 {
        draw.point(at(node), 9.0, color(1.0));
        draw.on_top.point(at(node), 6.0, color(0.35));
    }
}

/// A collider's shape, its entity at `placed`: a box's edges; a sphere's
/// three great circles; a capsule's rings and sides (circles at its ends,
/// lines between, half circles over its caps); a mesh's triangles' edges; the
/// `ground`, its entity's and its heights, as lines over it ([`GROUND_LINES`]).
pub fn draw_collider(draw: &mut SceneDraw, collider: &Collider, ground: Option<(&Terrain, &Heights)>, placed: Mat4) {
    let color = Vec4::new(0.3, 1.0, 0.4, 0.9);
    let at = placed * collider.local();
    match &collider.shape {
        &ColliderShape::Box { size } => {
            draw.on_top.box_lines(at * Mat4::from_scale(size), color);
        }
        &ColliderShape::Sphere { radius } => {
            draw.on_top.polyline(ring(at, Vec3::ZERO, Vec3::X, Vec3::Y, radius, 1.0), color);
            draw.on_top.polyline(ring(at, Vec3::ZERO, Vec3::Y, Vec3::Z, radius, 1.0), color);
            draw.on_top.polyline(ring(at, Vec3::ZERO, Vec3::Z, Vec3::X, radius, 1.0), color);
        }
        &ColliderShape::Capsule { radius, half_height } => {
            for y in [-half_height, half_height] {
                draw.on_top.polyline(ring(at, Vec3::Y * y, Vec3::X, Vec3::Z, radius, 1.0), color);
            }
            for side in [Vec3::X, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Z] {
                let (a, b) = (side * radius - Vec3::Y * half_height, side * radius + Vec3::Y * half_height);
                draw.on_top.line(at.transform_point3(a), at.transform_point3(b), color);
            }
            for (y, up) in [(half_height, Vec3::Y), (-half_height, Vec3::NEG_Y)] {
                draw.on_top.polyline(ring(at, Vec3::Y * y, Vec3::X, up, radius, 0.5), color);
                draw.on_top.polyline(ring(at, Vec3::Y * y, Vec3::Z, up, radius, 0.5), color);
            }
        }
        ColliderShape::Mesh { mesh } => {
            let Some(mesh) = mesh.get() else { return };
            let v = mesh.mesh.vertices();
            for &[a, b, c] in mesh.mesh.triangles() {
                let [a, b, c] = [a, b, c].map(|i| at.transform_point3(v[i as usize]));
                draw.on_top.polyline(vec![a, b, c, a], color);
            }
        }
        ColliderShape::Terrain => {
            if let Some((terrain, heights)) = ground {
                draw_ground(draw, terrain, heights, at, color);
            }
        }
    }
}

/// At most this many lines each way show a terrain's collider, at most
/// [`GROUND_POINTS`] points each: it has a million triangles.
const GROUND_LINES: u32 = 64;
const GROUND_POINTS: u32 = 512;

/// A terrain's collider: lines along its cells' edges, hidden by what's
/// before them (all the hills' at once say nothing).
fn draw_ground(draw: &mut SceneDraw, terrain: &Terrain, map: &Heights, at: Mat4, color: Vec4) {
    let cells = map.size() - 1;
    let point = |cell: UVec2| {
        let flat = (cell.as_vec2() / cells.as_vec2() - Vec2::splat(0.5)) * terrain.size;
        // A little over it, to be seen.
        let height = map.between(cell.as_vec2()) * terrain.height + 0.02;
        at.transform_point3(Vec3::new(flat.x, height, flat.y))
    };
    // Every so many, and the last.
    let some = |count: u32, most: u32| (0..count).step_by(count.div_ceil(most).max(1) as usize).chain([count]);
    for z in some(cells.y, GROUND_LINES) {
        draw.polyline(some(cells.x, GROUND_POINTS).map(|x| point(UVec2::new(x, z))).collect::<Vec<_>>(), color);
    }
    for x in some(cells.x, GROUND_LINES) {
        draw.polyline(some(cells.y, GROUND_POINTS).map(|z| point(UVec2::new(x, z))).collect::<Vec<_>>(), color);
    }
}

/// Each scene's TLAS in `world`: every node's box (leaves yellow, branches
/// from magenta near the leaves to blue at the root), carried from its
/// scene's space into the world's, so a placed scene's boxes turn with it.
/// A placed scene is a leaf of the scene above: its box holds its tree.
/// Each tree drawn in the scene its root entity is in (`scene_of`: a
/// placed scene's is the scene it's placed in).
pub fn draw_collision_trees(draw: &mut DebugDraw, world: &CollisionWorld, scene_of: impl Fn(Entity) -> Entity) {
    for root in world.scenes() {
        let (Some(set), Some(to_world)) = (world.scene_set(root), world.scene_to_world(root)) else { continue };
        let draw = draw.scene(scene_of(Entity::from_bits(root)));
        let tree = set.tree();
        let tallest = tree.height().max(1) as f32;
        tree.for_each_node(|aabb, height| {
            let color = if height == 0 {
                Vec4::new(1.0, 0.85, 0.2, 0.9)
            } else {
                let t = height as f32 / tallest;
                Vec4::new(1.0 - 0.7 * t, 0.3 * (1.0 - t), 1.0, 0.35 + 0.4 * t)
            };
            let fit = Mat4::from_translation(aabb.center()) * Mat4::from_scale(aabb.max - aabb.min);
            draw.on_top.box_lines(to_world * fit, color);
        });
    }
}

/// Points round a circle about `center` (in the shape's space, carried by
/// `at`) in the plane of `u` and `v`, from `u` towards `v`; `turns` of 1
/// closes it, 0.5 is the half from `u` over `v` to `−u`.
fn ring(at: Mat4, center: Vec3, u: Vec3, v: Vec3, radius: f32, turns: f32) -> impl Iterator<Item = Vec3> {
    const SEGMENTS: u32 = 32;
    let steps = (SEGMENTS as f32 * turns).ceil() as u32;
    (0..=steps).map(move |i| {
        let a = std::f32::consts::TAU * turns * i as f32 / steps as f32;
        at.transform_point3(center + (u * a.cos() + v * a.sin()) * radius)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NavEdge;
    use okami_ecs::World;

    #[test]
    fn a_graph_is_drawn_where_its_entity_is() {
        let mut world = World::new();
        let (a, b, edge) = (world.spawn(), world.spawn(), world.spawn());
        let graph = NavIndex::new([(a, Vec3::ZERO), (b, Vec3::X)], [(edge, NavEdge { a, b, cost: None })]);
        let mut draw = SceneDraw::default();
        draw_nav_graph(&mut draw, &graph, Mat4::from_translation(Vec3::Y));
        assert_eq!(draw.point_positions().collect::<Vec<_>>(), [Vec3::Y, Vec3::new(1.0, 1.0, 0.0)]);
        let lines: Vec<_> = draw.line_segments().map(|(a, b, ..)| (a, b)).collect();
        assert_eq!(lines, [(Vec3::Y, Vec3::new(1.0, 1.0, 0.0))]);
        assert_eq!(draw.on_top.counts(), draw.counts(), "and through what hides it");
    }

    #[test]
    fn each_scenes_tree_is_drawn_where_its_scene_is() {
        use okami_geometry::{CollisionWorldDelta, NodeCollider, Owner};
        let cube = NodeCollider::Primitive(okami_geometry::Convex::Cuboid { half_extents: Vec3::splat(0.5) });
        let mut world = CollisionWorld::new();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.add_scene(1);
        delta.move_to(1, Mat4::from_translation(Vec3::new(0.0, 0.0, 10.0)));
        delta.set(1, 2, cube.clone(), Mat4::IDENTITY, 1, 1, Owner::Sim);
        world.apply(&delta, |r| panic!("{r:?}"));
        let mut all = DebugDraw::default();
        draw_collision_trees(&mut all, &world, |e| e);
        assert_eq!(all.scenes().count(), 1, "in its scene only");
        let draw = all.scene(Entity::from_bits(1));
        let ends: Vec<Vec3> = draw.on_top.line_segments().flat_map(|(a, b, ..)| [a, b]).collect();
        assert_eq!(ends.len(), 24, "one leaf: a box's 12 edges");
        let (min, max) = ends.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)));
        // Around the cube, exactly (collision trees' leaves aren't enlarged), at z = 10.
        assert!(min.cmple(Vec3::new(-0.5, -0.5, 9.5)).all() && max.cmpge(Vec3::new(0.5, 0.5, 10.5)).all(), "{min} {max}");
        assert!(min.z > 9.0 && max.z < 11.0, "{min} {max}");
    }

    #[test]
    fn a_collider_is_drawn_as_its_shape() {
        let mut draw = SceneDraw::default();
        let collider = Collider { offset: Vec3::new(1.0, 0.5, 0.5), ..Collider::cuboid(Vec3::new(2.0, 1.0, 1.0)) };
        draw_collider(&mut draw, &collider, None, Mat4::from_translation(Vec3::Z));
        let ends: Vec<Vec3> = draw.on_top.line_segments().flat_map(|(a, b, ..)| [a, b]).collect();
        let (min, max) = ends.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)));
        assert!(min.abs_diff_eq(Vec3::Z, 1e-5) && max.abs_diff_eq(Vec3::new(2.0, 1.0, 2.0), 1e-5), "{min} {max}");
        // A capsule 2 tall in all, standing at the origin.
        let mut draw = SceneDraw::default();
        let capsule = Collider { shape: ColliderShape::Capsule { radius: 0.5, half_height: 0.5 }, ..Collider::default() };
        draw_collider(&mut draw, &capsule, None, Mat4::IDENTITY);
        let ends: Vec<Vec3> = draw.on_top.line_segments().flat_map(|(a, b, ..)| [a, b]).collect();
        let (min, max) = ends.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)));
        assert!(min.abs_diff_eq(Vec3::new(-0.5, -1.0, -0.5), 1e-5) && max.abs_diff_eq(Vec3::new(0.5, 1.0, 0.5), 1e-5), "{min} {max}");
    }
}
