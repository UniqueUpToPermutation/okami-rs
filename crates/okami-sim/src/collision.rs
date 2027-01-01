//! Collision (docs/design/collision.md §8): the [`Collider`] component, a thin
//! layer over okami-geometry's [`CollisionWorld`], which is a cache built
//! from the components and never saved.
//!
//! ```text
//!  sim Parallel:  database load ── Changed<Collider | WorldTransform | PrefabInstance | Parent>,
//!                                  Query<…> ──▶ ColliderChanges
//!                 ColliderChanges ── CollisionWorldDelta (COLLIDER_CHANGES) ──▶ CollisionWorldKeeper
//!                 CollisionWorldKeeper ── Collision (COLLISION_WORLD) ──▶ game blocks, behaviours
//! ```
//!
//! - **A TLAS per scene instance**, keyed by its root (the entity with the
//!   [`PrefabInstance`]: the default scene's, and every placed scene's). A placed
//!   scene is one node of the scene above; a collider is a node of the
//!   nearest scene at or above its entity, placed relative to that scene's
//!   root. A root's own collider is a node of its own scene.
//! - **A collider with no scene above it is skipped**, with a warning once
//!   (owner's decision).
//! - **One step behind the transforms:** the world is brought up to date
//!   from the start-of-step changes, so a collider moved this step is found
//!   where it was until the next.
//! - **Only [`CollisionWorldKeeper`] writes the world**, by applying deltas
//!   between steps; a physics workstream's deltas will be applied there too.
//! - **The ground: `shape = "terrain"`** is the entity's own [`Terrain`]'s,
//!   as it's drawn nearby (design/terrain.md §6): set again when that
//!   changes, and waited for while its heightmap loads.
//! - **2D: [`Collider2D`]** (owner, 2026-12-22): the same 3D collider (a
//!   rectangle a box a unit deep, a circle a sphere, a capsule a capsule),
//!   **flattened onto z = 0** whatever its entity's z (sprites layered by z
//!   still meet), and a kinematic body with one never moves along z (the
//!   solver's plane lock).

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use glam::{Mat4, Vec2, Vec3};
use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Changed, Children, Disabled, Entity, Parent, PrefabInstance, Query, QueryView, WorldTransform};
use okami_geometry::{
    Convex, CollisionWorld, CollisionWorldDelta, Flow, HeightField, Heights, NodeCollider, Owner, QueryContext, QueryFilter, Ray, Within,
};
use okami_visual::{
    TextureCollection,
    okami_asset::{CollisionMesh, Resource},
    terrain::Terrain,
};
use serde::{Deserialize, Serialize};

use crate::layers::{CollisionLayers, default_mask};

/// The tag of [`CollisionWorldKeeper`]'s output: a game block's
/// `#[input(requests = COLLISION_WORLD)] collision: In<Collision>`.
pub const COLLISION_WORLD: Tag<Collision> = Tag::named("okami_sim::collision_world");

/// The tag of [`ColliderChanges`]' output: the sim's own delta for the step.
pub const COLLIDER_CHANGES: Tag<CollisionWorldDelta> = Tag::named("okami_sim::collider_changes");

/// Every layer: what [`Collider::layers`] is unless set, and what a query
/// asking about every collider looks for.
pub const ALL_LAYERS: u32 = u32::MAX;

/// A collider's shape, in its entity's own space (it turns and scales with
/// the entity). Capsules stand along the entity's y axis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ColliderShape {
    /// `size` across (default 1 on each axis).
    Box {
        #[serde(default = "one")]
        size: Vec3,
    },
    Sphere {
        #[serde(default = "half")]
        radius: f32,
    },
    /// A segment `2 · half_height` long, grown by `radius`: `2 · (half_height
    /// + radius)` tall in all.
    Capsule {
        #[serde(default = "half")]
        radius: f32,
        #[serde(default = "half")]
        half_height: f32,
    },
    /// Triangles ([`CollisionMesh`]), shared by every collider naming the
    /// same mesh: a CSG object's (design/csg.md), made in code. Not for a
    /// kinematic body (a body is convex).
    Mesh { mesh: Resource<CollisionMesh> },
    /// The ground: the [`Terrain`] on the same entity, its heightmap, size
    /// and height (`shape = "terrain"`). Not for a kinematic body.
    Terrain,
}

fn one() -> Vec3 {
    Vec3::ONE
}

fn one_2d() -> Vec2 {
    Vec2::ONE
}

/// A 2D collider's shape, in its entity's own space (it turns about z and
/// scales with the entity). Capsules stand along the entity's y axis.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ColliderShape2D {
    /// `size` across (default 1 each way).
    Rect {
        #[serde(default = "one_2d")]
        size: Vec2,
    },
    Circle {
        #[serde(default = "half")]
        radius: f32,
    },
    /// A segment `2 · half_height` long, grown by `radius`.
    Capsule {
        #[serde(default = "half")]
        radius: f32,
        #[serde(default = "half")]
        half_height: f32,
    },
}

/// A 2D scene's [`Collider`]: the same in the collision world (a rectangle
/// is a box [`DEPTH_2D`] deep, a circle a sphere), but flattened onto
/// z = 0, whatever its entity's z, and a [`KinematicBody`](crate::KinematicBody)
/// with one moves only in x and y. An entity with both: the `Collider`
/// wins.
///
/// In a scene file:
///
/// ```toml
/// [entity.Collider2D]
/// shape = { rect = { size = [1, 2] } }   # or { circle = { radius = 0.5 } }, { capsule = { radius = 0.3, half_height = 0.2 } }
/// offset = [0.0, 0.5]   # from the entity's origin, in its own space (default 0)
/// layers = ["player"]   # as Collider's
/// mask = ["level"]
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, okami_ecs::Component)]
#[serde(deny_unknown_fields, default)]
pub struct Collider2D {
    pub shape: ColliderShape2D,
    pub offset: Vec2,
    pub layers: CollisionLayers,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask: Option<CollisionLayers>,
    /// [`Collider::trigger`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trigger: bool,
}

/// How deep a [`Collider2D`]'s rectangle is in the collision world (its
/// box's z size): every 2D collider sits at z = 0, so any depth would do.
pub const DEPTH_2D: f32 = 1.0;

impl Default for Collider2D {
    fn default() -> Self {
        Self { shape: ColliderShape2D::Rect { size: Vec2::ONE }, offset: Vec2::ZERO, layers: CollisionLayers::ALL, mask: None, trigger: false }
    }
}

impl Collider2D {
    /// A rectangle `size` across.
    pub fn rect(size: Vec2) -> Self {
        Self { shape: ColliderShape2D::Rect { size }, ..Self::default() }
    }

    /// On `layers`.
    pub fn with_layers(mut self, layers: impl Into<CollisionLayers>) -> Self {
        self.layers = layers.into();
        self
    }

    /// Hitting what's on `mask` (`None`: what the project's matrix says).
    pub fn with_mask(mut self, mask: Option<CollisionLayers>) -> Self {
        self.mask = mask;
        self
    }

    /// The 3D collider it is in the collision world.
    pub fn as_3d(&self) -> Collider {
        let shape = match self.shape {
            ColliderShape2D::Rect { size } => ColliderShape::Box { size: size.extend(DEPTH_2D) },
            ColliderShape2D::Circle { radius } => ColliderShape::Sphere { radius },
            ColliderShape2D::Capsule { radius, half_height } => ColliderShape::Capsule { radius, half_height },
        };
        Collider { shape, offset: self.offset.extend(0.0), layers: self.layers, mask: self.mask, trigger: self.trigger }
    }
}


/// An entity's collider in the collision world: its [`Collider`], else its
/// [`Collider2D`]'s, and whether it's flat (2D).
pub fn effective_collider(collider: Option<&Collider>, flat: Option<&Collider2D>) -> Option<(Collider, bool)> {
    match (collider, flat) {
        (Some(c), _) => Some((c.clone(), false)),
        (None, Some(f)) => Some((f.as_3d(), true)),
        (None, None) => None,
    }
}

/// `world` moved onto z = 0 (a 2D collider's placement).
pub fn flattened(world: Mat4) -> Mat4 {
    let mut flat = world;
    flat.w_axis.z = 0.0;
    flat
}

fn half() -> f32 {
    0.5
}

impl ColliderShape {
    /// As okami-geometry's primitive (`None`: a size below 0, a NaN, a mesh
    /// or a terrain).
    pub fn convex(&self) -> Option<Convex> {
        let convex = match *self {
            ColliderShape::Box { size } => Convex::Cuboid { half_extents: size * 0.5 },
            ColliderShape::Sphere { radius } => Convex::Sphere { radius },
            ColliderShape::Capsule { radius, half_height } => Convex::Capsule { half_height, radius },
            ColliderShape::Mesh { .. } | ColliderShape::Terrain => return None,
        };
        convex.is_valid().then_some(convex)
    }

    /// What it is in the collision world: a primitive, or a mesh shared by
    /// everything naming it, or the ground of `terrain` and its `textures`, its entity's
    /// (`None`: unusable, not loaded, or no terrain there).
    pub fn node_collider(&self, terrain: Option<&Terrain>, textures: Option<&TextureCollection>) -> Option<NodeCollider> {
        match self {
            ColliderShape::Terrain => {
                let terrain = terrain?;
                let heights = textures?.heights()?.clone();
                let size = Vec3::new(terrain.size.x, terrain.height, terrain.size.y);
                let ground = HeightField::new(heights, size)?;
                Some(NodeCollider::Asset(Arc::new(ground)))
            }
            ColliderShape::Mesh { mesh } => {
                let mesh: Arc<dyn okami_geometry::Collider> = mesh.get()?.mesh.clone();
                Some(NodeCollider::Asset(mesh))
            }
            _ => self.convex().map(NodeCollider::Primitive),
        }
    }
}

/// A solid shape on an entity, placed by its world transform: what
/// [`Collision`]'s queries find.
///
/// In a scene file:
///
/// ```toml
/// [entity.Collider]
/// shape = { capsule = { radius = 0.3, half_height = 0.6 } }   # or { box = { size = [1, 1, 1] } }, { sphere = { radius = 0.5 } },
///                                                             # or "terrain", beside a Terrain
/// offset = [0.0, 0.9, 0.0]   # from the entity's origin, in its own space (default 0)
/// layers = ["player"]        # what it is: the project's layers by name, or "all" (the default)
/// mask = ["level", "crate"]   # what it meets (default: its layers' row of the project's matrix)
/// trigger = true              # not solid: only notices what moves into it (default false)
/// ```
///
/// (`[modules.sim.collision_layers]` in config/engine.toml: [`crate::layers`].)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, okami_ecs::Component)]
#[serde(deny_unknown_fields, default)]
pub struct Collider {
    pub shape: ColliderShape,
    pub offset: Vec3,
    pub layers: CollisionLayers,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask: Option<CollisionLayers>,
    /// Not solid: nothing is stopped by it, and no ray or query meets it
    /// (it isn't in the collision world). Behaviours hear of what moves into
    /// it, and what moves, of it (`on_collision`: [`crate::collisions`]).
    /// Not with a mesh for a shape.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trigger: bool,
}

impl Default for Collider {
    fn default() -> Self {
        Self { shape: ColliderShape::Box { size: Vec3::ONE }, offset: Vec3::ZERO, layers: CollisionLayers::ALL, mask: None, trigger: false }
    }
}

impl Collider {
    /// A box `size` across.
    pub fn cuboid(size: Vec3) -> Self {
        Self { shape: ColliderShape::Box { size }, ..Self::default() }
    }

    /// On `layers`.
    pub fn with_layers(mut self, layers: impl Into<CollisionLayers>) -> Self {
        self.layers = layers.into();
        self
    }

    /// Hitting what's on `mask` (`None`: what the project's matrix says).
    pub fn with_mask(mut self, mask: Option<CollisionLayers>) -> Self {
        self.mask = mask;
        self
    }

    /// Not solid ([`trigger`](Self::trigger)).
    pub fn as_trigger(mut self) -> Self {
        self.trigger = true;
        self
    }

    /// What it hits: its `mask`, else its layers' row of the project's
    /// matrix ([`default_mask`]).
    pub fn hits(&self) -> CollisionLayers {
        self.mask.unwrap_or_else(|| default_mask(self.layers))
    }

    /// Its shape's space in its entity's.
    pub fn local(&self) -> Mat4 {
        Mat4::from_translation(self.offset)
    }
}


/// A ray's first hit ([`Collision::raycast`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    /// The entity whose collider it is.
    pub entity: Entity,
    /// How far from the ray's origin, in world units.
    pub distance: f32,
    pub point: Vec3,
    /// The surface's world normal (unit length); zero if the ray started
    /// inside.
    pub normal: Vec3,
}

/// The collision world as the sim keeps it ([`CollisionWorldKeeper`], tag
/// [`COLLISION_WORLD`]), with the queries a game asks most, by entity. The
/// whole world ([`world`](Self::world)) answers the rest (contacts, shape
/// casts).
#[derive(Default)]
pub struct Collision {
    world: CollisionWorld,
}

impl Collision {
    /// okami-geometry's world: nodes by `Entity::to_bits`.
    pub fn world(&self) -> &CollisionWorld {
        &self.world
    }

    /// Whether `entity`'s collider is in the world.
    pub fn contains(&self, entity: Entity) -> bool {
        let id = entity.to_bits();
        if self.world.has_scene(id) {
            self.world.node_in(id, id).is_some()
        } else {
            self.world.node(id).is_some()
        }
    }

    /// The queries of the scene whose root is `scene` alone
    /// (docs/design/scene-forest.md step 4): a world holds scenes side by
    /// side, often in the same place (the editor's tabs), and a game asks
    /// its own. A scene with no colliders meets nothing.
    pub fn in_scene(&self, scene: Entity) -> SceneCollision<'_> {
        SceneCollision { within: self.world.within(Some(scene.to_bits())) }
    }

    /// The queries of every scene at once.
    pub fn everywhere(&self) -> SceneCollision<'_> {
        SceneCollision { within: self.world.within(None) }
    }

    /// The first collider on one of `layers` in any scene: see
    /// [`SceneCollision::raycast`]. A game asks its own scene's
    /// ([`in_scene`](Self::in_scene)).
    pub fn raycast(&self, ray: Ray, max_distance: f32, layers: impl Into<CollisionLayers>) -> Option<RayHit> {
        self.everywhere().raycast(ray, max_distance, layers)
    }

    /// Every entity on one of `layers` whose collider holds `point`, in any
    /// scene.
    pub fn at_point(&self, point: Vec3, layers: impl Into<CollisionLayers>, hit: impl FnMut(Entity)) {
        self.everywhere().at_point(point, layers, hit)
    }

    /// Whether any collider on one of `layers`, in any scene, holds `point`.
    pub fn is_solid(&self, point: Vec3, layers: impl Into<CollisionLayers>) -> bool {
        self.everywhere().is_solid(point, layers)
    }
}

/// The [`Collision`] queries of one scene ([`Collision::in_scene`]), or of
/// all ([`Collision::everywhere`]); in the world's space, by entity.
#[derive(Clone, Copy)]
pub struct SceneCollision<'a> {
    within: Within<'a>,
}

impl SceneCollision<'_> {
    /// okami-geometry's queries, limited the same way (contacts, shape
    /// casts).
    pub fn within(&self) -> Within<'_> {
        self.within
    }

    /// The first collider on one of `layers` (a mask: [`ALL_LAYERS`] for
    /// all) that `ray` meets within `max_distance` (world units: the ray's
    /// `dir` needn't be of length 1).
    pub fn raycast(&self, ray: Ray, max_distance: f32, layers: impl Into<CollisionLayers>) -> Option<RayHit> {
        let length = ray.dir.length();
        if length <= 0.0 || !length.is_finite() {
            return None;
        }
        let ray = Ray::new(ray.origin, ray.dir / length);
        let hit = self.within.raycast(ray, max_distance, &mut context(layers))?;
        let entity = Entity::from_bits(hit.part.last()?);
        Some(RayHit { entity, distance: hit.t, point: hit.point, normal: hit.normal })
    }

    /// Every entity on one of `layers` whose collider holds `point` (on its
    /// surface counts).
    pub fn at_point(&self, point: Vec3, layers: impl Into<CollisionLayers>, mut hit: impl FnMut(Entity)) {
        let Some(probe) = Convex::Sphere { radius: 1e-4 }.placed(Mat4::from_translation(point)) else { return };
        self.within.overlap(&probe, &mut context(layers), |part| {
            if let Some(id) = part.last() {
                hit(Entity::from_bits(id));
            }
            Flow::Continue
        });
    }

    /// Whether any collider on one of `layers` holds `point`.
    pub fn is_solid(&self, point: Vec3, layers: impl Into<CollisionLayers>) -> bool {
        let Some(probe) = Convex::Sphere { radius: 1e-4 }.placed(Mat4::from_translation(point)) else { return false };
        self.within.any_overlap(&probe, &mut context(layers))
    }
}

/// A query context meeting colliders on `layers`.
fn context(layers: impl Into<CollisionLayers>) -> QueryContext {
    QueryContext::new(QueryFilter { mask: layers.into().bits(), ..QueryFilter::default() })
}

/// What [`ColliderChanges`] last told the world a scene is.
#[derive(Clone, Copy, Debug)]
struct SceneState {
    /// The scene it's placed in (`None`: a top scene).
    above: Option<Entity>,
    /// Where, relative to that scene's root (a top scene: in the world);
    /// `None` until first said.
    placement: Option<Mat4>,
}

/// What [`ColliderChanges`] last told the world a collider is.
#[derive(Clone, Debug)]
struct NodeState {
    scene: Entity,
    collider: Collider,
    /// A terrain's.
    ground: Option<Ground>,
    placement: Mat4,
}

/// What a terrain's collider is made from: its heights, and of its [`Terrain`], all but how
/// it looks.
#[derive(Clone, Debug, PartialEq)]
struct Ground {
    /// `None`: there are none, or they may still come.
    heights: Option<Heights>,
    size: Vec2,
    height: f32,
}

impl Ground {
    /// `collider`'s, if it's the ground.
    fn of(collider: &Collider, terrain: Option<&Terrain>, textures: Option<&TextureCollection>) -> Option<Self> {
        let terrain = terrain.filter(|_| collider.shape == ColliderShape::Terrain)?;
        Some(Self { heights: textures.and_then(TextureCollection::heights).cloned(), size: terrain.size, height: terrain.height })
    }
}

/// Whether its heights may still come.
fn is_loading(textures: Option<&TextureCollection>) -> bool {
    let texture = textures.and_then(TextureCollection::height);
    texture.is_some_and(|t| t.heights().is_none() && !t.file.is_failed())
}

/// Moves smaller than this aren't sent (an ancestor's move re-propagates
/// its descendants' world transforms; relative to their scene's root they
/// didn't move).
const SAME: f32 = 1e-5;

/// Hierarchies deeper than this aren't walked (a guard: the world refuses
/// cycles).
const MAX_DEPTH: usize = 1024;

type ColliderQueryData = (
    Option<Collider>,
    Option<WorldTransform>,
    Option<PrefabInstance>,
    Option<Parent>,
    Option<Children>,
    Option<Collider2D>,
    Option<Terrain>,
    Option<TextureCollection>,
);
type ColliderQuery = Query<ColliderQueryData>;
type View<'a> = QueryView<'a, ColliderQueryData>;

/// Makes the sim's [`CollisionWorldDelta`] for the step (tag
/// [`COLLIDER_CHANGES`]) from what changed since the last: scenes added and
/// removed (entities given or losing a [`PrefabInstance`]), placed scenes moved,
/// colliders set, moved and removed. Remembers what it told the world, so
/// it sends only real changes.
#[derive(Ports, Default)]
pub struct ColliderChanges {
    #[input]
    pub colliders_changed: In<Changed<Collider>>,
    #[input]
    pub colliders_2d_changed: In<Changed<Collider2D>>,
    #[input]
    pub terrains_changed: In<Changed<Terrain>>,
    #[input]
    pub textures_changed: In<Changed<TextureCollection>>,
    #[input]
    pub moved: In<Changed<WorldTransform>>,
    #[input]
    pub prefabs_changed: In<Changed<PrefabInstance>>,
    #[input]
    pub reparented: In<Changed<Parent>>,
    #[input]
    pub disabled: In<Changed<Disabled>>,
    #[input]
    pub entities: In<ColliderQuery>,
    #[output(provides = COLLIDER_CHANGES)]
    pub delta: Out<CollisionWorldDelta>,
    #[state]
    scenes: HashMap<Entity, SceneState>,
    #[state]
    nodes: HashMap<Entity, NodeState>,
    /// Colliders warned about (no scene above, a bad shape), so once each.
    #[state]
    warned: HashSet<Entity>,
    /// Terrains whose heights are still loading: looked at again each step.
    #[state]
    waiting: BTreeSet<Entity>,
}

#[okami_block::block]
impl Block for ColliderChanges {
    fn process(&mut self, io: &Io) {
        let entities = io.read(self.entities);
        let view = entities.view();
        let mut dirty = std::mem::take(&mut self.waiting);
        for changed in [
            both(&io.read(self.colliders_changed)).collect::<Vec<_>>(),
            both(&io.read(self.colliders_2d_changed)).collect(),
            both(&io.read(self.terrains_changed)).collect(),
            both(&io.read(self.textures_changed)).collect(),
            both(&io.read(self.moved)).collect(),
            both(&io.read(self.prefabs_changed)).collect(),
        ] {
            dirty.extend(changed);
        }
        // A move to another parent can move a whole subtree to another scene;
        // and what's switched off, or on again, is so with all under it.
        let (reparented, disabled) = (io.read(self.reparented), io.read(self.disabled));
        let reparented: Vec<Entity> = both(&reparented).chain(both(&disabled)).collect();
        for entity in reparented {
            descendants(&view, entity, &mut dirty);
        }

        let mut delta = io.write(self.delta);
        delta.clear();
        let is_root = |e: Entity| view.get(e).is_some_and(|(_, _, prefab, ..)| prefab.is_some());

        // Scenes gone (or no longer placed in any scene: there's no op to
        // take a placed scene out, so it's made again as a top scene).
        let mut removals: Vec<Entity> = dirty.iter().copied().collect();
        while let Some(e) = removals.pop() {
            let Some(state) = self.scenes.get(&e).copied() else { continue };
            let unplaced = state.above.is_some() && root_above(&view, e).is_none();
            if is_root(e) && !unplaced {
                continue;
            }
            delta.remove_scene(e.to_bits());
            let mut forgotten = Vec::new();
            self.forget_scene(e, &mut forgotten);
            for f in forgotten {
                // Still there: set again where they are now.
                if dirty.insert(f) {
                    removals.push(f);
                }
            }
        }
        // Scenes new: their subtrees may be in another scene now.
        let added: Vec<Entity> = dirty.iter().copied().filter(|&e| is_root(e) && !self.scenes.contains_key(&e)).collect();
        for &e in &added {
            delta.add_scene(e.to_bits());
            self.scenes.insert(e, SceneState { above: None, placement: None });
            // Its collider was an ordinary node: the world took it away.
            if self.nodes.get(&e).is_some_and(|n| n.scene != e) {
                self.nodes.remove(&e);
            }
        }
        for &e in &added {
            descendants(&view, e, &mut dirty);
        }

        for &e in &dirty {
            let (collider, world, _, parent, _, flat, terrain, textures) = view.get(e).unwrap_or_default();
            // What's switched off doesn't collide, nor does a trigger.
            let off = view.world().is_some_and(|w| w.is_disabled(e));
            let collider = effective_collider(collider, flat).filter(|(c, _)| !off && !c.trigger);
            let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
            let world_of = |s: Entity| view.get(s).and_then(|(_, w, ..)| w).map_or(Mat4::IDENTITY, |w| w.matrix());
            // Where the scene `e` is the root of is, in the scene above.
            if let Some(state) = self.scenes.get_mut(&e) {
                let above = root_above(&view, e);
                let placement = match above {
                    Some(p) => world_of(p).inverse() * world,
                    None => world,
                };
                let moved = !state.placement.is_some_and(|old| old.abs_diff_eq(placement, SAME));
                match above {
                    Some(p) if state.above != Some(p) => {
                        let (id, scene) = (e.to_bits(), p.to_bits());
                        delta.set(scene, id, NodeCollider::Scene, placement, ALL_LAYERS, ALL_LAYERS, Owner::Sim);
                    }
                    _ if moved => delta.move_to(e.to_bits(), placement),
                    _ => {}
                }
                *state = SceneState { above, placement: Some(placement) };
            }
            // Its collider, in the nearest scene at or above it.
            let scene = if self.scenes.contains_key(&e) { Some(e) } else { parent.and_then(|p| root_at_or_above(&view, p.get())) };
            let ground = collider.as_ref().and_then(|(c, _)| Ground::of(c, terrain, textures));
            let wanted = collider.and_then(|(c, is_flat)| {
                let Some(scene) = scene else {
                    self.warn(e, "has a Collider but no scene above it (no PrefabInstance): skipped");
                    return None;
                };
                if ground.is_some() && is_loading(textures) {
                    self.waiting.insert(e);
                    return None;
                }
                // 2D: where it would be on z = 0, relative to its scene.
                let placed = if is_flat { flattened(world) } else { world };
                let placement = if scene == e && !is_flat {
                    c.local()
                } else {
                    world_of(scene).inverse() * placed * c.local()
                };
                // Made only if it's new: a terrain's is looked through.
                let same = |old: &NodeState| old.scene == scene && old.collider == c && old.ground == ground;
                if self.nodes.get(&e).is_some_and(same) {
                    return Some((scene, c, None, placement));
                }
                let Some(node) = c.shape.node_collider(terrain, textures) else {
                    let what = match (&c.shape, terrain) {
                        (ColliderShape::Terrain, None) => "has a Collider of the shape `terrain`, but no Terrain beside it: skipped",
                        (ColliderShape::Terrain, _) => "has a Collider whose Terrain is unusable (no heights in a TextureCollection beside it, a size that isn't one): skipped",
                        _ => "has a Collider whose shape is unusable (a size below 0, a NaN, a mesh not loaded): skipped",
                    };
                    self.warn(e, what);
                    return None;
                };
                self.warned.remove(&e);
                Some((scene, c, Some(node), placement))
            });
            match (wanted, self.nodes.get(&e).cloned()) {
                (Some((_, _, None, placement)), Some(old)) => {
                    if !old.placement.abs_diff_eq(placement, SAME) {
                        delta.move_to(e.to_bits(), placement);
                        self.nodes.insert(e, NodeState { placement, ..old });
                    }
                }
                (Some((scene, c, Some(node), placement)), _) => {
                    let (id, s) = (e.to_bits(), scene.to_bits());
                    delta.set(s, id, node, placement, c.layers.bits(), c.hits().bits(), Owner::Sim);
                    self.nodes.insert(e, NodeState { scene, collider: c, ground, placement });
                }
                (None, Some(_)) => {
                    delta.remove(e.to_bits());
                    self.nodes.remove(&e);
                }
                (None | Some(_), None) => {}
            }
        }
    }
}

impl ColliderChanges {
    /// Scene `root` removed from the world, with everything in it (scenes
    /// placed in it too): forgotten here, and their entities in `forgotten`.
    fn forget_scene(&mut self, root: Entity, forgotten: &mut Vec<Entity>) {
        self.scenes.remove(&root);
        forgotten.push(root);
        let nodes: Vec<Entity> = self.nodes.iter().filter(|(_, n)| n.scene == root).map(|(&e, _)| e).collect();
        for e in nodes {
            self.nodes.remove(&e);
            forgotten.push(e);
        }
        let inner: Vec<Entity> = self.scenes.iter().filter(|(_, s)| s.above == Some(root)).map(|(&e, _)| e).collect();
        for e in inner {
            self.forget_scene(e, forgotten);
        }
    }

    fn warn(&mut self, entity: Entity, what: &str) {
        if self.warned.insert(entity) {
            log::warn!("collision: entity {entity:?} {what}");
        }
    }
}

/// The nearest scene root at or above `entity`.
fn root_at_or_above(view: &View<'_>, entity: Entity) -> Option<Entity> {
    let mut at = entity;
    for _ in 0..MAX_DEPTH {
        let (_, _, prefab, parent, ..) = view.get(at)?;
        if prefab.is_some() {
            return Some(at);
        }
        at = parent?.get();
    }
    None
}

/// The nearest scene root strictly above `entity`.
fn root_above(view: &View<'_>, entity: Entity) -> Option<Entity> {
    let (_, _, _, parent, ..) = view.get(entity)?;
    root_at_or_above(view, parent?.get())
}

/// `entity` and everything under it, into `into`.
fn descendants(view: &View<'_>, entity: Entity, into: &mut BTreeSet<Entity>) {
    let mut stack = vec![entity];
    while let Some(e) = stack.pop() {
        if !into.insert(e) && e != entity {
            continue;
        }
        if let Some((_, _, _, _, Some(children), ..)) = view.get(e) {
            stack.extend(children.iter());
        }
    }
}

/// Both lists of a `Changed<T>`: every entity whose `T` changed.
fn both<T>(changed: &Changed<T>) -> impl Iterator<Item = Entity> + '_ {
    changed.set().iter().chain(changed.removed()).copied()
}

/// Keeps the sim's [`CollisionWorld`] (in [`Collision`], tag
/// [`COLLISION_WORLD`]): applies [`ColliderChanges`]' delta each step, and
/// logs what the world refused. The only writer.
#[derive(Ports, Default)]
pub struct CollisionWorldKeeper {
    #[input(requests = COLLIDER_CHANGES)]
    pub changes: In<CollisionWorldDelta>,
    /// The world, kept here from step to step (readers borrow it).
    #[output(provides = COLLISION_WORLD)]
    pub world: Out<Collision>,
}

#[okami_block::block]
impl Block for CollisionWorldKeeper {
    fn process(&mut self, io: &Io) {
        let changes = io.read(self.changes);
        io.write(self.world).world.apply(&changes, |refusal| {
            log::warn!("collision: {:?} refused for entity {:?}", refusal.why, Entity::from_bits(refusal.id));
        });
    }
}
