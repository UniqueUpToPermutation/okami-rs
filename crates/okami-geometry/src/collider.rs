//! [`Collider`]: what every collision shape answers (docs/design/collision.md
//! §1), whatever it holds inside: a primitive ([`Convex`]), a triangle mesh
//! ([`crate::TriangleMesh`]), or (step 3) a TLAS of instances of others.
//!
//! **Queries stay in the query's space.** A collider is handed its
//! [`Placement`] (its own space carried into the query's), and answers in
//! the query's space: a nested collider gets its parent's placement times
//! its own. A primitive at the bottom places itself by that whole transform
//! ([`Convex::placed`], exact under any affine transform), so a contact's
//! depth and normal are exact even under uneven scale or shear, which
//! carrying the query down into each collider's space would not keep (a
//! depth isn't preserved by a transform that stretches).
//!
//! What a query asks *with* is always convex: a ray, or a [`Placed`] shape
//! ([`Convex::placed`] by its transform). What a collider *holds* is
//! anything.

use std::collections::HashSet;

use glam::{Mat4, Vec3};

use crate::contact::{Contact, contact, intersects, shape_cast};
use crate::{Aabb, Convex, Placed, QueryStack, Ray};

/// Anything collision queries can be asked of. Every method gets the
/// collider's [`Placement`] and answers in the query's space.
pub trait Collider: Send + Sync {
    /// The box around it, in its own space.
    fn bounds(&self) -> Aabb;

    /// The first hit along `ray` within `max_t` (in lengths of its `dir`).
    fn raycast(&self, placement: &Placement, ray: Ray, max_t: f32, cx: &mut QueryContext) -> Option<Hit>;

    /// Calls `f` with every part `query` overlaps (touching counts), until
    /// it says [`Flow::Stop`]. Returns `Stop` if it was stopped.
    fn overlap(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part) -> Flow,
    ) -> Flow;

    /// Calls `f` with every part `query` touches or goes into, and how to
    /// push the query out of it ([`Contact`]: A is the query, B the part),
    /// until it says [`Flow::Stop`]. Returns `Stop` if it was stopped.
    fn contacts(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part, Contact) -> Flow,
    ) -> Flow;

    /// The first time `query`, moved by `motion · t` for `t` in `0..=max_t`,
    /// touches any part ([`crate::shape_cast`] for each).
    fn shape_cast(
        &self,
        placement: &Placement,
        query: &Placed,
        motion: Vec3,
        max_t: f32,
        cx: &mut QueryContext,
    ) -> Option<Hit>;
}

/// Where a collider is: its own space carried into the query's, and back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    to_query: Mat4,
    from_query: Mat4,
}

impl Placement {
    /// The collider is in the query's space.
    pub const IDENTITY: Self = Self { to_query: Mat4::IDENTITY, from_query: Mat4::IDENTITY };

    /// By `to_query` (any affine transform). `None` if it can't be undone (a
    /// scale of 0, a NaN).
    pub fn new(to_query: Mat4) -> Option<Self> {
        let from_query = to_query.inverse();
        (to_query.is_finite() && from_query.is_finite()).then_some(Self { to_query, from_query })
    }

    /// A collider placed by `inner` inside this one (its space carried into
    /// this one's): this placement times `inner`.
    pub fn then(&self, inner: &Placement) -> Self {
        Self { to_query: self.to_query * inner.to_query, from_query: inner.from_query * self.from_query }
    }

    /// The collider's space carried into the query's.
    pub fn to_query(&self) -> Mat4 {
        self.to_query
    }

    /// The query's space carried into the collider's.
    pub fn from_query(&self) -> Mat4 {
        self.from_query
    }

    /// A normal in the collider's space, in the query's: by the inverse
    /// transpose, so it stays at right angles to its surface.
    pub fn normal_to_query(&self, normal: Vec3) -> Vec3 {
        self.from_query.transpose().transform_vector3(normal).normalize_or_zero()
    }
}

/// Whether a query goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Stop,
}

/// How deep [`Part`]s go: instances in instances in instances.
pub const MAX_PART_DEPTH: usize = 8;

/// What was hit, as the path of ids down to it: a TLAS adds its instance's
/// id (in the sim, an entity). A mesh says which of its triangles, apart from
/// the ids, so [`last`](Self::last) is always what was hit, whatever its
/// shape. A primitive adds nothing. Fixed size: nothing on a query's path
/// allocates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Part {
    ids: [u64; MAX_PART_DEPTH],
    len: u8,
    triangle: Option<u64>,
}

impl Part {
    /// The ids from the outermost down.
    pub fn ids(&self) -> &[u64] {
        &self.ids[..self.len as usize]
    }

    /// The innermost id, if any: whose collider it is (in the sim, the
    /// entity), whichever [triangle](Self::triangle) of it was hit.
    pub fn last(&self) -> Option<u64> {
        self.ids().last().copied()
    }

    /// Which triangle of it, if it's made of them ([`crate::TriangleMesh`],
    /// [`crate::HeightField`]).
    pub fn triangle(&self) -> Option<u64> {
        self.triangle
    }

    /// This path, at triangle `i` of what it leads to.
    pub fn on_triangle(mut self, i: u64) -> Self {
        self.triangle = Some(i);
        self
    }

    /// This path with `id` added at the bottom. Past [`MAX_PART_DEPTH`] the
    /// deepest ids are dropped: the path is cut, the hit is still reported.
    pub fn with(mut self, id: u64) -> Self {
        if (self.len as usize) < MAX_PART_DEPTH {
            self.ids[self.len as usize] = id;
            self.len += 1;
        }
        self
    }
}

/// Which colliders a query sees: a TLAS checks each instance against it
/// (step 3). An instance counts if it shares a bit of `mask` with its own
/// layers, it shares a bit of `layers` with its own mask, and it isn't
/// `exclude`d (a character sweeping its own capsule).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryFilter {
    /// What the query is (instances meet it if their mask shares a bit).
    pub layers: u32,
    /// What the query meets (instances whose layers share a bit).
    pub mask: u32,
    /// An instance's id to leave out.
    pub exclude: Option<u64>,
}

impl Default for QueryFilter {
    fn default() -> Self {
        Self { layers: u32::MAX, mask: u32::MAX, exclude: None }
    }
}

impl QueryFilter {
    /// Whether an instance with these `id`, `layers` and `mask` counts.
    pub fn admits(&self, id: u64, layers: u32, mask: u32) -> bool {
        layers & self.mask != 0 && mask & self.layers != 0 && self.exclude != Some(id)
    }
}

/// What every level of a query shares: the filter, the path down to here,
/// and working memory for tree walks. Kept by the caller between queries,
/// so once its stacks have grown nothing allocates.
#[derive(Clone, Debug, Default)]
pub struct QueryContext {
    pub filter: QueryFilter,
    /// Instances' ids to leave out besides the filter's `exclude`, at any
    /// level of nesting (the sim's kinematic bodies, which it moves and
    /// meets by where they are this step, not by the world's copies).
    pub ignore: HashSet<u64>,
    part: Part,
    /// Spare stacks: each tree walk takes one for as long as it runs (one
    /// per level of nesting at once), and gives it back.
    stacks: Vec<QueryStack>,
}

impl QueryContext {
    pub fn new(filter: QueryFilter) -> Self {
        Self { filter, ..Self::default() }
    }

    /// Whether an instance with these `id`, `layers` and `mask` counts: the
    /// filter admits it and it isn't ignored.
    pub fn admits(&self, id: u64, layers: u32, mask: u32) -> bool {
        self.filter.admits(id, layers, mask) && !self.ignore.contains(&id)
    }

    /// The path down to the collider being asked.
    pub fn part(&self) -> Part {
        self.part
    }

    /// Runs `f` one level down, under `id` (a TLAS's instance).
    pub fn within<R>(&mut self, id: u64, f: impl FnOnce(&mut Self) -> R) -> R {
        let outer = self.part;
        self.part = outer.with(id);
        let r = f(self);
        self.part = outer;
        r
    }

    /// Runs `f` with a stack for a tree walk, taken from the spares and
    /// given back after (so a walk nested inside another gets its own).
    pub fn with_stack<R>(&mut self, f: impl FnOnce(&mut Self, &mut QueryStack) -> R) -> R {
        let mut stack = self.stacks.pop().unwrap_or_default();
        let r = f(self, &mut stack);
        self.stacks.push(stack);
        r
    }
}

/// A ray's or a cast's first hit ([`Collider::raycast`],
/// [`Collider::shape_cast`]), in the query's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// How far along: in lengths of the ray's `dir`, or of the motion.
    pub t: f32,
    /// Where it touches, on the collider's surface.
    pub point: Vec3,
    /// The collider's surface normal there, towards the query (unit
    /// length). Zero for a ray that starts inside.
    pub normal: Vec3,
    pub part: Part,
}

/// A primitive is a collider of one part.
impl Collider for Convex {
    fn bounds(&self) -> Aabb {
        Convex::bounds(self)
    }

    fn raycast(&self, placement: &Placement, ray: Ray, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        // In the primitive's own space a ray keeps its `t`s.
        let hit = Convex::raycast(self, ray.transformed(placement.from_query), max_t)?;
        Some(Hit { t: hit.t, point: ray.at(hit.t), normal: placement.normal_to_query(hit.normal), part: cx.part })
    }

    fn overlap(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part) -> Flow,
    ) -> Flow {
        match self.placed(placement.to_query) {
            Some(shape) if intersects(query, &shape) => f(cx.part),
            _ => Flow::Continue,
        }
    }

    fn contacts(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part, Contact) -> Flow,
    ) -> Flow {
        match self.placed(placement.to_query).and_then(|shape| contact(query, &shape)) {
            Some(c) => f(cx.part, c),
            None => Flow::Continue,
        }
    }

    fn shape_cast(
        &self,
        placement: &Placement,
        query: &Placed,
        motion: Vec3,
        max_t: f32,
        cx: &mut QueryContext,
    ) -> Option<Hit> {
        let shape = self.placed(placement.to_query)?;
        let hit = shape_cast(query, motion, &shape, max_t)?;
        Some(Hit { t: hit.t, point: hit.point, normal: hit.normal, part: cx.part })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    fn sphere(r: f32, at: Vec3) -> Placed {
        Convex::Sphere { radius: r }.placed(Mat4::from_translation(at)).unwrap()
    }

    #[test]
    fn a_placed_primitive_answers_in_the_query_space() {
        let cube = Convex::Cuboid { half_extents: Vec3::splat(0.5) };
        let placement = Placement::new(Mat4::from_rotation_translation(Quat::from_rotation_y(0.3), Vec3::X * 5.0)).unwrap();
        let mut cx = QueryContext::default();
        let hit = Collider::raycast(&cube, &placement, Ray::new(Vec3::new(5.0, 5.0, 0.0), Vec3::NEG_Y), 10.0, &mut cx).unwrap();
        assert!((hit.t - 4.5).abs() < 1e-5 && (hit.normal - Vec3::Y).length() < 1e-5, "{hit:?}");
        assert!((hit.point - Vec3::new(5.0, 0.5, 0.0)).length() < 1e-5);
        assert_eq!(hit.part.ids(), &[] as &[u64]);

        let mut count = 0;
        let flow = cube.overlap(&placement, &sphere(0.3, Vec3::new(5.0, 0.7, 0.0)), &mut cx, &mut |_| {
            count += 1;
            Flow::Continue
        });
        assert_eq!((flow, count), (Flow::Continue, 1));
        let flow = cube.overlap(&placement, &sphere(0.3, Vec3::new(5.0, 0.9, 0.0)), &mut cx, &mut |_| Flow::Stop);
        assert_eq!(flow, Flow::Continue, "apart: never asked");
    }

    #[test]
    fn contacts_are_exact_under_uneven_scale() {
        // A unit cube stretched to 3 tall: its top at y 1.5. A sphere sunk
        // 0.2 into it from above must be pushed up 0.2, not 0.2 scaled.
        let cube = Convex::Cuboid { half_extents: Vec3::splat(0.5) };
        let placement = Placement::new(Mat4::from_scale(Vec3::new(1.0, 3.0, 1.0))).unwrap();
        let mut found = None;
        cube.contacts(&placement, &sphere(0.5, Vec3::new(0.0, 1.8, 0.0)), &mut QueryContext::default(), &mut |_, c| {
            found = Some(c);
            Flow::Continue
        });
        let c = found.unwrap();
        assert!((c.depth - 0.2).abs() < 1e-4 && (c.normal - Vec3::Y).length() < 1e-4, "{c:?}");
    }

    #[test]
    fn a_cast_against_a_placed_primitive() {
        let floor = Convex::Cuboid { half_extents: Vec3::new(10.0, 0.5, 10.0) };
        let placement = Placement::new(Mat4::from_translation(Vec3::new(0.0, -0.5, 0.0))).unwrap();
        let player = Convex::Capsule { half_height: 0.6, radius: 0.3 }.placed(Mat4::from_translation(Vec3::Y * 3.0)).unwrap();
        let hit = floor.shape_cast(&placement, &player, Vec3::NEG_Y * 10.0, 1.0, &mut QueryContext::default()).unwrap();
        assert!((hit.t - 0.21).abs() < 1e-4 && (hit.normal - Vec3::Y).length() < 1e-4, "{hit:?}");
    }

    #[test]
    fn placements_compose_and_parts_grow() {
        let outer = Placement::new(Mat4::from_translation(Vec3::X)).unwrap();
        let inner = Placement::new(Mat4::from_scale(Vec3::splat(2.0))).unwrap();
        let both = outer.then(&inner);
        assert_eq!(both.to_query().transform_point3(Vec3::ONE), Vec3::new(3.0, 2.0, 2.0));
        assert!((both.from_query() * both.to_query()).abs_diff_eq(Mat4::IDENTITY, 1e-6));
        assert_eq!(Placement::new(Mat4::from_scale(Vec3::ZERO)), None);

        let mut cx = QueryContext::default();
        let part = cx.within(7, |cx| cx.within(9, |cx| cx.part()));
        let triangle = part.on_triangle(3);
        assert_eq!((triangle.last(), triangle.triangle()), (Some(9), Some(3)), "a mesh's triangle isn't whose it is");
        assert_eq!((part.triangle(), Part::default().on_triangle(3).last()), (None, None));
        assert_eq!(part.ids(), &[7, 9]);
        assert_eq!(cx.part().ids(), &[] as &[u64], "left as it was");
        let deep = (0..20).fold(Part::default(), |p, i| p.with(i));
        assert_eq!(deep.ids().len(), MAX_PART_DEPTH);
    }

    #[test]
    fn filters_admit_by_layers_mask_and_id() {
        let f = QueryFilter { layers: 0b01, mask: 0b10, exclude: Some(5) };
        assert!(f.admits(1, 0b10, 0b01));
        assert!(!f.admits(1, 0b01, 0b01), "not in the query's mask");
        assert!(!f.admits(1, 0b10, 0b10), "doesn't meet the query's layers");
        assert!(!f.admits(5, 0b10, 0b01), "excluded");
        assert!(QueryFilter::default().admits(5, 1, 1));
    }
}
