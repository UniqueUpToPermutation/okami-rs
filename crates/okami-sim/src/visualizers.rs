//! Debug visualizers: what the sim knows, drawn over the scene when turned
//! on in VS Code's Debugging tab.

use glam::{Mat4, Vec3, Vec4};
use okami_block::{Block, In, Inbox, Io, Out, Ports};
use okami_ecs::{Query, WorldTransform};
use okami_engine::visualizers::{self, VISUALIZERS, Visualizers};
use okami_visual::DebugDraw;

use crate::{Collider, ColliderShape, NavGraph};

/// Draws the visualizers that are on ([`Visualizers`]): the entities'
/// navigation graphs ([`draw_nav_graph`]) and colliders
/// ([`draw_collider`]), as the step began.
#[derive(Ports, Default)]
pub struct DrawVisualizers {
    #[inbox(requests = VISUALIZERS)]
    pub chosen: Inbox<Visualizers>,
    #[input]
    pub graphs: In<Query<(NavGraph, Option<WorldTransform>)>>,
    #[input]
    pub colliders: In<Query<(Collider, Option<WorldTransform>)>>,
    #[output]
    pub draw: Out<DebugDraw>,
    #[state]
    shown: Visualizers,
}

impl Block for DrawVisualizers {
    fn process(&mut self, io: &Io) {
        if let Some(newest) = io.receive(self.chosen).last() {
            self.shown = newest;
        }
        if self.shown.has(visualizers::NAVIGATION) {
            let mut draw = io.write(self.draw);
            for (_, (graph, placed)) in io.read(self.graphs).view().iter() {
                draw_nav_graph(&mut draw, graph, placed.map_or(Mat4::IDENTITY, |w| w.matrix()));
            }
        }
        if self.shown.has(visualizers::COLLIDERS) {
            let mut draw = io.write(self.draw);
            for (_, (collider, placed)) in io.read(self.colliders).view().iter() {
                draw_collider(&mut draw, collider, placed.map_or(Mat4::IDENTITY, |w| w.matrix()));
            }
        }
    }
}

/// A navigation graph, its entity at `placed`: a point per node, a line per
/// edge; what the scene hides shows faintly through it.
pub fn draw_nav_graph(draw: &mut DebugDraw, graph: &NavGraph, placed: Mat4) {
    let at = |node: u32| placed.transform_point3(graph.nodes()[node as usize]);
    let color = |alpha: f32| Vec4::new(0.1, 0.9, 1.0, alpha);
    for edge in graph.edges() {
        let (a, b) = (at(edge.a), at(edge.b));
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
/// lines between, half circles over its caps).
pub fn draw_collider(draw: &mut DebugDraw, collider: &Collider, placed: Mat4) {
    let color = Vec4::new(0.3, 1.0, 0.4, 0.9);
    let at = placed * collider.local();
    match collider.shape {
        ColliderShape::Box { size } => {
            draw.on_top.box_lines(at * Mat4::from_scale(size), color);
        }
        ColliderShape::Sphere { radius } => {
            draw.on_top.polyline(ring(at, Vec3::ZERO, Vec3::X, Vec3::Y, radius, 1.0), color);
            draw.on_top.polyline(ring(at, Vec3::ZERO, Vec3::Y, Vec3::Z, radius, 1.0), color);
            draw.on_top.polyline(ring(at, Vec3::ZERO, Vec3::Z, Vec3::X, radius, 1.0), color);
        }
        ColliderShape::Capsule { radius, half_height } => {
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

    #[test]
    fn a_graph_is_drawn_where_its_entity_is() {
        let edges = vec![NavEdge { a: 0, b: 1, cost: None }];
        let graph = NavGraph::new(vec![Vec3::ZERO, Vec3::X], edges).unwrap();
        let mut draw = DebugDraw::default();
        draw_nav_graph(&mut draw, &graph, Mat4::from_translation(Vec3::Y));
        assert_eq!(draw.point_positions().collect::<Vec<_>>(), [Vec3::Y, Vec3::new(1.0, 1.0, 0.0)]);
        let lines: Vec<_> = draw.line_segments().map(|(a, b, ..)| (a, b)).collect();
        assert_eq!(lines, [(Vec3::Y, Vec3::new(1.0, 1.0, 0.0))]);
        assert_eq!(draw.on_top.counts(), draw.counts(), "and through what hides it");
    }

    #[test]
    fn a_collider_is_drawn_as_its_shape() {
        let mut draw = DebugDraw::default();
        let collider = Collider { offset: Vec3::new(1.0, 0.5, 0.5), ..Collider::cuboid(Vec3::new(2.0, 1.0, 1.0)) };
        draw_collider(&mut draw, &collider, Mat4::from_translation(Vec3::Z));
        let ends: Vec<Vec3> = draw.on_top.line_segments().flat_map(|(a, b, ..)| [a, b]).collect();
        let (min, max) = ends.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)));
        assert!(min.abs_diff_eq(Vec3::Z, 1e-5) && max.abs_diff_eq(Vec3::new(2.0, 1.0, 2.0), 1e-5), "{min} {max}");
        // A capsule 2 tall in all, standing at the origin.
        let mut draw = DebugDraw::default();
        let capsule = Collider { shape: ColliderShape::Capsule { radius: 0.5, half_height: 0.5 }, ..Collider::default() };
        draw_collider(&mut draw, &capsule, Mat4::IDENTITY);
        let ends: Vec<Vec3> = draw.on_top.line_segments().flat_map(|(a, b, ..)| [a, b]).collect();
        let (min, max) = ends.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)));
        assert!(min.abs_diff_eq(Vec3::new(-0.5, -1.0, -0.5), 1e-5) && max.abs_diff_eq(Vec3::new(0.5, 1.0, 0.5), 1e-5), "{min} {max}");
    }
}
