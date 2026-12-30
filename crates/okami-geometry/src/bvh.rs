//! Acceleration structures over mesh data (docs/design/data-and-brushes.md
//! §2), each a component of its own beside what it's of: [`PointBvh`], to
//! find points near a place, and [`FaceBvh`], to find faces along a ray or in
//! a box. In a file an empty one asks for it (`[entity.FaceBvh]`).
//!
//! Both are [`DynamicTree`]s, kept, not made again: a point that moves moves
//! its own leaf.

use std::sync::Arc;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::{Aabb, DynamicTree, FaceTopology, MeshRef, Points, ProxyId, QueryStack, Ray};

/// A box per item, in a tree.
#[derive(Debug, Clone, Default)]
struct Boxes {
    tree: DynamicTree<u32>,
    /// Each item's box and leaf.
    leaves: Vec<(Aabb, ProxyId)>,
}

impl Boxes {
    /// Item `i`'s box is now the `i`th of `boxes`: only those that differ move.
    fn update(&mut self, boxes: &[Aabb]) {
        for (_, leaf) in self.leaves.drain(boxes.len().min(self.leaves.len())..) {
            self.tree.remove(leaf);
        }
        for (i, &tight) in boxes.iter().enumerate() {
            match self.leaves.get_mut(i) {
                Some((was, _)) if *was == tight => {}
                Some((was, leaf)) => {
                    *was = tight;
                    self.tree.move_proxy(*leaf, tight);
                }
                None => self.leaves.push((tight, self.tree.insert(tight, i as u32))),
            }
        }
    }

    /// The items whose box meets `within`, in order.
    fn overlapping(&self, within: Aabb) -> Vec<u32> {
        let mut out = Vec::new();
        self.tree.query_aabb(within, &mut QueryStack::default(), |_, item| out.push(item));
        // (The tree's own boxes have a margin.)
        out.retain(|&item| self.leaves[item as usize].0.overlaps(within));
        out.sort_unstable();
        out
    }
}

/// The points of an entity's [`Points`], in a tree. As of the points it was
/// last [`updated`](Self::updated) with.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PointBvh {
    #[serde(skip)]
    positions: Arc<[Vec3]>,
    #[serde(skip)]
    boxes: Arc<Boxes>,
}

/// Whether they're of the same points: a tree isn't told from another.
impl PartialEq for PointBvh {
    fn eq(&self, other: &Self) -> bool {
        self.positions == other.positions
    }
}

impl PointBvh {
    /// This one, brought up to `points` (none: it's of them already).
    pub fn updated(&self, points: &Points) -> Option<Self> {
        if Arc::ptr_eq(&self.positions, &points.positions) || self.positions == points.positions {
            return None;
        }
        let mut boxes = self.boxes.clone();
        let each: Vec<Aabb> = points.positions.iter().map(|&at| Aabb::from_points([at])).collect();
        Arc::make_mut(&mut boxes).update(&each);
        Some(Self { positions: points.positions.clone(), boxes })
    }

    /// The points within `radius` of `at`, in order.
    pub fn within(&self, at: Vec3, radius: f32) -> Vec<u32> {
        let mut near = self.boxes.overlapping(Aabb::from_center_half(at, Vec3::splat(radius)));
        near.retain(|&point| self.positions[point as usize].distance_squared(at) <= radius * radius);
        near
    }

    /// The nearest point to `at` within `radius`, and how far it is.
    pub fn nearest(&self, at: Vec3, radius: f32) -> Option<(u32, f32)> {
        let far = |point: u32| (point, self.positions[point as usize].distance(at));
        self.within(at, radius).into_iter().map(far).min_by(|a, b| a.1.total_cmp(&b.1))
    }
}

/// Where a ray meets a face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceHit {
    pub face: u32,
    /// How far along the ray, in lengths of its `dir`.
    pub t: f32,
    /// The face's own normal, whichever side the ray met.
    pub normal: Vec3,
}

/// A face's loops of corners and its normal (zero: it has no area).
#[derive(Debug, Clone, Default, PartialEq)]
struct Outline {
    loops: Vec<Vec<Vec3>>,
    normal: Vec3,
}

impl Outline {
    fn of(mesh: MeshRef<'_>, face: u32) -> Self {
        let at = |half| mesh.from(half).map(|point| mesh.points().positions[point as usize]);
        let loops: Vec<Vec<Vec3>> = mesh.faces().loops(face).iter().map(|&half| mesh.round(half).filter_map(at).collect()).collect();
        let normal = loops.first().map_or(Vec3::ZERO, |ring| {
            let first = ring.first().copied().unwrap_or_default();
            ring.windows(2).map(|side| (side[0] - first).cross(side[1] - first)).sum::<Vec3>().normalize_or_zero()
        });
        Self { loops, normal }
    }

    /// Where `ray` crosses it, from either side: on its plane, inside its
    /// outline and none of its holes (an odd number of sides to one way).
    fn hit(&self, ray: Ray) -> Option<f32> {
        let along = self.normal.dot(ray.dir);
        if along == 0.0 {
            return None;
        }
        let t = self.normal.dot(*self.loops.first()?.first()? - ray.origin) / along;
        if !(t >= 0.0 && t.is_finite()) {
            return None;
        }
        // Flat, along the axis it faces most.
        let n = self.normal.abs();
        let flat = |p: Vec3| match () {
            _ if n.x >= n.y && n.x >= n.z => (p.y, p.z),
            _ if n.y >= n.z => (p.z, p.x),
            _ => (p.x, p.y),
        };
        let (x, y) = flat(ray.at(t));
        let mut inside = false;
        for ring in &self.loops {
            for (i, &from) in ring.iter().enumerate() {
                let ((ax, ay), (bx, by)) = (flat(from), flat(ring[(i + 1) % ring.len()]));
                if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax {
                    inside = !inside;
                }
            }
        }
        inside.then_some(t)
    }
}

/// The faces of an entity's mesh data, in a tree. As of the mesh it was last
/// [`updated`](Self::updated) with. (Faces are taken as flat.)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FaceBvh {
    #[serde(skip)]
    positions: Arc<[Vec3]>,
    #[serde(skip)]
    faces: FaceTopology,
    #[serde(skip)]
    outlines: Arc<Vec<Outline>>,
    #[serde(skip)]
    boxes: Arc<Boxes>,
}

/// Whether they're of the same faces: a tree isn't told from another.
impl PartialEq for FaceBvh {
    fn eq(&self, other: &Self) -> bool {
        self.outlines == other.outlines
    }
}

impl FaceBvh {
    /// This one, brought up to `mesh` (none: it's of it already).
    pub fn updated(&self, mesh: MeshRef<'_>) -> Option<Self> {
        if self.positions == mesh.points().positions && self.faces == *mesh.faces() {
            return None;
        }
        let outlines: Vec<Outline> = (0..mesh.faces().len() as u32).map(|face| Outline::of(mesh, face)).collect();
        let each: Vec<Aabb> = outlines.iter().map(|o| Aabb::from_points(o.loops.iter().flatten().copied())).collect();
        let mut boxes = self.boxes.clone();
        Arc::make_mut(&mut boxes).update(&each);
        Some(Self { positions: mesh.points().positions.clone(), faces: mesh.faces().clone(), outlines: Arc::new(outlines), boxes })
    }

    /// The first face `ray` crosses, from either side, within `max_t`
    /// lengths of its `dir`.
    pub fn raycast(&self, ray: Ray, max_t: f32) -> Option<FaceHit> {
        let hit = |_, face: u32| self.outlines[face as usize].hit(ray);
        let (_, face, t) = self.boxes.tree.query_ray(ray, max_t, &mut QueryStack::default(), hit)?;
        Some(FaceHit { face, t, normal: self.outlines[face as usize].normal })
    }

    /// The faces whose box meets `within`, in order.
    pub fn overlapping(&self, within: Aabb) -> Vec<u32> {
        self.boxes.overlapping(within)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EdgeTopology, MeshData, PrimitiveShape};

    #[test]
    fn points_are_found_where_they_are_now() {
        let grid = |lift: f32| {
            let at = |i: i32| Vec3::new((i % 10) as f32, if i == 7 { lift } else { 0.0 }, (i / 10) as f32);
            Points::new((0..100).map(at).collect::<Vec<_>>())
        };
        let bvh = PointBvh::default().updated(&grid(0.0)).unwrap();
        assert_eq!(bvh.within(Vec3::ZERO, 1.0), [0, 1, 10]);
        assert_eq!(bvh.nearest(Vec3::new(7.2, 0.0, 0.1), 5.0).unwrap().0, 7);
        assert!(bvh.updated(&grid(0.0)).is_none(), "the same points");
        // One moved: found there, not where it was.
        let moved = bvh.updated(&grid(9.0)).unwrap();
        moved.boxes.tree.validate().unwrap();
        assert_eq!(moved.within(Vec3::new(7.0, 9.0, 0.0), 0.5), [7]);
        assert!(moved.within(Vec3::new(7.0, 0.0, 0.0), 0.5).is_empty());
        assert_eq!(bvh.within(Vec3::new(7.0, 0.0, 0.0), 0.5), [7], "the one before is as it was");
        // Fewer: the rest are gone.
        let few = moved.updated(&Points::new(vec![Vec3::ZERO; 3])).unwrap();
        few.boxes.tree.validate().unwrap();
        assert_eq!(few.within(Vec3::ZERO, 100.0), [0, 1, 2]);
        assert_eq!(few.nearest(Vec3::splat(5.0), 1.0), None);
        let no_points = few.updated(&Points::default()).unwrap();
        assert!(no_points.within(Vec3::ZERO, 100.0).is_empty());
    }

    #[test]
    fn rays_meet_faces_but_not_through_their_holes() {
        let cube = PrimitiveShape::Box { size: Vec3::splat(2.0) }.to_mesh().data().unwrap();
        let bvh = FaceBvh::default().updated(cube.view().unwrap()).unwrap();
        let down = |x| Ray::new(Vec3::new(x, 5.0, 0.1), Vec3::NEG_Y);
        let top = bvh.raycast(down(0.5), 100.0).unwrap();
        assert_eq!((cube.faces.name(top.face).as_str(), top.t, top.normal), ("top", 4.0, Vec3::Y));
        assert_eq!(bvh.raycast(down(0.5), 3.0), None, "not that far");
        assert_eq!(bvh.raycast(down(1.5), 100.0), None, "beside it");
        assert_eq!(bvh.overlapping(Aabb::from_center_half(Vec3::ZERO, Vec3::splat(0.5))), [0u32; 0], "inside it");
        assert_eq!(bvh.overlapping(Aabb::from_center_half(Vec3::Y, Vec3::splat(0.5))), [cube.faces.find("top").unwrap()]);

        // A square with a square hole.
        let square = |half: f32, up: bool| {
            let ring = [[-half, -half], [-half, half], [half, half], [half, -half]].map(|[x, z]| Vec3::new(x, 0.0, z));
            if up { ring.to_vec() } else { ring.into_iter().rev().collect() }
        };
        let positions = [square(2.0, true), square(1.0, false)].concat();
        let holed = MeshData::from_loops(positions, &[vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]]]).unwrap();
        let bvh = bvh.updated(holed.view().unwrap()).unwrap();
        assert_eq!(bvh.raycast(down(1.5), 100.0).unwrap().normal, Vec3::Y);
        assert_eq!(bvh.raycast(down(0.5), 100.0), None);

        // Edges without faces have none.
        let (points, edges) = (Points::new(vec![Vec3::ZERO, Vec3::X]), EdgeTopology::from_pairs(&[[0, 1]]));
        let faces = FaceTopology::none(&edges);
        let bvh = bvh.updated(MeshRef::new(&points, &edges, &faces).unwrap()).unwrap();
        assert_eq!(bvh.raycast(down(0.0), 100.0), None);
    }

    #[test]
    fn in_a_file_one_is_asked_for_by_name_alone() {
        let points = Points::new(vec![Vec3::X]);
        let bvh = PointBvh::default().updated(&points).unwrap();
        assert_eq!(serde_json::to_string(&bvh).unwrap(), "{}");
        let read: PointBvh = serde_json::from_str("{}").unwrap();
        assert_eq!(read.updated(&points), Some(bvh));
        assert!(serde_json::from_str::<FaceBvh>("{ \"depth\": 3 }").is_err());
    }
}
