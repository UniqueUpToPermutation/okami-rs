//! The collision world (docs/design/collision.md §4–§7): one TLAS per scene
//! instance, keyed by the scene's root entity, nested as the scenes are, and
//! changed only by applying a [`CollisionWorldDelta`].
//!
//! - **Everything is named by entity.** A node's id is its entity; a scene
//!   is named by its root entity; a placed scene is a node of the scene
//!   above whose id *is* that root, its collider that scene's TLAS
//!   ([`NodeCollider::Scene`]). A root's own collider (a prefab whose top
//!   entity is solid) is a node of its own scene, under the root's id.
//!   Deltas carry nothing else.
//! - **Only assets are shared.** A primitive is a node's own value; a mesh or
//!   hull asset is an `Arc<dyn Collider>`, shared by every node, scene and
//!   workstream naming it; a scene's TLAS belongs to this world alone and
//!   changes in place, so a door can open in one placed house only.
//! - **Two worlds, one channel.** The sim and the physics each keep a world
//!   of their own and share nothing but assets; they keep in step only by
//!   applying each other's deltas between updates. [`CollisionWorld::apply`]
//!   reads a delta without consuming it, so one can be applied here and
//!   mailed there unchanged.
//! - Plain data, no blocks and no logging: applying reports what it refused
//!   ([`Refusal`]) for the caller to log.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use glam::{Mat4, Vec3};

use crate::collider::{Collider, Flow, Hit, Part, Placement, QueryContext};
use crate::contact::Contact;
use crate::{Aabb, Convex, DynamicTree, Placed, ProxyId, QueryStack, Ray};

/// What a node is.
#[derive(Clone)]
pub enum NodeCollider {
    /// A primitive: the node's own.
    Primitive(Convex),
    /// A mesh or hull asset, shared by everything naming it.
    Asset(Arc<dyn Collider>),
    /// The TLAS of the scene whose root entity is this node (a placed scene
    /// in the scene above): changed by deltas to that scene.
    Scene,
}

impl fmt::Debug for NodeCollider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodeCollider::Primitive(c) => f.debug_tuple("Primitive").field(c).finish(),
            NodeCollider::Asset(a) => f.debug_tuple("Asset").field(&a.bounds()).finish(),
            NodeCollider::Scene => f.write_str("Scene"),
        }
    }
}

/// Who may move a node (design §6): the sim (placed by its entity's
/// transform: the level, a kinematic character) or the physics (a dynamic
/// body). Anyone may set or remove a node; only its owner moves it, or two
/// sources would fight over one transform every step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    Sim,
    Physics,
}

/// One node of a scene's TLAS.
#[derive(Clone, Debug)]
pub struct Node {
    /// Its entity.
    pub id: u64,
    pub collider: NodeCollider,
    /// Its space carried into its scene's (relative to the scene's root).
    pub placement: Placement,
    /// What it is: queries meet it if their mask shares a bit.
    pub layers: u32,
    /// What it meets: queries whose layers share a bit.
    pub mask: u32,
    pub owner: Owner,
}

/// One scene's nodes in a spatial index: the TLAS. [`Tlas`] is one; another
/// (a grid, a BVH built once for a level) would be another implementation.
/// It only keeps nodes and their boxes (which the world computes: a placed
/// scene's box depends on that scene); [`CollisionWorld`] goes on into what
/// they hold. A box of `None` is a node holding nothing (a placed scene
/// with no colliders yet): kept, but never met by a query.
pub trait InstanceSet: Default + Send + Sync {
    /// Adds `node` with its box in the scene's space, or replaces the one
    /// with its id.
    fn set(&mut self, node: Node, bounds: Option<Aabb>);
    /// Moves the node with `id`; false if there's none.
    fn set_placement(&mut self, id: u64, placement: Placement, bounds: Option<Aabb>) -> bool;
    /// The node's box changed (what it holds changed); false if there's none.
    fn set_bounds(&mut self, id: u64, bounds: Option<Aabb>) -> bool;
    fn remove(&mut self, id: u64) -> Option<Node>;
    fn get(&self, id: u64) -> Option<&Node>;
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Around every node, in the scene's space (`None`: nothing in it).
    fn bounds(&self) -> Option<Aabb>;
    /// Every node.
    fn nodes(&self) -> Vec<&Node>;
    /// Every node whose box may meet `aabb`, until `f` returns false;
    /// false if it was stopped.
    fn query_aabb(&self, aabb: Aabb, stack: &mut QueryStack, f: &mut dyn FnMut(&Node) -> bool) -> bool;
    /// The nodes `ray` crosses the boxes of, nearest first as far as it can
    /// tell, each asked by `f` where the ray really meets it (`None`: it
    /// doesn't); nodes beyond the nearest hit so far are skipped.
    fn query_ray(&self, ray: Ray, max_t: f32, stack: &mut QueryStack, f: &mut dyn FnMut(&Node) -> Option<f32>);
}

/// A TLAS on [`DynamicTree`]: each node's box as a leaf, **exact** (no
/// margin, unlike the renderer's culling tree): queries prune as tightly as
/// they can, and a placed scene's box isn't padded again at each level. A
/// move costs a tree update; a node holding nothing has no leaf.
#[derive(Clone, Debug)]
pub struct Tlas {
    tree: DynamicTree<u64>,
    nodes: HashMap<u64, (Option<ProxyId>, Node)>,
}

impl Default for Tlas {
    fn default() -> Self {
        Self { tree: DynamicTree::new().with_margin(0.0, 0.0), nodes: HashMap::new() }
    }
}

/// Puts `id`'s leaf at `bounds`: added, moved, or taken out (`None`).
fn place_leaf(tree: &mut DynamicTree<u64>, proxy: &mut Option<ProxyId>, id: u64, bounds: Option<Aabb>) {
    match (*proxy, bounds) {
        (Some(p), Some(b)) => {
            tree.move_proxy(p, b);
        }
        (None, Some(b)) => *proxy = Some(tree.insert(b, id)),
        (Some(p), None) => {
            tree.remove(p);
            *proxy = None;
        }
        (None, None) => {}
    }
}

impl Tlas {
    /// The tree (each leaf's data a node's id), e.g. to draw it.
    pub fn tree(&self) -> &DynamicTree<u64> {
        &self.tree
    }
}

impl InstanceSet for Tlas {
    fn set(&mut self, node: Node, bounds: Option<Aabb>) {
        let (proxy, old) = self.nodes.entry(node.id).or_insert((None, node.clone()));
        place_leaf(&mut self.tree, proxy, node.id, bounds);
        *old = node;
    }

    fn set_placement(&mut self, id: u64, placement: Placement, bounds: Option<Aabb>) -> bool {
        let Some((proxy, node)) = self.nodes.get_mut(&id) else { return false };
        node.placement = placement;
        place_leaf(&mut self.tree, proxy, id, bounds);
        true
    }

    fn set_bounds(&mut self, id: u64, bounds: Option<Aabb>) -> bool {
        let Some((proxy, _)) = self.nodes.get_mut(&id) else { return false };
        place_leaf(&mut self.tree, proxy, id, bounds);
        true
    }

    fn remove(&mut self, id: u64) -> Option<Node> {
        let (proxy, node) = self.nodes.remove(&id)?;
        if let Some(p) = proxy {
            self.tree.remove(p);
        }
        Some(node)
    }

    fn get(&self, id: u64) -> Option<&Node> {
        self.nodes.get(&id).map(|(_, n)| n)
    }

    fn len(&self) -> usize {
        self.nodes.len()
    }

    fn bounds(&self) -> Option<Aabb> {
        self.tree.root_bounds()
    }

    fn nodes(&self) -> Vec<&Node> {
        self.nodes.values().map(|(_, n)| n).collect()
    }

    fn query_aabb(&self, aabb: Aabb, stack: &mut QueryStack, f: &mut dyn FnMut(&Node) -> bool) -> bool {
        self.tree.query_aabb_while(aabb, stack, |_, id| self.nodes.get(&id).is_none_or(|(_, n)| f(n)))
    }

    fn query_ray(&self, ray: Ray, max_t: f32, stack: &mut QueryStack, f: &mut dyn FnMut(&Node) -> Option<f32>) {
        self.tree.query_ray(ray, max_t, stack, |_, id| f(&self.nodes.get(&id)?.1));
    }
}

/// One change to a [`CollisionWorld`], everything named by entity.
#[derive(Clone, Debug)]
pub enum WorldOp {
    /// A scene's TLAS, empty, for its root entity `root`. Placed in another
    /// scene by a [`WorldOp::Set`] of `root` there with
    /// [`NodeCollider::Scene`]; until then a top scene, where queries start,
    /// placed by a [`WorldOp::Move`] of `root`. If `root` was a node of
    /// another scene, that node goes: set its collider again in its own
    /// scene.
    AddScene { root: u64 },
    /// A scene's TLAS and everything in it: its nodes, the scenes placed in
    /// it, and its node in the scene above.
    RemoveScene { root: u64 },
    /// Adds node `id` to `scene` (by its root entity), or replaces it (moving
    /// it there from another scene if it was in one). With `id == scene`,
    /// the root's own collider, relative to itself. A scene's root can't be
    /// an ordinary node of another scene: only that scene's node there.
    Set {
        scene: u64,
        id: u64,
        collider: NodeCollider,
        /// Relative to the scene's root.
        transform: Mat4,
        layers: u32,
        mask: u32,
        owner: Owner,
    },
    /// Moves node `id` (relative to its scene's root). Only from its owner.
    /// A top scene's root: where that scene is in the world. (A root's own
    /// collider moves with it; a `Set` changes where it is on it.)
    Move { id: u64, transform: Mat4 },
    /// Removes node `id`; a scene's root: its own collider. A placed scene
    /// leaves the scene above only by a `RemoveScene`, or a `Set` placing it
    /// elsewhere.
    Remove { id: u64 },
}

impl WorldOp {
    /// The entity it's about.
    pub fn id(&self) -> u64 {
        match *self {
            WorldOp::AddScene { root } | WorldOp::RemoveScene { root } => root,
            WorldOp::Set { id, .. } | WorldOp::Move { id, .. } | WorldOp::Remove { id } => id,
        }
    }
}

/// What a [`CollisionWorld`] changes by: an ordered list of ops from one
/// sender. Self-contained (primitives by value, assets by their shared
/// handle, everything else by entity), so the same delta applies to the
/// sim's world and the physics' alike. Like every delta in the engine, never
/// skipped: each holds changes no other does.
#[derive(Clone, Debug)]
pub struct CollisionWorldDelta {
    from: Owner,
    ops: Vec<WorldOp>,
}

/// An empty delta from the sim (what a block's output starts as).
impl Default for CollisionWorldDelta {
    fn default() -> Self {
        Self::new(Owner::Sim)
    }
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

    /// [`WorldOp::AddScene`].
    pub fn add_scene(&mut self, root: u64) {
        self.ops.push(WorldOp::AddScene { root });
    }

    /// [`WorldOp::RemoveScene`].
    pub fn remove_scene(&mut self, root: u64) {
        self.ops.push(WorldOp::RemoveScene { root });
    }

    /// [`WorldOp::Set`].
    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        scene: u64,
        id: u64,
        collider: NodeCollider,
        transform: Mat4,
        layers: u32,
        mask: u32,
        owner: Owner,
    ) {
        self.ops.push(WorldOp::Set { scene, id, collider, transform, layers, mask, owner });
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
    /// The entity it was about.
    pub id: u64,
    pub why: Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// A move by someone other than the node's owner.
    NotOwner { owner: Owner, by: Owner },
    /// A move or remove of a node there isn't.
    Missing,
    /// A scene there isn't: the one a `Set` puts a node in, or the one a
    /// [`NodeCollider::Scene`] node would place.
    MissingScene,
    /// An `AddScene` for a root that has one.
    SceneExists,
    /// A placed scene that would hold itself (directly or further down).
    Cycle,
    /// A transform that can't be undone (a scale of 0, a NaN): nothing
    /// changes.
    BadTransform,
    /// An ordinary node `Set` for a scene's root in another scene: its own
    /// collider goes in its own scene.
    SceneRoot,
}

/// One scene's TLAS, and where it is if it's a top scene (placed in
/// another, its node there says).
#[derive(Clone, Debug)]
struct Scene<S> {
    set: S,
    top: Placement,
}

impl<S: Default> Default for Scene<S> {
    fn default() -> Self {
        Self { set: S::default(), top: Placement::IDENTITY }
    }
}

/// The scenes' TLASes, by root entity, and which scene each node is in:
/// what a workstream reads all step long while the next step's changes
/// collect in a delta. Queries start at the top scenes (those not placed in
/// another); each scene is a [`Collider`] too ([`CollisionWorld::scene`]).
#[derive(Clone, Debug)]
pub struct CollisionWorld<S: InstanceSet = Tlas> {
    scenes: HashMap<u64, Scene<S>>,
    /// Each node's scene (a placed scene's root: the scene it's placed in).
    scene_of: HashMap<u64, u64>,
    /// Scenes whose box may have changed during an apply.
    dirty: HashSet<u64>,
}

impl<S: InstanceSet> Default for CollisionWorld<S> {
    fn default() -> Self {
        Self { scenes: HashMap::new(), scene_of: HashMap::new(), dirty: HashSet::new() }
    }
}

impl<S: InstanceSet> CollisionWorld<S> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Node `id`, if it's in a scene: a placed scene's root, its node in the
    /// scene above; a top scene's root, its own collider.
    pub fn node(&self, id: u64) -> Option<&Node> {
        match self.scene_of.get(&id) {
            Some(scene) => self.scenes.get(scene)?.set.get(id),
            None => self.scenes.get(&id)?.set.get(id),
        }
    }

    /// Node `id` of scene `scene` (`id == scene`: the root's own collider).
    pub fn node_in(&self, scene: u64, id: u64) -> Option<&Node> {
        self.scenes.get(&scene)?.set.get(id)
    }

    /// Where top scene `root` is in the world (`None`: no such scene, or
    /// it's placed in another).
    pub fn top_placement(&self, root: u64) -> Option<&Placement> {
        if self.scene_of.contains_key(&root) {
            return None;
        }
        self.scenes.get(&root).map(|s| &s.top)
    }

    /// The scene node `id` is in (by root entity).
    pub fn scene_of(&self, id: u64) -> Option<u64> {
        self.scene_of.get(&id).copied()
    }

    /// Whether `root` has a scene here.
    pub fn has_scene(&self, root: u64) -> bool {
        self.scenes.contains_key(&root)
    }

    /// Scene `root`'s TLAS.
    pub fn scene_set(&self, root: u64) -> Option<&S> {
        self.scenes.get(&root).map(|s| &s.set)
    }

    /// Scene `root` as a collider (in its own space: a placement relative to
    /// its root).
    pub fn scene(&self, root: u64) -> Option<SceneRef<'_, S>> {
        self.scenes.contains_key(&root).then_some(SceneRef { world: self, root })
    }

    /// Every scene, by its root entity.
    pub fn scenes(&self) -> impl Iterator<Item = u64> + '_ {
        self.scenes.keys().copied()
    }

    /// Scene `root`'s space carried into the world's: its top scene's
    /// placement, then each placed scene's node down to it.
    pub fn scene_to_world(&self, root: u64) -> Option<Mat4> {
        let mut to_world = Mat4::IDENTITY;
        let mut at = root;
        for _ in 0..=self.scenes.len() {
            match self.scene_of.get(&at) {
                Some(&above) => {
                    to_world = self.scenes.get(&above)?.set.get(at)?.placement.to_query() * to_world;
                    at = above;
                }
                None => return Some(self.scenes.get(&at)?.top.to_query() * to_world),
            }
        }
        None // a cycle: Set refuses those
    }

    /// The scenes not placed in another: where queries start.
    pub fn top_scenes(&self) -> impl Iterator<Item = u64> + '_ {
        self.scenes.keys().copied().filter(|root| !self.scene_of.contains_key(root))
    }

    /// How many nodes, in every scene (a placed scene's node above counted).
    pub fn len(&self) -> usize {
        self.scenes.values().map(|s| s.set.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.scenes.values().all(|s| s.set.is_empty())
    }

    /// Carries out `delta`'s ops in order, then refits every placed scene
    /// whose box changed in the scene above it (innermost first), and calls
    /// `refused` with each op it didn't carry out. The delta is only read:
    /// the same one can be applied to another world.
    pub fn apply(&mut self, delta: &CollisionWorldDelta, mut refused: impl FnMut(Refusal)) {
        let by = delta.from;
        for op in &delta.ops {
            let id = op.id();
            if let Err(why) = self.apply_op(op, by) {
                refused(Refusal { id, why });
            }
        }
        self.refit();
    }

    fn apply_op(&mut self, op: &WorldOp, by: Owner) -> Result<(), Refused> {
        match op {
            &WorldOp::AddScene { root } => {
                if self.scenes.contains_key(&root) {
                    return Err(Refused::SceneExists);
                }
                // An ordinary node until now: gone (its collider is set
                // again in its own scene).
                if let Some(old) = self.scene_of.remove(&root) {
                    self.scenes.get_mut(&old).map(|s| s.set.remove(root));
                    self.dirty.insert(old);
                }
                self.scenes.insert(root, Scene::default());
                Ok(())
            }
            &WorldOp::RemoveScene { root } => {
                if !self.scenes.contains_key(&root) {
                    return Err(Refused::MissingScene);
                }
                self.remove_scene(root);
                Ok(())
            }
            WorldOp::Set { scene, id, collider, transform, layers, mask, owner } => {
                let (scene, id) = (*scene, *id);
                let placement = Placement::new(*transform).ok_or(Refused::BadTransform)?;
                if !self.scenes.contains_key(&scene) {
                    return Err(Refused::MissingScene);
                }
                if let NodeCollider::Scene = collider {
                    if !self.scenes.contains_key(&id) {
                        return Err(Refused::MissingScene);
                    }
                    // Placing scene `id` in `scene` must not put it inside
                    // itself: `scene` mustn't be `id` or anywhere under it.
                    if self.chain(scene).any(|s| s == id) {
                        return Err(Refused::Cycle);
                    }
                } else if id == scene {
                    // The root's own collider, in its own scene.
                    let node = Node {
                        id,
                        collider: collider.clone(),
                        placement,
                        layers: *layers,
                        mask: *mask,
                        owner: *owner,
                    };
                    let bounds = self.node_bounds(&node);
                    if let Some(s) = self.scenes.get_mut(&scene) {
                        s.set.set(node, bounds);
                    }
                    self.dirty.insert(scene);
                    return Ok(());
                } else if self.scenes.contains_key(&id) {
                    return Err(Refused::SceneRoot);
                }
                // Moving to another scene: out of the old one first.
                if let Some(&old) = self.scene_of.get(&id)
                    && old != scene
                {
                    self.scenes.get_mut(&old).map(|s| s.set.remove(id));
                    self.dirty.insert(old);
                }
                let node = Node {
                    id,
                    collider: collider.clone(),
                    placement,
                    layers: *layers,
                    mask: *mask,
                    owner: *owner,
                };
                let bounds = self.node_bounds(&node);
                if let Some(s) = self.scenes.get_mut(&scene) {
                    s.set.set(node, bounds);
                }
                self.scene_of.insert(id, scene);
                self.dirty.insert(scene);
                Ok(())
            }
            &WorldOp::Move { id, transform } => {
                let Some(&scene) = self.scene_of.get(&id) else {
                    // A top scene's root: where the scene is.
                    let top = self.scenes.get_mut(&id).ok_or(Refused::Missing)?;
                    top.top = Placement::new(transform).ok_or(Refused::BadTransform)?;
                    return Ok(());
                };
                let node = self.scenes.get(&scene).and_then(|s| s.set.get(id)).ok_or(Refused::Missing)?;
                if node.owner != by {
                    return Err(Refused::NotOwner { owner: node.owner, by });
                }
                let placement = Placement::new(transform).ok_or(Refused::BadTransform)?;
                let bounds = self.collider_bounds(id, &node.collider).map(|b| b.transformed(placement.to_query()).repaired());
                if let Some(s) = self.scenes.get_mut(&scene) {
                    s.set.set_placement(id, placement, bounds);
                }
                self.dirty.insert(scene);
                Ok(())
            }
            &WorldOp::Remove { id } => {
                if let Some(own) = self.scenes.get_mut(&id) {
                    // A scene's root: its own collider.
                    own.set.remove(id).ok_or(Refused::Missing)?;
                    self.dirty.insert(id);
                    return Ok(());
                }
                let scene = self.scene_of.remove(&id).ok_or(Refused::Missing)?;
                let node = self.scenes.get_mut(&scene).and_then(|s| s.set.remove(id));
                self.dirty.insert(scene);
                node.map(|_| ()).ok_or(Refused::Missing)
            }
        }
    }

    /// Scene `root` and everything in it, and its node above.
    fn remove_scene(&mut self, root: u64) {
        let Some(scene) = self.scenes.remove(&root) else { return };
        for node in scene.set.nodes() {
            if node.id == root {
                continue; // its own collider
            }
            self.scene_of.remove(&node.id);
            if let NodeCollider::Scene = node.collider {
                self.remove_scene(node.id);
            }
        }
        if let Some(above) = self.scene_of.remove(&root) {
            self.scenes.get_mut(&above).map(|s| s.set.remove(root));
            self.dirty.insert(above);
        }
        self.dirty.remove(&root);
    }

    /// `scene`, then the scene it's placed in, and so on to the top.
    fn chain(&self, scene: u64) -> impl Iterator<Item = u64> + '_ {
        let mut next = Some(scene);
        let mut steps = 0;
        std::iter::from_fn(move || {
            let here = next?;
            steps += 1;
            // A cycle can't be made (Set refuses one); the count is a guard.
            next = if steps > self.scenes.len() { None } else { self.scene_of.get(&here).copied() };
            Some(here)
        })
    }

    /// What a node holds, as a box in its own space (`None`: a placed scene
    /// with nothing in it).
    fn collider_bounds(&self, id: u64, collider: &NodeCollider) -> Option<Aabb> {
        match collider {
            NodeCollider::Primitive(c) => Some(c.bounds()),
            NodeCollider::Asset(a) => Some(a.bounds()),
            NodeCollider::Scene => self.scenes.get(&id).and_then(|s| s.set.bounds()),
        }
    }

    /// A node's box in its scene's space.
    fn node_bounds(&self, node: &Node) -> Option<Aabb> {
        self.collider_bounds(node.id, &node.collider).map(|b| b.transformed(node.placement.to_query()).repaired())
    }

    /// Each changed placed scene's box, again, in the scene above, innermost
    /// first (a scene's box depends on what's placed in it).
    fn refit(&mut self) {
        let dirty = std::mem::take(&mut self.dirty);
        let mut order: Vec<(usize, u64)> = dirty.iter().map(|&root| (self.chain(root).count(), root)).collect();
        // Hand the set back emptied, keeping its capacity.
        self.dirty = dirty;
        self.dirty.clear();
        // Deepest first; a scene dirtied by its child's refit goes after it.
        order.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut done = HashSet::new();
        let mut i = 0;
        while i < order.len() {
            let (depth, root) = order[i];
            i += 1;
            if !done.insert(root) {
                continue;
            }
            let Some(&above) = self.scene_of.get(&root) else { continue };
            let Some(node) = self.scenes.get(&above).and_then(|s| s.set.get(root)) else { continue };
            let bounds = self.node_bounds(node);
            if let Some(s) = self.scenes.get_mut(&above) {
                s.set.set_bounds(root, bounds);
            }
            // The scene above: after every scene as deep as this one.
            let at = order[i..].iter().position(|&(d, _)| d < depth).map_or(order.len(), |p| p + i);
            order.insert(at, (depth - 1, above));
        }
    }

    /// The world's queries limited to the top scene `root` (`None`: every
    /// top scene, as the world's own queries). A world holds several
    /// scenes side by side, often in the same place (the scene editor's
    /// tabs): a body in one meets only its own scene's colliders.
    pub fn within(&self, root: Option<u64>) -> Within<'_, S> {
        Within { world: self, root }
    }

    /// The top scene node `id` is in (it, if it's a top scene's root): the
    /// scene its scene is placed in, and so on up. `None`: in no scene.
    pub fn top_scene_of(&self, id: u64) -> Option<u64> {
        let mut at = if self.scenes.contains_key(&id) && !self.scene_of.contains_key(&id) {
            return Some(id);
        } else {
            self.scene_of(id)?
        };
        for _ in 0..=self.scenes.len() {
            match self.scene_of(at) {
                Some(above) => at = above,
                None => return Some(at),
            }
        }
        None // a cycle: Set refuses those
    }

    /// The first hit along `ray` (in the world's space) within `max_t`, in
    /// any top scene.
    pub fn raycast(&self, ray: Ray, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        self.within(None).raycast(ray, max_t, cx)
    }

    /// Every part `query` overlaps, until `f` says stop.
    pub fn overlap(&self, query: &Placed, cx: &mut QueryContext, f: impl FnMut(Part) -> Flow) -> Flow {
        self.within(None).overlap(query, cx, f)
    }

    /// Whether `query` overlaps anything.
    pub fn any_overlap(&self, query: &Placed, cx: &mut QueryContext) -> bool {
        self.within(None).any_overlap(query, cx)
    }

    /// Every part `query` touches or goes into, with how to push it out.
    pub fn contacts(&self, query: &Placed, cx: &mut QueryContext, f: impl FnMut(Part, Contact) -> Flow) -> Flow {
        self.within(None).contacts(query, cx, f)
    }

    /// The first time `query`, moved by `motion · t` (`t` in `0..=max_t`),
    /// touches anything.
    pub fn shape_cast(&self, query: &Placed, motion: Vec3, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        self.within(None).shape_cast(query, motion, max_t, cx)
    }
}

/// A [`CollisionWorld`]'s queries in one top scene, or in all
/// ([`CollisionWorld::within`]); everything in the world's space.
pub struct Within<'a, S: InstanceSet = Tlas> {
    world: &'a CollisionWorld<S>,
    root: Option<u64>,
}

// By hand: a derive would ask `S: Copy`, and only a reference is copied.
impl<S: InstanceSet> Clone for Within<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: InstanceSet> Copy for Within<'_, S> {}

/// The whole world's queries.
impl<'a, S: InstanceSet> From<&'a CollisionWorld<S>> for Within<'a, S> {
    fn from(world: &'a CollisionWorld<S>) -> Self {
        world.within(None)
    }
}

impl<'a, S: InstanceSet> Within<'a, S> {
    /// The world it asks.
    pub fn world(&self) -> &'a CollisionWorld<S> {
        self.world
    }

    /// The top scene it's limited to (`None`: all).
    pub fn root(&self) -> Option<u64> {
        self.root
    }

    /// The top scenes asked, each with where it is.
    fn tops(&self) -> impl Iterator<Item = (SceneRef<'a, S>, &'a Placement)> + 'a {
        let (world, only) = (self.world, self.root);
        world
            .top_scenes()
            .filter(move |&root| only.is_none_or(|r| r == root))
            .map(move |root| (SceneRef { world, root }, &world.scenes[&root].top))
    }

    /// The first hit along `ray` within `max_t`.
    pub fn raycast(&self, ray: Ray, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        for (scene, top) in self.tops() {
            let reach = best.map_or(max_t, |b| b.t);
            if let Some(hit) = scene.raycast(top, ray, reach, cx)
                && best.is_none_or(|b| hit.t < b.t)
            {
                best = Some(hit);
            }
        }
        best
    }

    /// Every part `query` overlaps, until `f` says stop.
    pub fn overlap(&self, query: &Placed, cx: &mut QueryContext, mut f: impl FnMut(Part) -> Flow) -> Flow {
        for (scene, top) in self.tops() {
            if scene.overlap(top, query, cx, &mut f) == Flow::Stop {
                return Flow::Stop;
            }
        }
        Flow::Continue
    }

    /// Whether `query` overlaps anything.
    pub fn any_overlap(&self, query: &Placed, cx: &mut QueryContext) -> bool {
        self.overlap(query, cx, |_| Flow::Stop) == Flow::Stop
    }

    /// Every part `query` touches or goes into, with how to push it out.
    pub fn contacts(&self, query: &Placed, cx: &mut QueryContext, mut f: impl FnMut(Part, Contact) -> Flow) -> Flow {
        for (scene, top) in self.tops() {
            if scene.contacts(top, query, cx, &mut f) == Flow::Stop {
                return Flow::Stop;
            }
        }
        Flow::Continue
    }

    /// The first time `query`, moved by `motion · t` (`t` in `0..=max_t`),
    /// touches anything.
    pub fn shape_cast(&self, query: &Placed, motion: Vec3, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        for (scene, top) in self.tops() {
            let reach = best.map_or(max_t, |b| b.t);
            if let Some(hit) = scene.shape_cast(top, query, motion, reach, cx)
                && best.is_none_or(|b| comes_first(&hit, &b))
            {
                best = Some(hit);
            }
        }
        best
    }
}

/// One scene of a [`CollisionWorld`] as a [`Collider`]: its TLAS, each node
/// asked under its id with its placement added, a placed scene's node going
/// on into that scene.
#[derive(Clone, Copy)]
pub struct SceneRef<'a, S: InstanceSet = Tlas> {
    world: &'a CollisionWorld<S>,
    root: u64,
}

impl<S: InstanceSet> SceneRef<'_, S> {
    fn set(&self) -> Option<&S> {
        self.world.scenes.get(&self.root).map(|s| &s.set)
    }

    /// `f` with what `node` holds, as a collider.
    fn with_collider<R>(&self, node: &Node, f: impl FnOnce(&dyn Collider) -> R) -> R {
        match &node.collider {
            NodeCollider::Primitive(c) => f(c),
            NodeCollider::Asset(a) => f(a.as_ref()),
            NodeCollider::Scene => f(&SceneRef { world: self.world, root: node.id }),
        }
    }

    /// `f` with `node`'s id added to the path, except a placed scene's own
    /// collider, whose root ends the path already (a top scene's starts it).
    fn within<R>(&self, cx: &mut QueryContext, node: &Node, f: impl FnOnce(&mut QueryContext) -> R) -> R {
        if node.id == self.root && cx.part().last() == Some(self.root) { f(cx) } else { cx.within(node.id, f) }
    }

    /// Every admitted node whose box may meet `near` (in the query's space),
    /// until `f` says stop.
    fn each_near(
        &self,
        placement: &Placement,
        near: Aabb,
        cx: &mut QueryContext,
        mut f: impl FnMut(&mut QueryContext, &dyn Collider, &Placement) -> Flow,
    ) -> Flow {
        let Some(set) = self.set() else { return Flow::Continue };
        let local = near.transformed(placement.from_query());
        if !local.is_valid() {
            return Flow::Continue;
        }
        cx.with_stack(|cx, stack| {
            let finished = set.query_aabb(local, stack, &mut |node| {
                if !cx.admits(node.id, node.layers, node.mask) {
                    return true;
                }
                let inner = placement.then(&node.placement);
                self.within(cx, node, |cx| self.with_collider(node, |c| f(cx, c, &inner))) == Flow::Continue
            });
            if finished { Flow::Continue } else { Flow::Stop }
        })
    }
}

impl<S: InstanceSet> Collider for SceneRef<'_, S> {
    fn bounds(&self) -> Aabb {
        self.set().and_then(|s| s.bounds()).unwrap_or_default()
    }

    fn raycast(&self, placement: &Placement, ray: Ray, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        let set = self.set()?;
        // The tree is walked in the scene's space, where the ray keeps its
        // `t`s; each node is asked in the query's.
        let local = ray.transformed(placement.from_query());
        let mut best: Option<Hit> = None;
        cx.with_stack(|cx, stack| {
            set.query_ray(local, max_t, stack, &mut |node| {
                if !cx.admits(node.id, node.layers, node.mask) {
                    return None;
                }
                let inner = placement.then(&node.placement);
                let reach = best.map_or(max_t, |b| b.t);
                let hit = self.within(cx, node, |cx| self.with_collider(node, |c| c.raycast(&inner, ray, reach, cx)))?;
                if best.is_none_or(|b| hit.t < b.t) {
                    best = Some(hit);
                }
                Some(hit.t)
            });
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
        self.each_near(placement, query.bounds(), cx, |cx, c, inner| c.overlap(inner, query, cx, f))
    }

    fn contacts(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part, Contact) -> Flow,
    ) -> Flow {
        self.each_near(placement, query.bounds(), cx, |cx, c, inner| c.contacts(inner, query, cx, f))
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
        self.each_near(placement, swept, cx, |cx, c, inner| {
            let reach = best.map_or(max_t, |b| b.t);
            if let Some(hit) = c.shape_cast(inner, query, motion, reach, cx)
                && best.is_none_or(|b| comes_first(&hit, &b))
            {
                best = Some(hit);
            }
            Flow::Continue
        });
        best
    }
}

/// Whether a cast meets `a` before `b`. At the same distance (two tiles of a wall), the one
/// with the lower ids: not whichever the tree has first, which depends on how it came to be, so
/// steps played again would touch something else.
fn comes_first(a: &Hit, b: &Hit) -> bool {
    a.t < b.t || (a.t == b.t && a.part.ids() < b.part.ids())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collider::QueryFilter;
    use crate::TriangleMesh;

    const LEVEL: u64 = 100;

    fn cube() -> NodeCollider {
        NodeCollider::Primitive(Convex::Cuboid { half_extents: Vec3::splat(0.5) })
    }

    fn at(x: f32, y: f32, z: f32) -> Mat4 {
        Mat4::from_translation(Vec3::new(x, y, z))
    }

    fn down(x: f32, z: f32) -> Ray {
        Ray::new(Vec3::new(x, 10.0, z), Vec3::NEG_Y)
    }

    fn apply(world: &mut CollisionWorld, delta: &CollisionWorldDelta) {
        world.apply(delta, |r| panic!("{r:?}"));
    }

    fn ids(hit: Option<Hit>) -> Option<Vec<u64>> {
        hit.map(|h| h.part.ids().to_vec())
    }

    /// The level (root 100): cubes at x 0, 2, 4 (entities 1, 2, 3); 3 on
    /// layer 2, the rest on layer 1.
    fn row() -> CollisionWorld {
        let mut world = CollisionWorld::new();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.add_scene(LEVEL);
        for (id, x) in [(1, 0.0), (2, 2.0), (3, 4.0)] {
            delta.set(LEVEL, id, cube(), at(x, 0.0, 0.0), if id == 3 { 2 } else { 1 }, u32::MAX, Owner::Sim);
        }
        apply(&mut world, &delta);
        world
    }

    /// A house (root `root`, its door entity `door` at x 1 in it), placed in
    /// the level by `transform`.
    fn place_house(world: &mut CollisionWorld, root: u64, door: u64, transform: Mat4) {
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.add_scene(root);
        delta.set(root, door, cube(), at(1.0, 0.0, 0.0), 1, 1, Owner::Sim);
        delta.set(LEVEL, root, NodeCollider::Scene, transform, 1, 1, Owner::Sim);
        apply(world, &delta);
    }

    /// Two flush tiles met at once: the same one, in whatever order they came.
    #[test]
    fn a_tie_goes_to_the_lower_id() {
        let ball = Convex::Sphere { radius: 0.25 }.placed(at(-3.0, 0.5, 0.0)).unwrap();
        for order in [[(1, 0.0), (2, 1.0)], [(2, 1.0), (1, 0.0)], [(1, 1.0), (2, 0.0)], [(2, 0.0), (1, 1.0)]] {
            let mut world = CollisionWorld::new();
            let mut delta = CollisionWorldDelta::new(Owner::Sim);
            delta.add_scene(LEVEL);
            apply(&mut world, &delta);
            for (id, y) in order {
                let mut delta = CollisionWorldDelta::new(Owner::Sim);
                delta.set(LEVEL, id, cube(), at(0.0, y, 0.0), 1, u32::MAX, Owner::Sim);
                apply(&mut world, &delta);
            }
            let hit = world.shape_cast(&ball, Vec3::X * 5.0, 1.0, &mut QueryContext::default());
            assert_eq!(ids(hit), Some(vec![1]), "{order:?}");
        }
    }

    #[test]
    fn queries_name_the_entity_they_hit() {
        let world = row();
        let mut cx = QueryContext::default();
        let hit = world.raycast(down(2.0, 0.0), 100.0, &mut cx).unwrap();
        assert_eq!((hit.part.ids(), hit.t, hit.normal), (&[2u64][..], 9.5, Vec3::Y));
        let along = Ray::new(Vec3::new(-5.0, 0.0, 0.0), Vec3::X);
        assert_eq!(ids(world.raycast(along, 100.0, &mut cx)), Some(vec![1]), "the nearest first");
        assert_eq!(world.raycast(down(1.0, 0.0), 100.0, &mut cx), None, "between two");

        let ball = Convex::Sphere { radius: 0.6 }.placed(at(1.0, 0.0, 0.0)).unwrap();
        let mut seen = Vec::new();
        world.overlap(&ball, &mut cx, |part| {
            seen.push(part.last().unwrap());
            Flow::Continue
        });
        seen.sort();
        assert_eq!(seen, [1, 2]);
        assert!(world.any_overlap(&ball, &mut cx));
    }

    #[test]
    fn filters_leave_out_layers_and_the_excluded() {
        let world = row();
        let mut cx = QueryContext::new(QueryFilter { mask: 1, ..QueryFilter::default() });
        assert_eq!(world.raycast(down(4.0, 0.0), 100.0, &mut cx), None, "3 is on layer 2");
        let mut cx = QueryContext::new(QueryFilter { exclude: Some(1), ..QueryFilter::default() });
        let along = Ray::new(Vec3::new(-5.0, 0.0, 0.0), Vec3::X);
        assert_eq!(ids(world.raycast(along, 100.0, &mut cx)), Some(vec![2]));
        cx.ignore.insert(2);
        assert_eq!(ids(world.raycast(along, 100.0, &mut cx)), Some(vec![3]), "1 excluded, 2 ignored");
    }

    #[test]
    fn a_cast_meets_the_nearest_node_and_contacts_come_from_each() {
        let world = row();
        let mut cx = QueryContext::default();
        let ball = Convex::Sphere { radius: 0.5 }.placed(at(-5.0, 0.0, 0.0)).unwrap();
        let hit = world.shape_cast(&ball, Vec3::X * 20.0, 1.0, &mut cx).unwrap();
        assert_eq!(hit.part.ids(), &[1]);
        assert!((hit.t - 4.0 / 20.0).abs() < 1e-4, "{hit:?}");

        // Between cubes 1 and 2, a sphere sunk 0.1 into each.
        let ball = Convex::Sphere { radius: 0.6 }.placed(at(1.0, 0.0, 0.0)).unwrap();
        let mut found = Vec::new();
        world.contacts(&ball, &mut cx, |part, c| {
            found.push((part.last().unwrap(), c.normal, c.depth));
            Flow::Continue
        });
        found.sort_by_key(|f| f.0);
        assert_eq!(found.len(), 2);
        assert!((found[0].1 - Vec3::X).length() < 1e-4 && (found[0].2 - 0.1).abs() < 1e-4, "{found:?}");
        assert!((found[1].1 - Vec3::NEG_X).length() < 1e-4 && (found[1].2 - 0.1).abs() < 1e-4, "{found:?}");
    }

    #[test]
    fn a_placed_scene_is_a_node_of_the_scene_above() {
        let mut world = row();
        // At x 10, turned 90° about Y: the house's x is the level's −z.
        let turned = Mat4::from_rotation_translation(glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2), Vec3::X * 10.0);
        place_house(&mut world, 200, 201, turned);
        let hit = world.raycast(down(10.0, -1.0), 100.0, &mut QueryContext::default()).unwrap();
        assert_eq!(hit.part.ids(), &[200, 201], "the placed scene's root, then its door");
        assert!((hit.t - 9.5).abs() < 1e-5, "{hit:?}");
        assert_eq!(world.top_scenes().collect::<Vec<_>>(), [LEVEL]);
        assert_eq!((world.scene_of(201), world.scene_of(200)), (Some(200), Some(LEVEL)));
    }

    #[test]
    fn a_door_moves_in_its_own_house_only() {
        let mut world = row();
        place_house(&mut world, 200, 201, at(10.0, 0.0, 0.0));
        place_house(&mut world, 300, 301, at(20.0, 0.0, 0.0));
        // House 200's door goes up 6: well past its box in the level, which
        // has to grow for the door to be found there.
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.move_to(201, at(1.0, 6.0, 0.0));
        apply(&mut world, &delta);
        let mut cx = QueryContext::default();
        // Sideways at the door's new height: this ray misses the house's old
        // box, so it finds the door only if that box grew.
        let across = Ray::new(Vec3::new(-10.0, 6.0, 0.0), Vec3::X);
        let hit = world.raycast(across, 100.0, &mut cx).unwrap();
        assert_eq!(hit.part.ids(), &[200, 201]);
        assert!((hit.t - 20.5).abs() < 1e-4, "found up there: {hit:?}");
        // The other house's door didn't move.
        let hit = world.raycast(down(21.0, 0.0), 100.0, &mut cx).unwrap();
        assert!((hit.t - 9.5).abs() < 1e-4 && hit.part.ids() == [300, 301], "{hit:?}");
    }

    #[test]
    fn moving_a_placed_scene_moves_everything_in_it() {
        let mut world = row();
        place_house(&mut world, 200, 201, at(10.0, 0.0, 0.0));
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.move_to(200, at(10.0, 0.0, 30.0));
        apply(&mut world, &delta);
        let mut cx = QueryContext::default();
        assert_eq!(world.raycast(down(11.0, 0.0), 100.0, &mut cx), None);
        assert_eq!(ids(world.raycast(down(11.0, 30.0), 100.0, &mut cx)), Some(vec![200, 201]));
        // The door's own placement, relative to its scene's root, is as it was.
        assert_eq!(world.node(201).unwrap().placement.to_query(), at(1.0, 0.0, 0.0));
    }

    #[test]
    fn scenes_three_deep_refit_all_the_way_up() {
        let mut world = row();
        place_house(&mut world, 200, 201, at(10.0, 0.0, 0.0));
        // A cupboard scene (root 400) in the house, its drawer (401) in it.
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.add_scene(400);
        delta.set(400, 401, cube(), at(0.0, 0.0, 0.0), 1, 1, Owner::Sim);
        delta.set(200, 400, NodeCollider::Scene, at(3.0, 0.0, 0.0), 1, 1, Owner::Sim);
        apply(&mut world, &delta);
        let mut cx = QueryContext::default();
        assert_eq!(ids(world.raycast(down(13.0, 0.0), 100.0, &mut cx)), Some(vec![200, 400, 401]));
        // The drawer slides out 8 along z: both boxes above it must grow.
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.move_to(401, at(0.0, 0.0, 8.0));
        apply(&mut world, &delta);
        assert_eq!(ids(world.raycast(down(13.0, 8.0), 100.0, &mut cx)), Some(vec![200, 400, 401]));
        assert_eq!(world.raycast(down(13.0, 0.0), 100.0, &mut cx), None);
    }

    #[test]
    fn removing_a_scene_takes_everything_in_it() {
        let mut world = row();
        place_house(&mut world, 200, 201, at(10.0, 0.0, 0.0));
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.remove_scene(200);
        apply(&mut world, &delta);
        assert_eq!(world.raycast(down(11.0, 0.0), 100.0, &mut QueryContext::default()), None);
        assert!(!world.has_scene(200) && world.node(201).is_none() && world.node(200).is_none());
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.move_to(201, at(0.0, 0.0, 0.0));
        let mut refused = Vec::new();
        world.apply(&delta, |r| refused.push(r.why));
        assert_eq!(refused, [Refused::Missing]);
        assert_eq!(world.len(), 3);
    }

    #[test]
    fn scenes_that_would_hold_themselves_are_refused() {
        let mut world = row();
        place_house(&mut world, 200, 201, at(10.0, 0.0, 0.0));
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.set(200, LEVEL, NodeCollider::Scene, Mat4::IDENTITY, 1, 1, Owner::Sim); // the level in the house
        delta.set(200, 200, NodeCollider::Scene, Mat4::IDENTITY, 1, 1, Owner::Sim); // the house in itself
        delta.set(999, 5, cube(), Mat4::IDENTITY, 1, 1, Owner::Sim); // no such scene
        delta.add_scene(LEVEL);
        let mut refused = Vec::new();
        world.apply(&delta, |r| refused.push(r.why));
        assert_eq!(refused, [Refused::Cycle, Refused::Cycle, Refused::MissingScene, Refused::SceneExists]);
    }

    #[test]
    fn only_assets_are_shared() {
        // A ramp mesh asset, named by nodes in two scenes.
        let ramp: Arc<dyn Collider> = Arc::new(
            TriangleMesh::new(vec![Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0)], vec![[0, 1, 2]])
                .unwrap(),
        );
        let mut world = row();
        place_house(&mut world, 200, 201, at(10.0, 0.0, 0.0));
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.set(LEVEL, 10, NodeCollider::Asset(ramp.clone()), at(0.0, 0.0, 5.0), 1, 1, Owner::Sim);
        delta.set(200, 11, NodeCollider::Asset(ramp.clone()), at(0.0, 2.0, 5.0), 1, 1, Owner::Sim);
        apply(&mut world, &delta);
        drop(delta);
        assert_eq!(Arc::strong_count(&ramp), 3, "the asset: shared, not copied");
        let mut cx = QueryContext::default();
        assert_eq!(ids(world.raycast(down(0.0, 5.0), 100.0, &mut cx)), Some(vec![10, 0]));
        assert_eq!(ids(world.raycast(down(10.0, 5.0), 100.0, &mut cx)), Some(vec![200, 11, 0]));
    }

    /// The sim's world and the physics' share nothing but assets: each
    /// applies the same deltas (its own, then the other's), and they agree.
    #[test]
    fn two_worlds_kept_in_step_by_deltas_alone() {
        let mut sim: CollisionWorld = CollisionWorld::new();
        let mut physics: CollisionWorld = CollisionWorld::new();
        let mut from_sim = CollisionWorldDelta::new(Owner::Sim);
        from_sim.add_scene(LEVEL);
        from_sim.set(LEVEL, 1, cube(), at(0.0, 0.0, 0.0), 1, 1, Owner::Sim);
        from_sim.set(LEVEL, 2, NodeCollider::Primitive(Convex::Sphere { radius: 0.5 }), at(0.0, 5.0, 0.0), 1, 1, Owner::Physics);
        sim.apply(&from_sim, |r| panic!("{r:?}"));
        physics.apply(&from_sim, |r| panic!("{r:?}")); // mailed: the same delta
        let mut from_physics = CollisionWorldDelta::new(Owner::Physics);
        from_physics.move_to(2, at(0.0, 1.0, 0.0)); // the ball fell
        physics.apply(&from_physics, |r| panic!("{r:?}"));
        // Changing one world leaves the other as it was, until it's told.
        let mut cx = QueryContext::default();
        let ball = |w: &CollisionWorld, cx: &mut QueryContext| w.raycast(down(0.0, 0.0), 100.0, cx).map(|h| (h.part.ids()[0], h.t));
        assert_eq!(ball(&sim, &mut cx), Some((2, 4.5)));
        assert_eq!(ball(&physics, &mut cx), Some((2, 8.5)));
        sim.apply(&from_physics, |r| panic!("{r:?}"));
        assert_eq!(ball(&sim, &mut cx), ball(&physics, &mut cx));
        assert_eq!(from_physics.len(), 1, "applying reads a delta, doesn't use it up");
    }

    #[test]
    fn ops_apply_in_order() {
        let mut world = row();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.move_to(1, at(0.0, 5.0, 0.0));
        delta.remove(2);
        delta.set(LEVEL, 4, cube(), at(8.0, 0.0, 0.0), 1, 1, Owner::Sim);
        delta.move_to(4, at(9.0, 0.0, 0.0));
        delta.remove(3);
        delta.set(LEVEL, 3, cube(), at(-3.0, 0.0, 0.0), 1, 1, Owner::Sim);
        apply(&mut world, &delta);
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
    fn a_node_set_in_another_scene_moves_there() {
        let mut world = row();
        place_house(&mut world, 200, 201, at(10.0, 0.0, 0.0));
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.set(200, 1, cube(), at(-1.0, 0.0, 0.0), 1, 1, Owner::Sim); // cube 1 into the house
        apply(&mut world, &delta);
        let mut cx = QueryContext::default();
        assert_eq!(world.raycast(down(0.0, 0.0), 100.0, &mut cx), None);
        assert_eq!(ids(world.raycast(down(9.0, 0.0), 100.0, &mut cx)), Some(vec![200, 1]));
        assert_eq!(world.scene_of(1), Some(200));
    }

    #[test]
    fn only_a_node_owner_moves_it() {
        let mut world = row();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.set(LEVEL, 9, cube(), at(0.0, 0.0, 9.0), 1, 1, Owner::Physics); // the sim makes a body
        apply(&mut world, &delta);
        let mut physics = CollisionWorldDelta::new(Owner::Physics);
        physics.move_to(9, at(0.0, 3.0, 9.0)); // its own: fine
        physics.move_to(1, at(0.0, 3.0, 0.0)); // the sim's: refused
        physics.move_to(42, at(0.0, 0.0, 0.0)); // nothing there
        let mut refused = Vec::new();
        world.apply(&physics, |r| refused.push(r));
        assert_eq!(
            refused,
            [
                Refusal { id: 1, why: Refused::NotOwner { owner: Owner::Sim, by: Owner::Physics } },
                Refusal { id: 42, why: Refused::Missing }
            ]
        );
        let mut sim = CollisionWorldDelta::new(Owner::Sim);
        sim.move_to(9, at(0.0, 0.0, 0.0));
        refused.clear();
        world.apply(&sim, |r| refused.push(r));
        assert_eq!(refused, [Refusal { id: 9, why: Refused::NotOwner { owner: Owner::Physics, by: Owner::Sim } }]);
        assert_eq!(world.node(9).unwrap().placement.to_query(), at(0.0, 3.0, 9.0));
        assert_eq!(world.node(1).unwrap().placement.to_query(), at(0.0, 0.0, 0.0));
    }

    #[test]
    fn bad_transforms_change_nothing() {
        let mut world = row();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.move_to(1, Mat4::from_scale(Vec3::ZERO));
        delta.set(LEVEL, 5, cube(), Mat4::from_translation(Vec3::NAN), 1, 1, Owner::Sim);
        let mut refused = Vec::new();
        world.apply(&delta, |r| refused.push(r.why));
        assert_eq!(refused, [Refused::BadTransform, Refused::BadTransform]);
        assert!(world.node(5).is_none());
        assert_eq!(world.node(1).unwrap().placement.to_query(), at(0.0, 0.0, 0.0));
    }

    /// A prefab whose top entity is solid (a player: root 500 with a
    /// capsule of its own, a hat entity 501 above it), placed in the level.
    #[test]
    fn a_scene_root_has_a_collider_of_its_own() {
        let mut world = row();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.add_scene(500);
        let capsule = NodeCollider::Primitive(Convex::Capsule { half_height: 0.5, radius: 0.5 });
        delta.set(500, 500, capsule, at(0.0, 1.0, 0.0), 1, 1, Owner::Sim); // its own, an offset up
        delta.set(500, 501, cube(), at(0.0, 3.0, 0.0), 1, 1, Owner::Sim);
        delta.set(LEVEL, 500, NodeCollider::Scene, at(10.0, 0.0, 0.0), 1, 1, Owner::Sim);
        apply(&mut world, &delta);
        let mut cx = QueryContext::default();
        let hit = world.raycast(down(10.0, 0.0), 100.0, &mut cx).unwrap();
        assert_eq!(hit.part.ids(), &[500, 501], "the hat first");
        let side = Ray::new(Vec3::new(5.0, 1.0, 0.0), Vec3::X);
        let hit = world.raycast(side, 100.0, &mut cx).unwrap();
        assert_eq!(hit.part.ids(), &[500], "its own collider: the root once");
        assert!((hit.t - 4.5).abs() < 1e-4, "{hit:?}");
        // The player walks: its own collider and its hat go with it.
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.move_to(500, at(10.0, 0.0, 7.0));
        apply(&mut world, &delta);
        assert_eq!(world.raycast(side, 100.0, &mut cx), None);
        let side = Ray::new(Vec3::new(5.0, 1.0, 7.0), Vec3::X);
        assert_eq!(ids(world.raycast(side, 100.0, &mut cx)), Some(vec![500]));
        assert_eq!(world.node_in(500, 500).unwrap().placement.to_query(), at(0.0, 1.0, 0.0), "fixed on it");
        // Removing its collider leaves the scene and the hat.
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.remove(500);
        delta.set(LEVEL, 500, cube(), Mat4::IDENTITY, 1, 1, Owner::Sim); // not an ordinary node elsewhere
        let mut refused = Vec::new();
        world.apply(&delta, |r| refused.push(r.why));
        assert_eq!(refused, [Refused::SceneRoot]);
        assert_eq!(world.raycast(side, 100.0, &mut cx), None);
        assert_eq!(ids(world.raycast(down(10.0, 7.0), 100.0, &mut cx)), Some(vec![500, 501]));
    }

    #[test]
    fn a_top_scene_is_where_its_root_is() {
        let mut world = row();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.move_to(LEVEL, at(0.0, 0.0, 5.0));
        delta.set(LEVEL, LEVEL, cube(), at(0.0, 0.0, -2.0), 1, 1, Owner::Sim); // the level's own
        apply(&mut world, &delta);
        let mut cx = QueryContext::default();
        assert_eq!(world.raycast(down(2.0, 0.0), 100.0, &mut cx), None);
        assert_eq!(ids(world.raycast(down(2.0, 5.0), 100.0, &mut cx)), Some(vec![2]));
        assert_eq!(ids(world.raycast(down(0.0, 3.0), 100.0, &mut cx)), Some(vec![LEVEL]), "its own: the root");
        assert_eq!(world.top_placement(LEVEL).unwrap().to_query(), at(0.0, 0.0, 5.0));
        assert_eq!(world.len(), 4);
    }

    /// Two top scenes in the same place (two editor tabs): a query within
    /// one meets only its own; a placed scene's nodes are its top scene's.
    #[test]
    fn queries_within_one_top_scene_meet_only_its_own() {
        let mut world = row();
        let other = 200;
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.add_scene(other);
        delta.set(other, 21, cube(), at(2.0, 0.0, 0.0), 1, 1, Owner::Sim);
        apply(&mut world, &delta);
        place_house(&mut world, 300, 31, at(10.0, 0.0, 0.0));
        let mut cx = QueryContext::default();
        assert_eq!(ids(world.within(Some(other)).raycast(down(2.0, 0.0), 100.0, &mut cx)), Some(vec![21]));
        assert_eq!(ids(world.within(Some(LEVEL)).raycast(down(2.0, 0.0), 100.0, &mut cx)), Some(vec![2]));
        assert_eq!(world.within(Some(other)).raycast(down(11.0, 0.0), 100.0, &mut cx), None, "the house is the level's");
        assert!(world.within(Some(LEVEL)).raycast(down(11.0, 0.0), 100.0, &mut cx).is_some());
        assert_eq!(world.within(Some(300)).raycast(down(2.0, 0.0), 100.0, &mut cx), None, "not a top scene: nothing");
        let ball = Convex::Sphere { radius: 0.6 }.placed(at(2.0, 0.0, 0.0)).unwrap();
        let mut seen = Vec::new();
        world.within(Some(other)).overlap(&ball, &mut cx, |part| {
            seen.push(part.last().unwrap());
            Flow::Continue
        });
        assert_eq!(seen, [21]);
        let mut both = Vec::new();
        world.within(None).overlap(&ball, &mut cx, |part| {
            both.push(part.last().unwrap());
            Flow::Continue
        });
        both.sort();
        assert_eq!(both, [2, 21], "every scene's");
        assert_eq!(
            (world.top_scene_of(2), world.top_scene_of(31), world.top_scene_of(300), world.top_scene_of(LEVEL), world.top_scene_of(999)),
            (Some(LEVEL), Some(LEVEL), Some(LEVEL), Some(LEVEL), None)
        );
    }

    #[test]
    fn a_node_that_becomes_a_scene_leaves_the_scene_it_was_in() {
        let mut world = row();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.add_scene(2); // cube 2 gets a PrefabInstance
        apply(&mut world, &delta);
        let mut cx = QueryContext::default();
        assert_eq!(world.raycast(down(2.0, 0.0), 100.0, &mut cx), None, "its node in the level went");
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.set(2, 2, cube(), Mat4::IDENTITY, 1, 1, Owner::Sim);
        delta.set(LEVEL, 2, NodeCollider::Scene, at(2.0, 0.0, 0.0), 1, 1, Owner::Sim);
        apply(&mut world, &delta);
        assert_eq!(ids(world.raycast(down(2.0, 0.0), 100.0, &mut cx)), Some(vec![2]));
        // Its scene removed: its own collider and its node above go too.
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.remove_scene(2);
        apply(&mut world, &delta);
        assert_eq!(world.raycast(down(2.0, 0.0), 100.0, &mut cx), None);
        assert_eq!((world.node(2).is_none(), world.len()), (true, 2));
    }

    #[test]
    fn a_scene_space_is_carried_into_the_world_through_the_scenes_above() {
        let mut world = row();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.move_to(LEVEL, at(0.0, 0.0, 5.0));
        apply(&mut world, &delta);
        place_house(&mut world, 200, 201, at(10.0, 0.0, 0.0));
        assert_eq!(world.scene_to_world(LEVEL), Some(at(0.0, 0.0, 5.0)));
        assert_eq!(world.scene_to_world(200), Some(at(10.0, 0.0, 5.0)));
        assert_eq!(world.scene_to_world(999), None);
        let mut roots: Vec<u64> = world.scenes().collect();
        roots.sort();
        assert_eq!(roots, [LEVEL, 200]);
    }

    /// A prefab with no colliders (a camera) is a node of the level, but
    /// out of its tree until something solid is in it; leaves are exact.
    #[test]
    fn an_empty_placed_scene_is_out_of_the_tree_and_boxes_are_exact() {
        let mut world = row();
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.add_scene(600);
        delta.set(LEVEL, 600, NodeCollider::Scene, at(0.0, 0.0, 9.0), 1, 1, Owner::Sim);
        apply(&mut world, &delta);
        let level = world.scene_set(LEVEL).unwrap();
        let mut leaves = Vec::new();
        level.tree().for_each_node(|aabb, height| {
            if height == 0 {
                leaves.push(aabb);
            }
        });
        assert_eq!(leaves.len(), 3, "the three cubes, not the empty scene");
        let unit = Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5));
        assert!(leaves.contains(&unit), "exact, not enlarged: {leaves:?}");
        assert_eq!(world.scene_of(600), Some(LEVEL));
        // Something solid in it: in the tree, and found.
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.set(600, 601, cube(), Mat4::IDENTITY, 1, 1, Owner::Sim);
        apply(&mut world, &delta);
        assert_eq!(ids(world.raycast(down(0.0, 9.0), 100.0, &mut QueryContext::default())), Some(vec![600, 601]));
        let mut boxes = 0;
        world.scene_set(LEVEL).unwrap().tree().for_each_node(|_, h| boxes += usize::from(h == 0));
        assert_eq!(boxes, 4);
        // Emptied again: out again.
        let mut delta = CollisionWorldDelta::new(Owner::Sim);
        delta.remove(601);
        apply(&mut world, &delta);
        let mut boxes = 0;
        world.scene_set(LEVEL).unwrap().tree().for_each_node(|_, h| boxes += usize::from(h == 0));
        assert_eq!(boxes, 3);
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
}
