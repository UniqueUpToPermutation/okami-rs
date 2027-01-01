//! [`TriangleMesh`]: triangles in a tree of their own, as a [`Collider`]:
//! level geometry, anything concave. Each triangle is tested as a
//! [`Convex::Triangle`] (both faces count), and a hit's [`Part`] says
//! which triangle.

use std::fmt;

use glam::Vec3;

use crate::collider::{Collider, Flow, Hit, Part, Placement, QueryContext};
use crate::contact::{Contact, contact, intersects, shape_cast};
use crate::{Aabb, Convex, DynamicTree, Placed, Ray};

/// Triangles by corner indices into shared vertices, in a bounding volume
/// tree of their own (built once: a mesh doesn't change; a changed one is a
/// new mesh).
#[derive(Clone, Debug)]
pub struct TriangleMesh {
    vertices: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    tree: DynamicTree<u32>,
    bounds: Aabb,
}

/// Why a [`TriangleMesh`] couldn't be made.
#[derive(Clone, Debug, PartialEq)]
pub enum MeshError {
    /// A triangle names a vertex there isn't.
    MissingVertex { triangle: usize, index: u32 },
    /// A vertex isn't finite (a NaN, an infinity).
    BadVertex { vertex: usize },
}

impl fmt::Display for MeshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MeshError::MissingVertex { triangle, index } => {
                write!(f, "triangle {triangle} names vertex {index}, which isn't there")
            }
            MeshError::BadVertex { vertex } => write!(f, "vertex {vertex} isn't a finite point"),
        }
    }
}

impl std::error::Error for MeshError {}

impl TriangleMesh {
    pub fn new(vertices: Vec<Vec3>, triangles: Vec<[u32; 3]>) -> Result<Self, MeshError> {
        if let Some(vertex) = vertices.iter().position(|v| !v.is_finite()) {
            return Err(MeshError::BadVertex { vertex });
        }
        for (triangle, corners) in triangles.iter().enumerate() {
            if let Some(&index) = corners.iter().find(|&&i| i as usize >= vertices.len()) {
                return Err(MeshError::MissingVertex { triangle, index });
            }
        }
        // Nothing moves: no enlarged boxes.
        let mut tree = DynamicTree::new().with_margin(0.0, 0.0);
        let mut bounds = Aabb::EMPTY;
        for (i, corners) in triangles.iter().enumerate() {
            let b = Aabb::from_points(corners.map(|c| vertices[c as usize]));
            bounds = bounds.union(b);
            tree.insert(b, i as u32);
        }
        if triangles.is_empty() {
            bounds = Aabb::default();
        }
        Ok(Self { vertices, triangles, tree, bounds })
    }

    pub fn vertices(&self) -> &[Vec3] {
        &self.vertices
    }

    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    /// Triangle `i`'s corners, in the mesh's space.
    pub fn triangle(&self, i: u32) -> Option<[Vec3; 3]> {
        let corners = self.triangles.get(i as usize)?;
        Some(corners.map(|c| self.vertices[c as usize]))
    }

    fn convex(&self, i: u32) -> Option<Convex> {
        Some(Convex::Triangle { points: self.triangle(i)? })
    }

    /// Every triangle whose box may meet `query` (or, with `motion`, its
    /// sweep), until `f` says stop. Returns `Stop` if it was stopped.
    fn candidates(
        &self,
        placement: &Placement,
        query: &Placed,
        sweep: Vec3,
        cx: &mut QueryContext,
        mut f: impl FnMut(&mut QueryContext, u32, Placed) -> Flow,
    ) -> Flow {
        let near = query.bounds().union(query.translated(sweep).bounds());
        let local = near.transformed(placement.from_query());
        if !local.is_valid() {
            return Flow::Continue;
        }
        cx.with_stack(|cx, stack| {
            let finished = self.tree.query_aabb_while(local, stack, |_, i| {
                match self.convex(i).and_then(|t| t.placed(placement.to_query())) {
                    Some(triangle) => f(cx, i, triangle) == Flow::Continue,
                    None => true, // a triangle a degenerate placement flattens
                }
            });
            if finished { Flow::Continue } else { Flow::Stop }
        })
    }
}

impl Collider for TriangleMesh {
    fn bounds(&self) -> Aabb {
        self.bounds
    }

    fn raycast(&self, placement: &Placement, ray: Ray, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        // In the mesh's own space a ray keeps its `t`s.
        let local = ray.transformed(placement.from_query());
        let (_, i, t) = cx.with_stack(|_, stack| {
            self.tree.query_ray(local, max_t, stack, |_, i| self.convex(i)?.raycast(local, max_t).map(|h| h.t))
        })?;
        let hit = self.convex(i)?.raycast(local, max_t)?;
        Some(Hit { t, point: ray.at(t), normal: placement.normal_to_query(hit.normal), part: cx.part().on_triangle(i as u64) })
    }

    fn overlap(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part) -> Flow,
    ) -> Flow {
        self.candidates(placement, query, Vec3::ZERO, cx, |cx, i, triangle| {
            if intersects(query, &triangle) { f(cx.part().on_triangle(i as u64)) } else { Flow::Continue }
        })
    }

    fn contacts(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part, Contact) -> Flow,
    ) -> Flow {
        self.candidates(placement, query, Vec3::ZERO, cx, |cx, i, triangle| match contact(query, &triangle) {
            Some(c) => f(cx.part().on_triangle(i as u64), c),
            None => Flow::Continue,
        })
    }

    fn shape_cast(
        &self,
        placement: &Placement,
        query: &Placed,
        motion: Vec3,
        max_t: f32,
        cx: &mut QueryContext,
    ) -> Option<Hit> {
        if !motion.is_finite() || !max_t.is_finite() || max_t < 0.0 {
            return None;
        }
        let mut best: Option<Hit> = None;
        self.candidates(placement, query, motion * max_t, cx, |cx, i, triangle| {
            let reach = best.map_or(max_t, |b| b.t);
            if let Some(hit) = shape_cast(query, motion, &triangle, reach)
                && best.is_none_or(|b| hit.t < b.t)
            {
                best = Some(Hit { t: hit.t, point: hit.point, normal: hit.normal, part: cx.part().on_triangle(i as u64) });
            }
            Flow::Continue
        });
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Mat4;

    /// A 10 × 10 floor at y 0 (two triangles) and a wall at x 2 facing −X
    /// (two more), 3 tall.
    fn room() -> TriangleMesh {
        let v = vec![
            Vec3::new(-5.0, 0.0, -5.0),
            Vec3::new(5.0, 0.0, -5.0),
            Vec3::new(5.0, 0.0, 5.0),
            Vec3::new(-5.0, 0.0, 5.0),
            Vec3::new(2.0, 0.0, -5.0),
            Vec3::new(2.0, 0.0, 5.0),
            Vec3::new(2.0, 3.0, 5.0),
            Vec3::new(2.0, 3.0, -5.0),
        ];
        TriangleMesh::new(v, vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]]).unwrap()
    }

    fn capsule(at: Vec3) -> Placed {
        Convex::Capsule { half_height: 0.6, radius: 0.3 }.placed(Mat4::from_translation(at)).unwrap()
    }

    #[test]
    fn a_ray_hits_the_nearest_triangle_and_names_it() {
        let mesh = room();
        let mut cx = QueryContext::default();
        let down = mesh.raycast(&Placement::IDENTITY, Ray::new(Vec3::new(-1.0, 4.0, 1.0), Vec3::NEG_Y), 10.0, &mut cx).unwrap();
        assert_eq!((down.t, down.normal), (4.0, Vec3::Y));
        assert!(matches!(down.part.triangle(), Some(0 | 1)), "{down:?}");
        let across = mesh.raycast(&Placement::IDENTITY, Ray::new(Vec3::new(0.0, 1.0, 0.0), Vec3::X), 10.0, &mut cx).unwrap();
        assert_eq!((across.t, across.normal), (2.0, Vec3::NEG_X));
        assert!(matches!(across.part.triangle(), Some(2 | 3)), "{across:?}");
        assert_eq!(mesh.raycast(&Placement::IDENTITY, Ray::new(Vec3::new(0.0, 1.0, 0.0), Vec3::NEG_X), 10.0, &mut cx), None);
    }

    #[test]
    fn a_capsule_lands_on_the_floor_and_meets_the_wall() {
        let mesh = room();
        let mut cx = QueryContext::default();
        let hit = mesh.shape_cast(&Placement::IDENTITY, &capsule(Vec3::Y * 3.0), Vec3::NEG_Y * 10.0, 1.0, &mut cx).unwrap();
        assert!((hit.t - 0.21).abs() < 1e-4 && (hit.normal - Vec3::Y).length() < 1e-4, "{hit:?}");
        // Walking at the wall: stops 0.3 short of it.
        let hit = mesh.shape_cast(&Placement::IDENTITY, &capsule(Vec3::new(0.0, 1.0, 0.0)), Vec3::X * 4.0, 1.0, &mut cx).unwrap();
        assert!((hit.t - 1.7 / 4.0).abs() < 1e-4 && (hit.normal - Vec3::NEG_X).length() < 1e-4, "{hit:?}");
        assert!(matches!(hit.part.triangle(), Some(2 | 3)));
    }

    #[test]
    fn contacts_and_overlaps_name_each_triangle() {
        let mesh = room();
        let mut cx = QueryContext::default();
        // Sunk 0.1 into the floor, in the corner against the wall.
        let sunk = capsule(Vec3::new(1.8, 0.8, 0.0));
        let mut found = Vec::new();
        mesh.contacts(&Placement::IDENTITY, &sunk, &mut cx, &mut |part, c| {
            found.push((part.triangle().unwrap(), c));
            Flow::Continue
        });
        // Each surface is two triangles: near their shared diagonal, the one
        // beside also touches, shallower, by its edge (a mesh's "internal
        // edge"). The deepest on each surface is the surface's own contact.
        let deepest = |range: std::ops::RangeInclusive<u64>| {
            found.iter().filter(|(i, _)| range.contains(i)).map(|(_, c)| *c).max_by(|a, b| a.depth.total_cmp(&b.depth))
        };
        let floor = deepest(0..=1).expect("the floor");
        let wall = deepest(2..=3).expect("the wall");
        assert!((floor.depth - 0.1).abs() < 1e-4 && (floor.normal - Vec3::Y).length() < 1e-4, "{floor:?}");
        assert!((wall.depth - 0.1).abs() < 1e-4 && (wall.normal - Vec3::NEG_X).length() < 1e-4, "{wall:?}");
        // Stopping at the first overlap.
        let mut seen = 0;
        let flow = mesh.overlap(&Placement::IDENTITY, &sunk, &mut cx, &mut |_| {
            seen += 1;
            Flow::Stop
        });
        assert_eq!((flow, seen), (Flow::Stop, 1));
    }

    #[test]
    fn a_placed_mesh_is_where_its_placement_puts_it() {
        // The room raised 2 and stretched 2× along x: its wall at x 4.
        let placement = Placement::new(Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 1.0, 1.0),
            glam::Quat::IDENTITY,
            Vec3::Y * 2.0,
        ))
        .unwrap();
        let mesh = room();
        let mut cx = QueryContext::default();
        let hit = mesh.raycast(&placement, Ray::new(Vec3::new(0.0, 3.0, 0.0), Vec3::X), 10.0, &mut cx).unwrap();
        assert!((hit.t - 4.0).abs() < 1e-5 && (hit.normal - Vec3::NEG_X).length() < 1e-5, "{hit:?}");
        let hit = mesh.shape_cast(&placement, &capsule(Vec3::Y * 5.0), Vec3::NEG_Y * 10.0, 1.0, &mut cx).unwrap();
        assert!((hit.t - 0.21).abs() < 1e-4, "{hit:?}");
    }

    #[test]
    fn bad_meshes_are_refused() {
        assert_eq!(
            TriangleMesh::new(vec![Vec3::ZERO; 3], vec![[0, 1, 3]]).unwrap_err(),
            MeshError::MissingVertex { triangle: 0, index: 3 }
        );
        assert_eq!(
            TriangleMesh::new(vec![Vec3::ZERO, Vec3::NAN], vec![]).unwrap_err(),
            MeshError::BadVertex { vertex: 1 }
        );
        let empty = TriangleMesh::new(vec![], vec![]).unwrap();
        let mut cx = QueryContext::default();
        assert_eq!(empty.raycast(&Placement::IDENTITY, Ray::new(Vec3::ZERO, Vec3::X), 1.0, &mut cx), None);
    }
}
