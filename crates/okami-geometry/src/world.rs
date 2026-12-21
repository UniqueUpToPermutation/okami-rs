//! The collision world (docs/design/collision.md §4–§6): a TLAS of
//! instances ([`Tlas`], one [`InstanceSet`]), each a shared [`Collider`]
//! under a transform, and [`CollisionWorld`], a set of them that changes only
//! by applying a [`CollisionWorldDelta`], with an [`Owner`] per instance
//! saying who may move it.
//!
//! - **A TLAS is a collider too**, so one can be an instance's collider in
//!   another: a placed scene's world inside the scene's (step 4).
//! - **Shared colliders**: an instance holds an `Arc<dyn Collider>`, so a
//!   hundred rocks share one mesh, and a delta mailed to another workstream
//!   carries the `Arc`, not the geometry.
//! - Plain data, no blocks and no logging: applying a delta reports what it
//!   refused ([`Refusal`]) for the caller to log.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use glam::{Mat4, Vec3};

use crate::collider::{Collider, Flow, Hit, Part, Placement, QueryContext};
use crate::contact::Contact;
use crate::{Aabb, DynamicTree, Placed, ProxyId, Ray};

/// One collider placed in a TLAS.
#[derive(Clone)]
pub struct Instance {
    /// Its id in the set (the sim's: an entity's bits).
    pub id: u64,
    pub collider: Arc<dyn Collider>,
    /// Its space carried into the TLAS's.
    pub placement: Placement,
    /// What it is: queries meet it if their mask shares a bit.
    pub layers: u32,
    /// What it meets: queries whose layers share a bit.
    pub mask: u32,
}

impl fmt::Debug for Instance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Instance")
            .field("id", &self.id)
            .field("bounds", &self.collider.bounds())
            .field("placement", &self.placement)
            .field("layers", &self.layers)
            .field("mask", &self.mask)
            .finish()
    }
}

impl Instance {
    /// Its box in the TLAS's space.
    pub fn world_bounds(&self) -> Aabb {
        self.collider.bounds().transformed(self.placement.to_query()).repaired()
    }
}

/// The changing side of a TLAS, apart from [`Collider`]'s querying side: what
/// [`CollisionWorld`] needs of one. Another TLAS (a grid, a BVH built once
/// for a level) is another implementation.
pub trait InstanceSet: Collider {
    /// Adds `instance`, or replaces the one with its id.
    fn set(&mut self, instance: Instance);
    /// Moves the instance with `id`; false if there's none.
    fn set_placement(&mut self, id: u64, placement: Placement) -> bool;
    fn remove(&mut self, id: u64) -> Option<Instance>;
    fn get(&self, id: u64) -> Option<&Instance>;
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A TLAS on [`DynamicTree`]: each instance's box in its space as a leaf
/// (enlarged, so small moves cost nothing), and each query going on into
/// the instances it reaches, with their placements and under their ids.
#[derive(Clone, Debug, Default)]
pub struct Tlas {
    tree: DynamicTree<u64>,
    instances: HashMap<u64, (ProxyId, Instance)>,
}

impl Tlas {
    pub fn new() -> Self {
        Self::default()
    }

    /// The tree (each leaf's data an instance's id), e.g. to draw it.
    pub fn tree(&self) -> &DynamicTree<u64> {
        &self.tree
    }

    /// Every instance, in no order.
    pub fn instances(&self) -> impl Iterator<Item = &Instance> {
        self.instances.values().map(|(_, i)| i)
    }

    /// The instance with `id` if the query's filter lets it count, and its
    /// placement within `outer`.
    fn admitted(&self, id: u64, outer: &Placement, cx: &QueryContext) -> Option<(&Instance, Placement)> {
        let (_, instance) = self.instances.get(&id)?;
        cx.filter.admits(id, instance.layers, instance.mask).then(|| (instance, outer.then(&instance.placement)))
    }

    /// Every instance whose box may meet `near` (in the query's space),
    /// until `f` says stop. Returns `Stop` if it was stopped.
    fn each_near(
        &self,
        placement: &Placement,
        near: Aabb,
        cx: &mut QueryContext,
        mut f: impl FnMut(&mut QueryContext, &Instance, &Placement) -> Flow,
    ) -> Flow {
        let local = near.transformed(placement.from_query());
        if !local.is_valid() {
            return Flow::Continue;
        }
        cx.with_stack(|cx, stack| {
            let finished = self.tree.query_aabb_while(local, stack, |_, id| match self.admitted(id, placement, cx) {
                Some((instance, inner)) => cx.within(id, |cx| f(cx, instance, &inner)) == Flow::Continue,
                None => true,
            });
            if finished { Flow::Continue } else { Flow::Stop }
        })
    }
}

impl InstanceSet for Tlas {
    fn set(&mut self, instance: Instance) {
        let bounds = instance.world_bounds();
        match self.instances.get_mut(&instance.id) {
            Some((proxy, old)) => {
                self.tree.move_proxy(*proxy, bounds);
                *old = instance;
            }
            None => {
                let proxy = self.tree.insert(bounds, instance.id);
                self.instances.insert(instance.id, (proxy, instance));
            }
        }
    }

    fn set_placement(&mut self, id: u64, placement: Placement) -> bool {
        let Some((proxy, instance)) = self.instances.get_mut(&id) else { return false };
        instance.placement = placement;
        self.tree.move_proxy(*proxy, instance.world_bounds());
        true
    }

    fn remove(&mut self, id: u64) -> Option<Instance> {
        let (proxy, instance) = self.instances.remove(&id)?;
        self.tree.remove(proxy);
        Some(instance)
    }

    fn get(&self, id: u64) -> Option<&Instance> {
        self.instances.get(&id).map(|(_, i)| i)
    }

    fn len(&self) -> usize {
        self.instances.len()
    }
}

impl Collider for Tlas {
    fn bounds(&self) -> Aabb {
        self.tree.root_bounds().unwrap_or_default()
    }

    fn raycast(&self, placement: &Placement, ray: Ray, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        // The tree is walked in the TLAS's space, where the ray keeps its
        // `t`s; each instance is asked in the query's.
        let local = ray.transformed(placement.from_query());
        let mut best: Option<Hit> = None;
        cx.with_stack(|cx, stack| {
            self.tree.query_ray(local, max_t, stack, |_, id| {
                let (instance, inner) = self.admitted(id, placement, cx)?;
                let reach = best.map_or(max_t, |b| b.t);
                let hit = cx.within(id, |cx| instance.collider.raycast(&inner, ray, reach, cx))?;
                if best.is_none_or(|b| hit.t < b.t) {
                    best = Some(hit);
                }
                Some(hit.t)
            })
        });
        best
    }

    fn overlap(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part) -> Flow,
    ) -> Flow {
        self.each_near(placement, query.bounds(), cx, |cx, instance, inner| {
            instance.collider.overlap(inner, query, cx, f)
        })
    }

    fn contacts(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part, Contact) -> Flow,
    ) -> Flow {
        self.each_near(placement, query.bounds(), cx, |cx, instance, inner| {
            instance.collider.contacts(inner, query, cx, f)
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
        let swept = query.bounds().union(query.translated(motion * max_t).bounds());
        let mut best: Option<Hit> = None;
        self.each_near(placement, swept, cx, |cx, instance, inner| {
            let reach = best.map_or(max_t, |b| b.t);
            if let Some(hit) = instance.collider.shape_cast(inner, query, motion, reach, cx)
                && best.is_none_or(|b| hit.t < b.t)
            {
                best = Some(hit);
            }
            Flow::Continue
        });
        best
    }
}

/// Who may move an instance (design §6): the sim (placed by its entity's
/// transform: the level, a kinematic character) or the physics (a dynamic
/// body). Anyone may add, replace or remove one; only its owner moves it,
/// or two sources would fight over one transform every step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    Sim,
    Physics,
}

/// One change to a [`CollisionWorld`].
#[derive(Clone)]
pub enum WorldOp {
    /// Add an instance, or replace its collider, transform, filter and owner.
    Set { id: u64, collider: Arc<dyn Collider>, transform: Mat4, layers: u32, mask: u32, owner: Owner },
    /// Move it (what most ops are). Only from its owner.
    Move { id: u64, transform: Mat4 },
    Remove { id: u64 },
}

impl fmt::Debug for WorldOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorldOp::Set { id, transform, layers, mask, owner, .. } => f
                .debug_struct("Set")
                .field("id", id)
                .field("transform", transform)
                .field("layers", layers)
                .field("mask", mask)
                .field("owner", owner)
                .finish_non_exhaustive(),
            WorldOp::Move { id, transform } => f.debug_struct("Move").field("id", id).field("transform", transform).finish(),
            WorldOp::Remove { id } => f.debug_struct("Remove").field("id", id).finish(),
        }
    }
}

impl WorldOp {
    pub fn id(&self) -> u64 {
        match *self {
            WorldOp::Set { id, .. } | WorldOp::Move { id, .. } | WorldOp::Remove { id } => id,
        }
    }
}

/// What a [`CollisionWorld`] changes by: an ordered list of ops from one
/// sender, applied in order. Cleared keeping its capacity, so a returned
/// one can be refilled. Like every delta in the engine, never skipped: each
/// holds changes no other does.
#[derive(Clone, Debug)]
pub struct CollisionWorldDelta {
    from: Owner,
    ops: Vec<WorldOp>,
}

impl CollisionWorldDelta {
    /// An empty delta from `from` (the sim's, or the physics').
    pub fn new(from: Owner) -> Self {
        Self { from, ops: Vec::new() }
    }

    /// Who sent it: whose moves these are.
    pub fn from(&self) -> Owner {
        self.from
    }

    pub fn ops(&self) -> &[WorldOp] {
        &self.ops
    }

    pub fn len(&self) -> usize {
        self.ops.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    pub fn push(&mut self, op: WorldOp) {
        self.ops.push(op);
    }

    /// [`WorldOp::Set`].
    pub fn set(&mut self, id: u64, collider: Arc<dyn Collider>, transform: Mat4, layers: u32, mask: u32, owner: Owner) {
        self.ops.push(WorldOp::Set { id, collider, transform, layers, mask, owner });
    }

    /// [`WorldOp::Move`].
    pub fn move_to(&mut self, id: u64, transform: Mat4) {
        self.ops.push(WorldOp::Move { id, transform });
    }

    /// [`WorldOp::Remove`].
    pub fn remove(&mut self, id: u64) {
        self.ops.push(WorldOp::Remove { id });
    }

    /// `other`'s ops after this one's, emptying `other`. Refused (false,
    /// nothing moved) if it's from another sender: its moves would count as
    /// this one's.
    pub fn append(&mut self, other: &mut CollisionWorldDelta) -> bool {
        if other.from != self.from {
            return false;
        }
        self.ops.append(&mut other.ops);
        true
    }

    /// Empties it, keeping its capacity.
    pub fn clear(&mut self) {
        self.ops.clear();
    }
}

/// An op [`CollisionWorld::apply`] didn't carry out, for the caller to log.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Refusal {
    pub id: u64,
    pub why: Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// A move by someone other than the instance's owner.
    NotOwner { owner: Owner, by: Owner },
    /// A move or remove of an instance there isn't.
    Missing,
    /// A transform that can't be undone (a scale of 0, a NaN): the instance
    /// is left as it was (a new one isn't added).
    BadTransform,
}

/// A set of instances that changes only by [`CollisionWorld::apply`]: what
/// the sim reads all step long while the next step's changes collect in a
/// delta. Queries go through its [`Collider`] side (or the shorthands here,
/// in the world's own space).
#[derive(Clone, Debug, Default)]
pub struct CollisionWorld<S: InstanceSet = Tlas> {
    set: S,
    owners: HashMap<u64, Owner>,
}

impl<S: InstanceSet> CollisionWorld<S> {
    pub fn new(set: S) -> Self {
        Self { set, owners: HashMap::new() }
    }

    /// The instances.
    pub fn set(&self) -> &S {
        &self.set
    }

    pub fn get(&self, id: u64) -> Option<&Instance> {
        self.set.get(id)
    }

    pub fn owner(&self, id: u64) -> Option<Owner> {
        self.owners.get(&id).copied()
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    /// Carries out `delta`'s ops in order, emptying it (its capacity kept),
    /// and calls `refused` with each it didn't carry out.
    pub fn apply(&mut self, delta: &mut CollisionWorldDelta, mut refused: impl FnMut(Refusal)) {
        let by = delta.from;
        for op in delta.ops.drain(..) {
            let id = op.id();
            let mut refuse = |why| refused(Refusal { id, why });
            match op {
                WorldOp::Set { id, collider, transform, layers, mask, owner } => match Placement::new(transform) {
                    Some(placement) => {
                        self.set.set(Instance { id, collider, placement, layers, mask });
                        self.owners.insert(id, owner);
                    }
                    None => refuse(Refused::BadTransform),
                },
                WorldOp::Move { id, transform } => match (self.owners.get(&id), Placement::new(transform)) {
                    (None, _) => refuse(Refused::Missing),
                    (Some(&owner), _) if owner != by => refuse(Refused::NotOwner { owner, by }),
                    (Some(_), None) => refuse(Refused::BadTransform),
                    (Some(_), Some(placement)) => {
                        self.set.set_placement(id, placement);
                    }
                },
                WorldOp::Remove { id } => {
                    if self.set.remove(id).is_none() {
                        refuse(Refused::Missing);
                    }
                    self.owners.remove(&id);
                }
            }
        }
    }

    /// The first hit along `ray` (in the world's space) within `max_t`.
    pub fn raycast(&self, ray: Ray, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        self.set.raycast(&Placement::IDENTITY, ray, max_t, cx)
    }

    /// Every part `query` overlaps, until `f` says stop.
    pub fn overlap(&self, query: &Placed, cx: &mut QueryContext, mut f: impl FnMut(Part) -> Flow) -> Flow {
        self.set.overlap(&Placement::IDENTITY, query, cx, &mut f)
    }

    /// Whether `query` overlaps anything.
    pub fn any_overlap(&self, query: &Placed, cx: &mut QueryContext) -> bool {
        self.overlap(query, cx, |_| Flow::Stop) == Flow::Stop
    }

    /// Every part `query` touches or goes into, with how to push it out.
    pub fn contacts(&self, query: &Placed, cx: &mut QueryContext, mut f: impl FnMut(Part, Contact) -> Flow) -> Flow {
        self.set.contacts(&Placement::IDENTITY, query, cx, &mut f)
    }

    /// The first time `query`, moved by `motion · t` (`t` in `0..=max_t`),
    /// touches anything.
    pub fn shape_cast(&self, query: &Placed, motion: Vec3, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        self.set.shape_cast(&Placement::IDENTITY, query, motion, max_t, cx)
    }
}

/// A world is a collider too: its set's answers.
impl<S: InstanceSet> Collider for CollisionWorld<S> {
    fn bounds(&self) -> Aabb {
        self.set.bounds()
    }

    fn raycast(&self, placement: &Placement, ray: Ray, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        self.set.raycast(placement, ray, max_t, cx)
    }

    fn overlap(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part) -> Flow,
    ) -> Flow {
        self.set.overlap(placement, query, cx, f)
    }

    fn contacts(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part, Contact) -> Flow,
    ) -> Flow {
        self.set.contacts(placement, query, cx, f)
    }

    fn shape_cast(
        &self,
        placement: &Placement,
        query: &Placed,
        motion: Vec3,
        max_t: f32,
        cx: &mut QueryContext,
    ) -> Option<Hit> {
        self.set.shape_cast(placement, query, motion, max_t, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collider::QueryFilter;
    use crate::{Convex, TriangleMesh};

    fn cube() -> Arc<dyn Collider> {
        Arc::new(Convex::Cuboid { half_extents: Vec3::splat(0.5) })
    }

    fn at(x: f32, y: f32, z: f32) -> Mat4 {
        Mat4::from_translation(Vec3::new(x, y, z))
    }

    fn down(x: f32, z: f32) -> Ray {
        Ray::new(Vec3::new(x, 10.0, z), Vec3::NEG_Y)
    }

    /// Cubes at x 0, 2, 4 (ids 1, 2, 3); 3 on layer 2, the rest on layer 1.
    fn row() -> CollisionWorld {
        let mut world: CollisionWorld = CollisionWorld::default();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        for (id, x) in [(1, 0.0), (2, 2.0), (3, 4.0)] {
            let layers = if id == 3 { 2 } else { 1 };
            delta.set(id, cube(), at(x, 0.0, 0.0), layers, u32::MAX, Owner::Sim);
        }
        world.apply(&mut delta, |r| panic!("{r:?}"));
        assert!(delta.is_empty());
        world
    }

    #[test]
    fn queries_name_the_instance_they_hit() {
        let world = row();
        let mut cx = QueryContext::default();
        let hit = world.raycast(down(2.0, 0.0), 100.0, &mut cx).unwrap();
        assert_eq!((hit.part.ids(), hit.t, hit.normal), (&[2u64][..], 9.5, Vec3::Y));
        // Along the row from the left: the nearest first.
        let hit = world.raycast(Ray::new(Vec3::new(-5.0, 0.0, 0.0), Vec3::X), 100.0, &mut cx).unwrap();
        assert_eq!((hit.part.ids(), hit.t), (&[1u64][..], 4.5));
        assert_eq!(world.raycast(down(1.0, 0.0), 100.0, &mut cx), None, "between two");

        let ball = Convex::Sphere { radius: 0.6 }.placed(at(1.0, 0.0, 0.0)).unwrap();
        let mut ids = Vec::new();
        world.overlap(&ball, &mut cx, |part| {
            ids.push(part.last().unwrap());
            Flow::Continue
        });
        ids.sort();
        assert_eq!(ids, [1, 2]);
        assert!(world.any_overlap(&ball, &mut cx));
    }

    #[test]
    fn filters_leave_out_layers_and_the_excluded() {
        let world = row();
        let mut cx = QueryContext::new(QueryFilter { mask: 1, ..QueryFilter::default() });
        assert_eq!(world.raycast(down(4.0, 0.0), 100.0, &mut cx), None, "3 is on layer 2");
        // Excluding 1, a ray along the row first meets 2.
        let mut cx = QueryContext::new(QueryFilter { exclude: Some(1), ..QueryFilter::default() });
        let hit = world.raycast(Ray::new(Vec3::new(-5.0, 0.0, 0.0), Vec3::X), 100.0, &mut cx).unwrap();
        assert_eq!(hit.part.ids(), &[2]);
    }

    #[test]
    fn a_cast_meets_the_nearest_instance() {
        let world = row();
        let ball = Convex::Sphere { radius: 0.5 }.placed(at(-5.0, 0.0, 0.0)).unwrap();
        let hit = world.shape_cast(&ball, Vec3::X * 20.0, 1.0, &mut QueryContext::default()).unwrap();
        assert_eq!(hit.part.ids(), &[1]);
        assert!((hit.t - 4.0 / 20.0).abs() < 1e-4, "{hit:?}");
    }

    #[test]
    fn one_mesh_shared_by_many_instances() {
        // A ramp: one triangle, placed twice.
        let mesh: Arc<dyn Collider> = Arc::new(
            TriangleMesh::new(vec![Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0)], vec![[0, 1, 2]])
                .unwrap(),
        );
        let mut world: CollisionWorld = CollisionWorld::default();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.set(10, mesh.clone(), at(0.0, 0.0, 0.0), 1, 1, Owner::Sim);
        delta.set(11, mesh.clone(), at(5.0, 2.0, 0.0), 1, 1, Owner::Sim);
        world.apply(&mut delta, |r| panic!("{r:?}"));
        assert_eq!(Arc::strong_count(&mesh), 3, "shared, not copied");
        let mut cx = QueryContext::default();
        let hit = world.raycast(down(5.0, 0.0), 100.0, &mut cx).unwrap();
        assert_eq!((hit.part.ids(), hit.t), (&[11u64, 0][..], 8.0), "the instance, then its triangle");
        let hit = world.raycast(down(0.0, 0.0), 100.0, &mut cx).unwrap();
        assert_eq!(hit.part.ids(), &[10, 0]);
    }

    #[test]
    fn a_tlas_inside_a_tlas_is_placed_by_both() {
        // An inner TLAS with a cube at x 1; placed at x 10, turned 90° about Y
        // (its x becomes −z).
        let mut inner = Tlas::new();
        inner.set(Instance { id: 7, collider: cube(), placement: Placement::new(at(1.0, 0.0, 0.0)).unwrap(), layers: 1, mask: 1 });
        let mut world: CollisionWorld = CollisionWorld::default();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        let turned = Mat4::from_rotation_translation(glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2), Vec3::X * 10.0);
        delta.set(3, Arc::new(inner), turned, 1, 1, Owner::Sim);
        world.apply(&mut delta, |r| panic!("{r:?}"));
        let hit = world.raycast(down(10.0, -1.0), 100.0, &mut QueryContext::default()).unwrap();
        assert_eq!(hit.part.ids(), &[3, 7]);
        assert!((hit.t - 9.5).abs() < 1e-5, "{hit:?}");
        assert_eq!(world.raycast(down(11.0, 0.0), 100.0, &mut QueryContext::default()), None);
    }

    #[test]
    fn ops_apply_in_order() {
        let mut world = row();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.move_to(1, at(0.0, 5.0, 0.0));
        delta.remove(2);
        delta.set(4, cube(), at(8.0, 0.0, 0.0), 1, 1, Owner::Sim);
        delta.move_to(4, at(9.0, 0.0, 0.0));
        delta.remove(3);
        delta.set(3, cube(), at(-3.0, 0.0, 0.0), 1, 1, Owner::Sim); // back, elsewhere
        world.apply(&mut delta, |r| panic!("{r:?}"));
        let mut cx = QueryContext::default();
        let hit = |x: f32, cx: &mut QueryContext| world.raycast(down(x, 0.0), 100.0, cx).map(|h| (h.part.ids()[0], h.t));
        assert_eq!(hit(0.0, &mut cx), Some((1, 4.5)), "moved up 5");
        assert_eq!(hit(2.0, &mut cx), None, "removed");
        assert_eq!(hit(9.0, &mut cx), Some((4, 9.5)), "added, then moved");
        assert_eq!(hit(4.0, &mut cx), None);
        assert_eq!(hit(-3.0, &mut cx), Some((3, 9.5)), "removed and added again");
        assert_eq!(world.len(), 3);
    }

    #[test]
    fn only_an_instance_owner_moves_it() {
        let mut world = row();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.set(9, cube(), at(0.0, 0.0, 9.0), 1, 1, Owner::Physics); // the sim makes a body
        world.apply(&mut delta, |r| panic!("{r:?}"));

        let mut physics = CollisionWorldDelta::new(Owner::Physics);
        physics.move_to(9, at(0.0, 3.0, 9.0)); // its own: fine
        physics.move_to(1, at(0.0, 3.0, 0.0)); // the sim's: refused
        physics.move_to(42, at(0.0, 0.0, 0.0)); // nothing there
        let mut refused = Vec::new();
        world.apply(&mut physics, |r| refused.push(r));
        assert_eq!(
            refused,
            [
                Refusal { id: 1, why: Refused::NotOwner { owner: Owner::Sim, by: Owner::Physics } },
                Refusal { id: 42, why: Refused::Missing }
            ]
        );
        let mut sim = CollisionWorldDelta::new(Owner::Sim);
        sim.move_to(9, at(0.0, 0.0, 0.0)); // the body's: refused
        refused.clear();
        world.apply(&mut sim, |r| refused.push(r));
        assert_eq!(refused, [Refusal { id: 9, why: Refused::NotOwner { owner: Owner::Physics, by: Owner::Sim } }]);
        assert_eq!(world.get(9).unwrap().placement.to_query(), at(0.0, 3.0, 9.0));
        assert_eq!(world.get(1).unwrap().placement.to_query(), at(0.0, 0.0, 0.0));
    }

    #[test]
    fn bad_transforms_change_nothing() {
        let mut world = row();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.move_to(1, Mat4::from_scale(Vec3::ZERO));
        delta.set(5, cube(), Mat4::from_translation(Vec3::NAN), 1, 1, Owner::Sim);
        let mut refused = Vec::new();
        world.apply(&mut delta, |r| refused.push(r.why));
        assert_eq!(refused, [Refused::BadTransform, Refused::BadTransform]);
        assert!(world.get(5).is_none());
        assert_eq!(world.get(1).unwrap().placement.to_query(), at(0.0, 0.0, 0.0));
    }

    #[test]
    fn deltas_append_only_from_one_sender() {
        let mut a = CollisionWorldDelta::new(Owner::Sim);
        let mut b = CollisionWorldDelta::new(Owner::Sim);
        let mut c = CollisionWorldDelta::new(Owner::Physics);
        a.remove(1);
        b.remove(2);
        c.remove(3);
        assert!(a.append(&mut b));
        assert!(!a.append(&mut c));
        assert_eq!((a.ops().iter().map(WorldOp::id).collect::<Vec<_>>(), b.len(), c.len()), (vec![1, 2], 0, 1));
        let capacity = a.ops.capacity();
        a.clear();
        assert_eq!((a.len(), a.ops.capacity()), (0, capacity));
    }

    #[test]
    fn contacts_come_from_every_instance_touched() {
        let world = row();
        // Between cubes 1 and 2, a sphere sinking 0.1 into each side.
        let ball = Convex::Sphere { radius: 0.6 }.placed(at(1.0, 0.0, 0.0)).unwrap();
        let mut found = Vec::new();
        world.contacts(&ball, &mut QueryContext::default(), |part, c| {
            found.push((part.last().unwrap(), c.normal, c.depth));
            Flow::Continue
        });
        found.sort_by_key(|f| f.0);
        assert_eq!(found.len(), 2);
        assert!((found[0].1 - Vec3::X).length() < 1e-4 && (found[0].2 - 0.1).abs() < 1e-4, "{found:?}");
        assert!((found[1].1 - Vec3::NEG_X).length() < 1e-4 && (found[1].2 - 0.1).abs() < 1e-4, "{found:?}");
    }
}
