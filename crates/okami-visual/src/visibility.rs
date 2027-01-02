//! Visibility (docs/design/visibility.md): what each view of the frame
//! sees, so the passes draw only that.
//!
//! - [`BoundsTree`] keeps a bounding volume tree of the world boxes of the
//!   entities that draw meshes, sprites or text ([`SceneBounds`], output
//!   tag [`BOUNDS`]), touching only the entities that changed
//!   (`Changed<T>`) and those whose mesh or font just arrived or changed.
//! - [`Visibility`] walks it once per view ([`FrameInfo::views`]: the
//!   camera's, then each shadow cascade's) and outputs [`Visible`] (tag
//!   [`VISIBLE`]): per entity, the views that see it.
//!
//! An entity with no box (one whose mesh or font isn't loaded yet, or
//! that draws nothing culled: the sky, debug drawing) isn't in the tree
//! and counts as seen by every view.

use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    sync::Arc,
};

use glam::{Mat4, Vec3};
use okami_asset::AssetKey;
use okami_block::{Block, In, Inbox, Io, Out, Ports, Tag};
use std::borrow::Cow;

use okami_ecs::{Assets, Changed, Entity, SparseSet, World, WorldTransform};
use okami_engine::visualizers::{self, VISUALIZERS, Visualizers};
use okami_geometry::{Aabb, DynamicTree, Frustum, ProxyId, QueryStack};
use rayon::prelude::*;

use crate::{
    DebugDraw, Fade, FontBackend, HeightmapBackend, MeshBackend, MeshQuery, Pose, PoseQuery, SkeletonBackend, SkinnedQuery, SpriteQuery, Terrain, TerrainQuery, TextQuery, TextureCollection, TextString,
    frame::{FRAME, FrameInfo},
    layers::{Layer, Layers},
    levels::{Lenses, bits},
    ranges::VisibleRange,
    skinned_mesh::SkinnedDraw,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
    text::TextDraw,
};

/// The tag of [`BoundsTree`]'s output.
pub const BOUNDS: Tag<SceneBounds> = Tag::named("okami_visual::render::bounds");
/// The tag of [`Visibility`]'s output: the prep blocks request it.
pub const VISIBLE: Tag<Visible> = Tag::named("okami_visual::render::visible");
/// The tag of [`ShowBounds`]'s drawing: the debug drawing's prep requests it.
pub const BOUNDS_DRAW: Tag<DebugDraw> = Tag::named("okami_visual::render::bounds_draw");

/// The most frustums a frame has ([`FrameInfo::frustums`]): every view's
/// camera and cascades, a bit each in a [`Visible`] mask.
pub const MAX_FRUSTUMS: usize = 64;

/// How visibility works, for tests and examples: a project always culls, and
/// shows the boxes by VS Code's *Culling bounds* and *Culling bounds (TLAS)*
/// visualizers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisibilitySettings {
    /// Draw in each view only what it sees. Off: every view draws
    /// everything (to compare: the picture is the same, only slower).
    pub cull: bool,
    /// Draw each entity's own box as debug drawing, in green.
    pub show_bounds: bool,
    /// Draw the bounding volume tree as debug drawing: its leaves (the
    /// entities' boxes, enlarged) in yellow, its branches tinted by height.
    pub show_tree: bool,
}

impl VisibilitySettings {
    /// The defaults, usable in a `const`: culling on, nothing shown.
    pub const DEFAULT: Self = Self { cull: true, show_bounds: false, show_tree: false };
}

impl Default for VisibilitySettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How much bigger than its rest pose a skinned mesh is taken to be when its
/// level of detail is chosen, on every side: this fraction of the rest box's
/// longest side. A pose can reach outside the rest box. (Culling goes by the
/// pose itself: [`BoundsTree`].)
pub const SKINNED_MARGIN: f32 = 0.5;

// ---- the tree --------------------------------------------------------------------

/// The world boxes of the entities that draw something (meshes, skinned
/// meshes, sprites, text), in a bounding volume tree. Plain data:
/// [`BoundsTree`] keeps it up to date.
///
/// A tree per scene (docs/design/scene-forest.md), by its root: a view
/// culls against its own scene's. Entities that are roots themselves (at
/// the top, drawing: a world built by hand, every entity a scene of its
/// own) share one tree, the top's (`None`), so such a world is still one
/// tree.
#[derive(Default)]
pub struct SceneBounds {
    trees: HashMap<Option<Entity>, DynamicTree<Entity>>,
    entries: SparseSet<Entry>,
    /// Drawn, but waiting for an asset its box needs (a mesh, a font):
    /// tried again every step.
    pending: Vec<Entity>,
    /// Every watched asset's fingerprint as last seen, and the step it was
    /// last seen in.
    assets: HashMap<Source, (u64, u64)>,
    step: u64,
    /// Reused each step.
    dirty: Vec<Entity>,
    changed_assets: Vec<Source>,
}

struct Entry {
    proxy: ProxyId,
    /// Its box as it is (the tree's is enlarged, so that a small move
    /// changes nothing in it): for how big it looks, and to be shown.
    aabb: Aabb,
    sources: Sources,
    /// The tree it's in: its scene's (`None`: the top's).
    scene: Option<Entity>,
}

/// An asset an entity's box is made from: when it comes or changes (hot
/// reload), the entities using it are redone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// A mesh's bounds.
    Mesh(AssetKey),
    /// A font's glyph metrics (text's box is its laid-out glyphs).
    Font(AssetKey),
    /// A heightmap's lowest and highest.
    Heightmap(AssetKey),
}

/// The assets one entity's box is made from: at most a mesh, a font
/// and a heightmap.
pub type Sources = [Option<Source>; 3];

/// What an entity draws, as [`SceneBounds::update`] needs it: built by
/// adding the box of each thing it draws.
#[derive(Clone, Copy, Debug)]
pub struct Drawn {
    /// The world box around all of it ([`Aabb::EMPTY`]: nothing).
    pub aabb: Aabb,
    /// Something it draws needs an asset that isn't there yet: no box
    /// until it is (and drawn by every view meanwhile, if at all).
    pub waiting: bool,
    pub sources: Sources,
}

impl Drawn {
    /// Draws nothing.
    pub const NOTHING: Self = Self { aabb: Aabb::EMPTY, waiting: false, sources: [None; 3] };

    /// Add a box (made from `source`, if one).
    pub fn add(&mut self, aabb: Aabb, source: Option<Source>) {
        self.aabb = self.aabb.union(aabb);
        self.watch(source);
    }

    /// Something it draws waits for `source`.
    pub fn wait(&mut self, source: Source) {
        self.waiting = true;
        self.watch(Some(source));
    }

    fn watch(&mut self, source: Option<Source>) {
        if let Some(free) = self.sources.iter_mut().find(|s| s.is_none() || **s == source) {
            *free = source;
        }
    }
}

impl SceneBounds {
    /// The scene `root`'s tree of world boxes (each leaf's data its
    /// entity), if anything under it draws; `None`: the top's (entities
    /// that are roots themselves).
    pub fn tree(&self, root: Option<Entity>) -> Option<&DynamicTree<Entity>> {
        self.trees.get(&root)
    }

    /// Every tree, by its scene's root (`None`: the top's).
    pub fn trees(&self) -> impl Iterator<Item = (Option<Entity>, &DynamicTree<Entity>)> {
        self.trees.iter().map(|(&root, tree)| (root, tree))
    }

    /// Whether `entity` has a box in the tree.
    pub fn contains(&self, entity: Entity) -> bool {
        self.entries.contains(entity)
    }

    /// How many entities have a box.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every entity with a box.
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entries.entities().iter().copied()
    }

    /// Every entity's own box, with its scene's root (`None`: the entity is
    /// a root itself), in no order.
    pub fn boxes(&self) -> impl Iterator<Item = (Entity, Option<Entity>, Aabb)> + '_ {
        self.entries.iter().map(|(entity, entry)| (entity, entry.scene, entry.aabb))
    }

    /// `entity`'s own box.
    pub fn aabb(&self, entity: Entity) -> Option<Aabb> {
        self.entries.get(entity).map(|entry| entry.aabb)
    }

    /// `entity`'s box in its tree (enlarged: see [`DynamicTree`]).
    pub fn fat_aabb(&self, entity: Entity) -> Option<Aabb> {
        let entry = self.entries.get(entity)?;
        self.trees.get(&entry.scene)?.fat_aabb(entry.proxy)
    }

    /// Bring the tree up to date: `changed` are the entities whose draws
    /// or world transform changed (set or removed); `assets` every watched
    /// asset now, with a fingerprint that changes when it does (a mesh's
    /// bounds, a font's layout); `drawn` what an entity draws now.
    /// Entities waiting for an asset, or whose assets came or changed, are
    /// redone too.
    ///
    /// Every entity its own scene: see [`update_in`](Self::update_in).
    pub fn update(
        &mut self,
        changed: impl IntoIterator<Item = Entity>,
        assets: impl IntoIterator<Item = (Source, u64)>,
        drawn: impl FnMut(Entity) -> Drawn,
    ) {
        self.update_in(changed, assets, drawn, |e| e, false);
    }

    /// [`update`](Self::update), each entity in the tree of its scene
    /// (`scene_of`: its root). `rescope`: parents changed this step, so
    /// entities whose scene isn't what it was move to their new scene's tree.
    pub fn update_in(
        &mut self,
        changed: impl IntoIterator<Item = Entity>,
        assets: impl IntoIterator<Item = (Source, u64)>,
        mut drawn: impl FnMut(Entity) -> Drawn,
        scene_of: impl Fn(Entity) -> Entity,
        rescope: bool,
    ) {
        self.step += 1;
        let step = self.step;
        self.dirty.clear();
        self.dirty.extend(changed);
        self.dirty.append(&mut self.pending);
        if rescope {
            let tree_of = |e: Entity| Some(scene_of(e)).filter(|&root| root != e);
            let moved = self.entries.iter().filter(|(e, entry)| entry.scene != tree_of(*e)).map(|(e, _)| e);
            self.dirty.extend(moved);
        }

        // An asset that's new or other than it was (hot reload): its users
        // are redone. One that's gone is forgotten (its users aren't drawn).
        self.changed_assets.clear();
        for (source, fingerprint) in assets {
            match self.assets.insert(source, (fingerprint, step)) {
                Some((old, _)) if old == fingerprint => {}
                _ => self.changed_assets.push(source),
            }
        }
        self.assets.retain(|_, (_, seen)| *seen == step);
        if !self.changed_assets.is_empty() {
            let changed = &self.changed_assets;
            let users = self.entries.iter().filter(|(_, e)| e.sources.iter().flatten().any(|s| changed.contains(s)));
            self.dirty.extend(users.map(|(entity, _)| entity));
        }

        self.dirty.sort_unstable();
        self.dirty.dedup();
        for i in 0..self.dirty.len() {
            let entity = self.dirty[i];
            let draw = drawn(entity);
            if draw.waiting {
                // Not loaded yet: not drawn either (or drawn by every view).
                // Again next step.
                self.forget(entity);
                self.pending.push(entity);
                continue;
            }
            if !draw.aabb.is_valid() {
                self.forget(entity); // draws nothing
                continue;
            }
            // Its scene's tree; a root itself, the top's.
            let scene = Some(scene_of(entity)).filter(|&root| root != entity);
            if self.entries.get(entity).is_some_and(|entry| entry.scene != scene) {
                self.forget(entity); // into its new scene's tree
            }
            match self.entries.get_mut(entity) {
                Some(entry) => {
                    entry.sources = draw.sources;
                    entry.aabb = draw.aabb;
                    if let Some(tree) = self.trees.get_mut(&scene) {
                        tree.move_proxy(entry.proxy, draw.aabb);
                    }
                }
                None => {
                    let proxy = self.trees.entry(scene).or_default().insert(draw.aabb, entity);
                    self.entries.insert(entity, Entry { proxy, aabb: draw.aabb, sources: draw.sources, scene });
                }
            }
        }
    }

    fn forget(&mut self, entity: Entity) {
        if let Some(entry) = self.entries.remove(entity)
            && let Some(tree) = self.trees.get_mut(&entry.scene)
        {
            tree.remove(entry.proxy);
            if tree.is_empty() {
                self.trees.remove(&entry.scene);
            }
        }
    }
}

/// A mesh's world box: its `local` bounds placed by `world`; a skinned
/// one's, which [pose](crate::Pose) it's in not known, grown by [`SKINNED_MARGIN`] first.
pub fn mesh_bounds(local: Aabb, world: Mat4, skinned: bool) -> Aabb {
    let local = if skinned { local.expanded(Vec3::splat(local.size().max_element() * SKINNED_MARGIN)) } else { local };
    local.transformed(world)
}

/// A skinned mesh's world box: each joint's own (`held`), moved by its skinning
/// matrix, all placed by `world`.
fn posed_bounds(held: &[(u16, Aabb)], matrices: &[Mat4], world: Mat4) -> Aabb {
    let moved = held.iter().filter_map(|(joint, round)| Some(round.transformed(world * *matrices.get(usize::from(*joint))?)));
    moved.fold(Aabb::EMPTY, Aabb::union)
}

/// A mesh's fingerprint: its bounds' bits (a mesh whose box doesn't change
/// needn't redo its users).
fn mesh_fingerprint(bounds: Aabb) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    for v in bounds.min.to_array().into_iter().chain(bounds.max.to_array()) {
        v.to_bits().hash(&mut hasher);
    }
    hasher.finish()
}

/// Keeps the [`SceneBounds`] of everything the scene draws up to date, in
/// its output (tag [`BOUNDS`]): a world box per entity in a bounding
/// volume tree, around all it draws:
///
/// - a [`MeshDraw`]: its mesh's bounds through its [`WorldTransform`]; a
///   [`SkinnedDraw`]: the box of what each joint holds, moved as its
///   [`Pose`] moves the joint;
/// - a [`SpriteDraw`]: its quad ([`SpriteDraw::world_bounds`], whichever
///   way a billboard turns);
/// - a [`TextDraw`] with its [`TextString`]: the string's glyphs laid out
///   with its font, in its transform's XY plane;
/// - a [`Terrain`]: the whole of it, from its lowest to its highest (its
///   patches are culled one by one as they're picked, by `TerrainPrep`).
///
/// Each step it touches only the entities whose draws, pose or world transform
/// changed since the last one (`Changed<T>`, from database load), and those
/// whose mesh or font came or changed.
#[derive(Ports, Default)]
pub struct BoundsTree {
    #[input]
    pub moved: In<Changed<WorldTransform>>,
    #[input]
    pub mesh_draws: In<Changed<MeshDraw>>,
    #[input]
    pub skinned_draws: In<Changed<SkinnedDraw>>,
    #[input]
    pub sprite_draws: In<Changed<SpriteDraw>>,
    #[input]
    pub text_draws: In<Changed<TextDraw>>,
    #[input]
    pub strings: In<Changed<TextString>>,
    #[input]
    pub terrain_changes: In<Changed<Terrain>>,
    #[input]
    pub texture_changes: In<Changed<TextureCollection>>,
    #[input]
    pub draws: In<MeshQuery>,
    #[input]
    pub skinned: In<SkinnedQuery>,
    #[input]
    pub pose_changes: In<Changed<Pose>>,
    #[input]
    pub poses: In<PoseQuery>,
    #[input]
    pub skeletons: In<Assets<SkeletonBackend>>,
    #[input]
    pub sprites: In<SpriteQuery>,
    #[input]
    pub texts: In<TextQuery>,
    #[input]
    pub meshes: In<Assets<MeshBackend>>,
    #[input]
    pub terrains: In<TerrainQuery>,
    #[input]
    pub fonts: In<Assets<FontBackend>>,
    #[input]
    pub heightmaps: In<Assets<HeightmapBackend>>,
    /// Which scene each entity is in: its tree.
    #[input]
    pub parents: In<okami_ecs::ParentQuery>,
    #[input]
    pub reparented: In<Changed<okami_ecs::Parent>>,
    /// The tree, kept here from step to step (not copied: readers borrow it).
    #[output(provides = BOUNDS)]
    pub bounds: Out<SceneBounds>,
    #[state]
    posing: Posing,
}

/// [`BoundsTree`]'s lists for posed meshes, reused each step.
#[derive(Default)]
struct Posing {
    /// The entities whose poses changed, in order; the skinned meshes those move.
    poses: Vec<Entity>,
    moved: Vec<Entity>,
    /// One skeleton's: where its joints are, and its skinning matrices.
    places: Vec<Mat4>,
    matrices: Vec<Mat4>,
}

#[okami_block::block]
impl Block for BoundsTree {
    fn process(&mut self, io: &Io) {
        let (moved, mesh_draws, skinned_draws) =
            (io.read(self.moved), io.read(self.mesh_draws), io.read(self.skinned_draws));
        let (sprite_draws, text_draws, strings) =
            (io.read(self.sprite_draws), io.read(self.text_draws), io.read(self.strings));
        let (draws, skinned, sprites, texts) =
            (io.read(self.draws), io.read(self.skinned), io.read(self.sprites), io.read(self.texts));
        let (draws, skinned, sprites, texts) = (draws.view(), skinned.view(), sprites.view(), texts.view());
        let parents = io.read(self.parents);
        let parents = parents.view();
        let (meshes, fonts) = (io.read(self.meshes), io.read(self.fonts));
        let (meshes, fonts) = (meshes.view(), fonts.view());
        let (terrain_changes, terrains, heightmaps) = (io.read(self.terrain_changes), io.read(self.terrains), io.read(self.heightmaps));
        let (terrains, heightmaps) = (terrains.view(), heightmaps.view());

        let texture_changes = io.read(self.texture_changes);
        let changed = both(&moved).chain(both(&mesh_draws)).chain(both(&skinned_draws));
        let changed = changed.chain(both(&sprite_draws)).chain(both(&text_draws)).chain(both(&strings)).chain(both(&terrain_changes)).chain(both(&texture_changes));
        // A pose moves the meshes on its entity and under it.
        let Posing { poses: posing, moved: posed, places, matrices } = &mut self.posing;
        posing.clear();
        posing.extend(both(&io.read(self.pose_changes)));
        posing.sort_unstable();
        posed.clear();
        if !posing.is_empty() {
            let up = |e: Entity| std::iter::successors(Some(e), |&e| parents.get(e).map(|(p,)| p.get())).take(64);
            posed.extend(skinned.iter().map(|(e, _)| e).filter(|&e| up(e).any(|e| posing.binary_search(&e).is_ok())));
        }
        let changed = changed.chain(posed.iter().copied());
        let (poses, skeletons) = (io.read(self.poses), io.read(self.skeletons));
        let (poses, skeletons) = (poses.view(), skeletons.view());

        let assets = (meshes.iter().map(|(key, mesh)| (Source::Mesh(key), mesh_fingerprint(mesh.bounds))))
            // A font's layout is shared (an `Arc`): a new one, a new font.
            .chain(fonts.iter().map(|(key, font)| (Source::Font(key), Arc::as_ptr(&font.layout) as u64)))
            .chain(heightmaps.iter().map(|(key, map)| (Source::Heightmap(key), Arc::as_ptr(&map.pyramid) as u64)));
        let world = |t: Option<Cow<'_, WorldTransform>>| t.map_or(Mat4::IDENTITY, |w| w.matrix());

        let rescope = !io.read(self.reparented).set().is_empty() || !io.read(self.reparented).removed().is_empty();
        let scene_of = |e: Entity| parents.scene_of(e);
        io.write(self.bounds).update_in(changed, assets, |entity| {
            let mut drawn = Drawn::NOTHING;
            if let Some((draw, transform, _)) = draws.get(entity) {
                let key = draw.mesh.key();
                match meshes.get(key) {
                    Some(mesh) => drawn.add(mesh_bounds(mesh.bounds, world(transform), false), Some(Source::Mesh(key))),
                    None => drawn.wait(Source::Mesh(key)),
                }
            }
            if let Some((draw, transform, _)) = skinned.get(entity) {
                let key = draw.mesh.key();
                match (meshes.get(key), skeletons.get(draw.skeleton.key())) {
                    (Some(mesh), Some(skeleton)) => {
                        let pose = skinned.world().and_then(|w| w.marked_by::<Pose>(entity)).and_then(|e| poses.get(e));
                        matrices.clear();
                        skeleton.skeleton.skinning_matrices(pose.as_ref().map_or(&[], |(p,)| p.joints()), places, matrices);
                        drawn.add(posed_bounds(&mesh.held, matrices, world(transform)), Some(Source::Mesh(key)));
                    }
                    _ => drawn.wait(Source::Mesh(key)),
                }
            }
            if let Some((draw, transform, _)) = sprites.get(entity) {
                drawn.add(draw.world_bounds(world(transform)), None);
            }
            if let Some((draw, string, transform, _)) = texts.get(entity) {
                let font = draw.font.key();
                match fonts.get(font) {
                    Some(backend) => {
                        if let Some([x0, y0, x1, y1]) = backend.layout.bounds(string.as_str(), draw.align) {
                            let local = Aabb::new(Vec3::new(x0, y0, 0.0), Vec3::new(x1, y1, 0.0));
                            let em = Mat4::from_scale(Vec3::splat(draw.size));
                            drawn.add(local.transformed(world(transform) * em), Some(Source::Font(font)));
                        } else {
                            drawn.add(Aabb::EMPTY, Some(Source::Font(font)));
                        }
                    }
                    None => drawn.wait(Source::Font(font)),
                }
            }
            if let Some((terrain, textures, transform, _)) = terrains.get(entity)
                && let Some(texture) = textures.height()
            {
                let key = texture.file.key();
                match heightmaps.get(key) {
                    Some(file) => {
                        let ground = terrain.ground(world(transform));
                        let bounds = ground.within(texture.changed().unwrap_or(&file.now).range());
                        drawn.add(bounds.repaired().transformed(ground.world), Some(Source::Heightmap(key)));
                    }
                    None => drawn.wait(Source::Heightmap(key)),
                }
            }
            drawn
        }, scene_of, rescope);
    }
}

/// Both lists of a `Changed<T>`: every entity whose `T` changed.
fn both<T>(changed: &Changed<T>) -> impl Iterator<Item = Entity> + '_ {
    changed.set().iter().chain(changed.removed()).copied()
}

// ---- what each view sees -----------------------------------------------------------

/// Which frustums see each entity this frame ([`Visibility`]'s output, tag
/// [`VISIBLE`]): a bit per frustum ([`FrameInfo::frustums`]: every view's
/// camera and cascades).
///
/// A frustum sees only entities of its view's scene
/// (docs/design/scene-forest.md); of those, with culling on, what's in its
/// frustum in the scene's tree. An entity without a box (not in a tree: a
/// mesh not loaded) isn't culled.
#[derive(Clone, Debug, Default)]
pub struct Visible {
    /// By entity index: a bit per frustum that sees it, and per frustum that draws any of it.
    masks: Vec<(u64, u64)>,
    /// Those seen: only their masks aren't 0.
    seen: Vec<Entity>,
    frustums: usize,
    /// What's drawn in part ([`VisibleRange`](crate::VisibleRange)), by entity: how much, in which frustums.
    fading: HashMap<Entity, Vec<(Fade, u64)>>,
}

impl Visible {
    /// How many frustums this frame has (0 while there's nothing to draw into).
    pub fn frustums(&self) -> usize {
        self.frustums
    }

    /// The frustums that see `entity`, a bit each (bit `f` for frustum `f`).
    /// What's fading counts while there's more than half of it.
    pub fn mask(&self, entity: Entity) -> u64 {
        self.masks.get(entity.index() as usize).map_or(0, |m| m.0)
    }

    /// Leave out what's too small on the screen to be worth drawing
    /// ([`MeshSettings::smallest`](crate::MeshSettings)).
    fn leave_out_small(&mut self, bounds: &SceneBounds, lenses: &Lenses) {
        let mut judges = Judges::default();
        for &entity in &self.seen {
            if let Some(aabb) = bounds.aabb(entity) {
                let (mask, any) = &mut self.masks[entity.index() as usize];
                *mask = judges.of(*mask, lenses).iter().filter(|(camera, _)| lenses.big_enough(&aabb, *camera)).fold(0, |mask, (_, its)| mask | its);
                *any = *mask;
            }
        }
    }

    /// How `entity` is drawn in those of the frustums `wanted` that see it: `each(how much of it,
    /// frustums)` for every different fade, nearly always once. `fades`: whether
    /// its material can ([`MaterialBackend`](crate::MaterialBackend)); if not, it's all of it or nothing.
    pub(crate) fn drawn(&self, entity: Entity, wanted: u64, fades: bool, mut each: impl FnMut(Fade, u64)) {
        let fading = if fades { self.fading.get(&entity).map_or(&[][..], |f| f) } else { &[] };
        let whole = fading.iter().fold(self.mask(entity), |mask, (_, frustums)| mask & !frustums) & wanted;
        let parts = fading.iter().map(|&(fade, frustums)| (fade, frustums & wanted));
        std::iter::once((Fade::WHOLE, whole)).chain(parts).filter(|&(_, f)| f != 0).for_each(|(fade, f)| each(fade, f));
    }

    /// The frustums drawing any of `entity`, however little.
    pub fn any(&self, entity: Entity) -> u64 {
        self.masks.get(entity.index() as usize).map_or(0, |m| m.1)
    }

    /// Leave out what's nearer or further than it's to be seen from
    /// ([`VisibleRange`](crate::VisibleRange)), and note what's coming or going. The last to
    /// leave anything out.
    fn leave_out_of_range(&mut self, world: &World, lenses: &Lenses, all: &Everything, scratch: &mut RangeScratch) {
        if all.ranges.is_empty() {
            return;
        }
        scratch.restart(all.ranges.len());
        let mut judges = Judges::default();
        for &entity in &self.seen {
            let Some(drawable) = all.get(entity).filter(|d| d.range != NONE) else { continue };
            let (mask, any) = &mut self.masks[entity.index() as usize];
            let mut parts: Vec<(Fade, u64)> = Vec::new();
            for &(camera, frustums) in judges.of(*mask, lenses) {
                let fade = scratch.fade(drawable.range, camera, world, lenses, all);
                if fade.is_none() {
                    *any &= !frustums;
                }
                if !fade.is_some_and(Fade::mostly) {
                    *mask &= !frustums;
                }
                let Some(fade) = fade.filter(|&fade| fade != Fade::WHOLE) else { continue };
                match parts.iter_mut().find(|(same, _)| *same == fade) {
                    Some((_, both)) => *both |= frustums,
                    None => parts.push((fade, frustums)),
                }
            }
            if !parts.is_empty() {
                self.fading.insert(entity, parts);
            }
        }
    }

    /// Whether frustum `f` sees `entity`.
    pub fn sees(&self, f: usize, entity: Entity) -> bool {
        f < MAX_FRUSTUMS && self.mask(entity) & (1 << f) != 0
    }

    /// Recompute for `frustums`, of `all`: with `cull`, by walking each
    /// frustum's scene's tree in `bounds` (each frustum's hits in
    /// `scratch`, kept between frames), and only what's hit is looked at;
    /// else every frustum sees all of its scene.
    pub fn compute(&mut self, bounds: &SceneBounds, frustums: &[SeenBy], cull: bool, all: &Everything, scratch: &mut VisibilityScratch) {
        let frustums = &frustums[..frustums.len().min(MAX_FRUSTUMS)];
        self.frustums = frustums.len();
        for entity in self.seen.drain(..) {
            self.masks[entity.index() as usize] = (0, 0);
        }
        self.fading.clear();
        // Which frustums each scene's entities are seen by at all.
        let mut everywhere = 0u64;
        scratch.scenes.clear();
        let mut layers = [0u64; crate::MAX_LAYERS];
        for (f, SeenBy { scene, layers: seen, .. }) in frustums.iter().enumerate() {
            for (layer, mask) in layers.iter_mut().enumerate() {
                *mask |= (seen >> layer & 1) << f;
            }
            match scene {
                Some(root) => *scratch.scenes.entry(*root).or_default() |= 1 << f,
                None => everywhere |= 1 << f,
            }
        }
        scratch.by_scene.clear();
        scratch.by_scene.extend(all.scenes.iter().map(|root| everywhere | scratch.scenes.get(root).copied().unwrap_or(0)));
        let scenes = &scratch.by_scene;
        let mut see = |drawable: &Drawable, hit: u64| {
            let mask = scenes[drawable.scene as usize] & layers.get(drawable.layer).copied().unwrap_or(0) & hit;
            if mask != 0 {
                *slot(&mut self.masks, drawable.entity) = (mask, mask);
                self.seen.push(drawable.entity);
            }
        };
        if cull {
            scratch.per_frustum.resize_with(frustums.len(), Default::default);
            // Layers through one camera share its walk: the first's.
            scratch.walked.clear();
            scratch.walked.extend((0..frustums.len()).map(|f| {
                let same = |a: &SeenBy, b: &SeenBy| a.frustum == b.frustum && a.scene == b.scene;
                (0..f).find(|&g| same(&frustums[g], &frustums[f])).unwrap_or(f)
            }));
            let walked = &scratch.walked;
            // The frustums side by side: each walks its scene's tree (or all).
            scratch.per_frustum[..frustums.len()].par_iter_mut().zip(frustums).enumerate().for_each(|(f, ((stack, hits), by))| {
                hits.clear();
                if walked[f] != f {
                    return;
                }
                let SeenBy { frustum, scene, .. } = by;
                let mut walk = |tree: &DynamicTree<Entity>| tree.query_frustum(frustum, stack, |_, entity| hits.push(entity));
                match scene {
                    // Its scene's tree, and the top's (its root may draw).
                    Some(root) => [Some(*root), None].into_iter().filter_map(|t| bounds.tree(t)).for_each(&mut walk),
                    None => bounds.trees().for_each(|(_, tree)| walk(tree)),
                }
            });
            for (f, (_, hits)) in scratch.per_frustum[..frustums.len()].iter().enumerate() {
                let sharing = scratch.walked.iter().enumerate().filter(|&(_, &w)| w == f).fold(0u64, |mask, (g, _)| mask | 1 << g);
                for &entity in hits {
                    let hit = slot(&mut scratch.hits, entity);
                    if *hit == 0 {
                        scratch.hit.push(entity);
                    }
                    *hit |= sharing;
                }
            }
            for entity in scratch.hit.drain(..) {
                let hit = std::mem::take(&mut scratch.hits[entity.index() as usize]);
                if let Some(drawable) = all.get(entity) {
                    see(drawable, hit);
                }
            }
            all.boxless.iter().for_each(|&at| see(&all.entities[at as usize], u64::MAX));
        } else {
            all.entities.iter().for_each(|drawable| see(drawable, u64::MAX));
        }
    }
}

/// No place in a list.
const NONE: u32 = u32::MAX;

/// Every entity that may be drawn, as [`Visible::compute`] asks of them: kept from
/// frame to frame, as making it goes through all of them.
#[derive(Default)]
pub struct Everything {
    entities: Vec<Drawable>,
    /// By entity index: its place in `entities`, or [`NONE`].
    places: Vec<u32>,
    /// The places of those without a box, which aren't culled.
    boxless: Vec<u32>,
    /// Their scenes, by root.
    scenes: Vec<Entity>,
    /// What has a [`VisibleRange`], and the place here of the nearest above it that does.
    ranges: Vec<(Entity, u32)>,
    /// What it was made from.
    of: Option<([u64; 10], Layers)>,
    /// For making it.
    there: Vec<Entity>,
    found: Vec<Option<(Entity, Entity, usize)>>,
    /// By entity index: its place in `ranges`, if it has one.
    range_places: Vec<u32>,
}

struct Drawable {
    entity: Entity,
    /// Its scene, by its place in [`Everything::scenes`].
    scene: u32,
    layer: usize,
    /// The place in [`Everything::ranges`] of its own or the nearest above it, or [`NONE`].
    range: u32,
}

impl Everything {
    /// `entities`, each with its scene's root and its layer; those with a box are in `bounds`.
    pub fn new(bounds: &SceneBounds, entities: impl IntoIterator<Item = (Entity, Entity, usize)>) -> Self {
        let mut all = Self::default();
        all.list(bounds, entities);
        all
    }

    fn list(&mut self, bounds: &SceneBounds, entities: impl IntoIterator<Item = (Entity, Entity, usize)>) {
        self.entities.clear();
        self.places.clear();
        self.boxless.clear();
        self.scenes.clear();
        self.ranges.clear();
        let mut scenes: HashMap<Entity, u32> = HashMap::new();
        for (entity, root, layer) in entities {
            // (Nearly always the one before's.)
            let scene = match self.entities.last() {
                Some(last) if self.scenes[last.scene as usize] == root => last.scene,
                _ => *scenes.entry(root).or_insert_with(|| {
                    self.scenes.push(root);
                    self.scenes.len() as u32 - 1
                }),
            };
            let place = self.entities.len() as u32;
            *place_of(&mut self.places, entity) = place;
            if !bounds.contains(entity) {
                self.boxless.push(place);
            }
            self.entities.push(Drawable { entity, scene, layer, range: NONE });
        }
    }

    /// Bring it up to date with `world`, if anything it goes by changed: what there is, what's
    /// under what, hidden or in which layer, and what has a box or a range.
    fn refresh(&mut self, world: &World, bounds: &SceneBounds, layers: &Layers) {
        let [a, b, c, d, e, f] = world.hiding();
        let shapes = [a, b, c, d, e, f, world.shape(), world.written_of::<Layer>(), world.shape_of::<VisibleRange>(), bounds.entries.shape()];
        if self.of.as_ref().is_some_and(|(of, its)| *of == shapes && its == layers) {
            return;
        }
        self.of = Some((shapes, layers.clone()));
        // (Each asks of everything above it: side by side.)
        self.found.clear();
        self.there.clear();
        self.there.extend(world.entities());
        let drawn = |&entity: &Entity| (!world.is_hidden(entity)).then(|| (entity, world.scene_of(entity), layers.of(world, entity)));
        self.there.par_iter().with_min_len(1000).map(drawn).collect_into_vec(&mut self.found);
        let found = std::mem::take(&mut self.found);
        self.list(bounds, found.iter().copied().flatten());
        self.found = found;
        let Some(ranged) = world.storage::<VisibleRange>().filter(|ranged| !ranged.is_empty()) else { return };
        for (place, &entity) in ranged.entities().iter().enumerate() {
            *place_of(&mut self.range_places, entity) = place as u32;
        }
        let places = &self.range_places;
        let nth = |entity, n| world.all_marked_by::<VisibleRange>(entity).nth(n).map_or(NONE, |e| places[e.index() as usize]);
        self.ranges.extend(ranged.entities().iter().map(|&e| (e, nth(e, 1))));
        self.entities.par_iter_mut().with_min_len(1000).for_each(|drawable| drawable.range = nth(drawable.entity, 0));
    }

    fn get(&self, entity: Entity) -> Option<&Drawable> {
        let &place = self.places.get(entity.index() as usize)?;
        self.entities.get(place as usize).filter(|d| d.entity == entity)
    }
}

/// By which cameras what the frustums see is judged ([`Lenses::camera`]): the same few
/// for nearly everything, one after another.
#[derive(Default)]
struct Judges {
    /// For what these frustums see: each camera, and those of them it decides for.
    seen: u64,
    cameras: Vec<(usize, u64)>,
}

impl Judges {
    fn of(&mut self, seen: u64, lenses: &Lenses) -> &[(usize, u64)] {
        if self.seen != seen {
            self.seen = seen;
            self.cameras.clear();
            for f in bits(seen) {
                let camera = lenses.camera(f, seen);
                match self.cameras.iter_mut().find(|(c, _)| *c == camera) {
                    Some((_, its)) => *its |= 1 << f,
                    None => self.cameras.push((camera, 1 << f)),
                }
            }
        }
        &self.cameras
    }
}

/// How much is seen of what has each of [`Everything::ranges`], worked out once a frame
/// for each and not for everything under it.
#[derive(Default)]
struct RangeScratch {
    /// By range: for which camera (by frustum) it was last worked out, and how much. (Nearly always
    /// the only one that asks: a view's cascades go by its camera.)
    last: Vec<(u32, Option<Fade>)>,
}

impl RangeScratch {
    fn restart(&mut self, ranges: usize) {
        self.last.clear();
        self.last.resize(ranges, (NONE, None));
    }

    fn fade(&mut self, range: u32, camera: usize, world: &World, lenses: &Lenses, all: &Everything) -> Option<Fade> {
        let (last, fade) = self.last[range as usize];
        if last == camera as u32 {
            return fade;
        }
        let (ranged, above) = all.ranges[range as usize];
        let own = lenses.seen_of(world, ranged, camera);
        let fade = match (own, above) {
            (Some(own), NONE) => Some(own),
            (Some(own), above) => self.fade(above, camera, world, lenses, all).map(|above| own.least(above)),
            (None, _) => None,
        };
        self.last[range as usize] = (camera as u32, fade);
        fade
    }
}

/// `entity`'s place, `places` (by entity index) grown to hold it.
fn place_of(places: &mut Vec<u32>, entity: Entity) -> &mut u32 {
    let i = entity.index() as usize;
    if places.len() <= i {
        places.resize(i + 1, NONE);
    }
    &mut places[i]
}

/// A frustum, and what it could see ([`Visible::compute`]).
#[derive(Clone, Copy, Debug)]
pub struct SeenBy {
    pub frustum: Frustum,
    /// The scene its view shows, by its root (`None`: every scene).
    pub scene: Option<Entity>,
    /// The layers, a bit each ([`Layers`](crate::Layers)).
    pub layers: u64,
}

/// `entity`'s mask, the masks grown to hold it. (A function, not a
/// closure: a closure can't say its result borrows from its argument.)
fn slot<T: Clone + Default>(masks: &mut Vec<T>, entity: Entity) -> &mut T {
    let i = entity.index() as usize;
    if masks.len() <= i {
        masks.resize(i + 1, T::default());
    }
    &mut masks[i]
}

/// [`Visible::compute`]'s working memory, kept between frames.
#[derive(Default)]
pub struct VisibilityScratch {
    per_frustum: Vec<(QueryStack, Vec<Entity>)>,
    /// By frustum: whose walk is its.
    walked: Vec<usize>,
    /// By entity index: the frustums whose walk hit it (0 again once it's been seen to).
    hits: Vec<u64>,
    /// What was hit.
    hit: Vec<Entity>,
    /// By scene root: the frustums of the views showing it.
    scenes: HashMap<Entity, u64>,
    /// The same by place in [`Everything`]'s, with those showing every scene.
    by_scene: Vec<u64>,
}

/// Works out what each frustum of the frame sees ([`FrameInfo::frustums`]:
/// every view's camera and shadow cascades): walks its view's scene's
/// bounds tree once per frustum, the frustums side by side, and outputs
/// [`Visible`] (tag [`VISIBLE`]). One block for every frustum: how many
/// views and cascades there are can change while running. With culling off
/// ([`VisibilitySettings::cull`]), every frustum sees all of its scene. Of
/// its layers, always: a camera's one ([`Layer`](crate::Layer)), and those
/// casting shadows in a cascade's.
#[derive(Ports, Default)]
pub struct Visibility {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = BOUNDS)]
    pub bounds: In<SceneBounds>,
    /// Which scene each entity is in: a view sees only its own.
    #[input]
    pub parents: In<okami_ecs::ParentQuery>,
    #[output(provides = VISIBLE)]
    pub visible: Out<Visible>,
    #[state]
    all: Everything,
    #[state]
    scratch: VisibilityScratch,
    #[state]
    ranges: RangeScratch,
}

#[okami_block::block]
impl Block for Visibility {
    fn process(&mut self, io: &Io) {
        let frame = io.read(self.frame);
        let mut visible = io.write(self.visible);
        let Some(frame) = &*frame else {
            *visible = Visible::default();
            return;
        };
        let frustums: Vec<_> = frame
            .frustums
            .iter()
            .map(|f| SeenBy { frustum: f.frustum, scene: frame.views[f.view].scene, layers: f.layers })
            .collect();
        let parents = io.read(self.parents);
        let parents = parents.view();
        let bounds = io.read(self.bounds);
        match parents.world() {
            Some(world) => self.all.refresh(world, &bounds, &frame.layers),
            None => self.all = Everything::default(),
        }
        visible.compute(&bounds, &frustums, frame.visibility.cull, &self.all, &mut self.scratch);
        let lenses = Lenses::new(frame);
        if frame.visibility.cull && frame.views.iter().any(|v| v.meshes.smallest > 0.0) {
            visible.leave_out_small(&bounds, &lenses);
        }
        if let Some(world) = parents.world() {
            visible.leave_out_of_range(world, &lenses, &self.all, &mut self.ranges);
        }
    }
}

/// Draws what's culled by, while VS Code's Debugging tab has it on: *Culling
/// bounds* (or [`VisibilitySettings::show_bounds`]), every entity's own box
/// in green; *Culling bounds (TLAS)* (or [`VisibilitySettings::show_tree`]),
/// the bounding volume tree: its leaves, those boxes enlarged, in yellow,
/// and every branch tinted by its height (blue low, magenta high). And,
/// whenever the scene has a [`CullCamera`](crate::CullCamera), the
/// frustum it culls with, in orange. As debug drawing (output tag
/// [`BOUNDS_DRAW`], drawn with the sim's).
#[derive(Ports, Default)]
pub struct ShowBounds {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input(requests = BOUNDS)]
    pub bounds: In<SceneBounds>,
    #[inbox(requests = VISUALIZERS)]
    pub chosen: Inbox<Visualizers>,
    #[output(provides = BOUNDS_DRAW)]
    pub draw: Out<DebugDraw>,
    #[state]
    shown: Visualizers,
}

#[okami_block::block]
impl Block for ShowBounds {
    fn process(&mut self, io: &Io) {
        if let Some(newest) = io.receive(self.chosen).last() {
            self.shown = newest;
        }
        let mut draw = io.write(self.draw);
        *draw = DebugDraw::default();
        let frame = io.read(self.frame);
        let Some(frame) = &*frame else { return };
        // Each cull camera's frustum in its view's scene (or, in a view of
        // the whole world, the camera's own: every such view draws it).
        for view in &frame.views {
            if let Some((camera, view_proj)) = view.cull_camera {
                draw.scene(view.scene.unwrap_or(camera)).frustum(view_proj, glam::Vec4::new(1.0, 0.55, 0.1, 1.0));
            }
        }
        let show_bounds = frame.visibility.show_bounds || self.shown.has(visualizers::BOUNDS);
        let show_tree = frame.visibility.show_tree || self.shown.has(visualizers::BOUNDS_TREE);
        if !show_bounds && !show_tree {
            return;
        }
        let bounds = io.read(self.bounds);
        if show_tree {
            draw_trees(&mut draw, &bounds);
        }
        // Last, over the tree's leaves (a little bigger).
        if show_bounds {
            let mut boxes: Vec<_> = bounds.boxes().collect();
            boxes.sort_unstable_by_key(|&(entity, ..)| entity); // the same order every frame
            for (entity, scene, aabb) in boxes {
                draw.scene(scene.unwrap_or(entity)).aabb(aabb.min, aabb.max, glam::Vec4::new(0.2, 1.0, 0.3, 1.0));
            }
        }
    }
}

/// Every tree of `bounds`: its leaves yellow, its branches tinted by height.
fn draw_trees(draw: &mut DebugDraw, bounds: &SceneBounds) {
    let leaf = glam::Vec4::new(1.0, 0.85, 0.2, 1.0);
    let branch = |height: u32, tallest: f32| {
        let t = height as f32 / tallest;
        glam::Vec4::new(0.3 + 0.7 * t, 0.4 * (1.0 - t), 1.0, 0.35 + 0.4 * t)
    };
    for (root, tree) in bounds.trees() {
        let tallest = tree.height().max(1) as f32;
        match root {
            // A scene's tree, whole, in its scene.
            Some(root) => {
                let scene = draw.scene(root);
                tree.for_each_node(|aabb, height| {
                    scene.aabb(aabb.min, aabb.max, if height == 0 { leaf } else { branch(height, tallest) });
                });
            }
            // The top-level entities' shared tree: each leaf a scene of
            // its own, drawn in it; the branches span those scenes, so
            // they go with the last leaf's (a view of the whole world,
            // where they mean something, draws every scene's).
            None => {
                let Some(all) = tree.root_bounds() else { continue };
                let mut leaves = Vec::new();
                tree.query_aabb(all, &mut okami_geometry::QueryStack::default(), |id, entity| {
                    leaves.extend(tree.fat_aabb(id).map(|aabb| (entity, aabb)));
                });
                let Some(&(last, _)) = leaves.last() else { continue };
                for &(entity, aabb) in &leaves {
                    draw.scene(entity).aabb(aabb.min, aabb.max, leaf);
                }
                // Then the branches, over the leaves (scenes' drawing is
                // drawn in the order they were first drawn into).
                let scene = draw.scene(last);
                tree.for_each_node(|aabb, height| {
                    if height > 0 {
                        scene.aabb(aabb.min, aabb.max, branch(height, tallest));
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Vec3, camera};
    use okami_ecs::World;

    fn key(n: u32) -> AssetKey {
        AssetKey::new(n, 0)
    }

    fn unit() -> Aabb {
        Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5))
    }

    fn at(x: f32) -> Mat4 {
        Mat4::from_translation(Vec3::new(x, 0.0, 0.0))
    }

    /// Looking down -Z from z = 10 at the origin; x from about -4 to 4 at z = 0.
    fn camera() -> Frustum {
        let proj = camera::rh::proj::directx::perspective(0.8, 1.0, 0.1, 100.0);
        Frustum::from_view_proj(proj * camera::rh::view::look_at_mat4(Vec3::Z * 10.0, Vec3::ZERO, Vec3::Y))
    }

    /// A made-up scene: meshes' bounds by key, and which mesh each entity
    /// draws where. `assets` and `drawn` give them to `update` as
    /// `BoundsTree` does.
    #[derive(Default)]
    struct Scene {
        meshes: HashMap<AssetKey, Aabb>,
        placed: HashMap<Entity, (AssetKey, Mat4)>,
    }

    impl Scene {
        fn assets(&self) -> Vec<(Source, u64)> {
            self.meshes.iter().map(|(&key, &b)| (Source::Mesh(key), mesh_fingerprint(b))).collect()
        }

        fn drawn(&self, entity: Entity) -> Drawn {
            let mut drawn = Drawn::NOTHING;
            if let Some(&(key, world)) = self.placed.get(&entity) {
                match self.meshes.get(&key) {
                    Some(&local) => drawn.add(mesh_bounds(local, world, false), Some(Source::Mesh(key))),
                    None => drawn.wait(Source::Mesh(key)),
                }
            }
            drawn
        }

        fn update(&self, bounds: &mut SceneBounds, changed: impl IntoIterator<Item = Entity>) {
            bounds.update(changed, self.assets(), |e| self.drawn(e));
        }
    }

    #[test]
    fn only_what_changed_is_touched_and_meshes_come_late() {
        let mut world = World::new();
        let (a, b, c) = (world.spawn(), world.spawn(), world.spawn());
        let mut scene = Scene::default();
        scene.placed.insert(a, (key(1), at(0.0)));
        scene.placed.insert(b, (key(2), at(20.0)));
        scene.meshes.insert(key(1), unit());
        let mut bounds = SceneBounds::default();

        // Mesh 2 isn't loaded yet: b waits.
        scene.update(&mut bounds, [a, b, c]);
        assert!(bounds.contains(a) && !bounds.contains(b) && !bounds.contains(c));
        // It loads: b gets its box without being "changed".
        scene.meshes.insert(key(2), unit());
        scene.update(&mut bounds, []);
        assert!(bounds.contains(b));
        assert!(bounds.fat_aabb(b).unwrap().contains_point(Vec3::new(20.0, 0.0, 0.0)));
        // Its own box is as big as it is, where it is now; the tree's holds it.
        let (.., own) = bounds.boxes().find(|&(e, ..)| e == b).unwrap();
        assert_eq!((own.center(), own.size()), (Vec3::new(20.0, 0.0, 0.0), Vec3::ONE));
        assert!(bounds.fat_aabb(b).unwrap().contains(own));

        // a moves, but nobody says so: its box stays (only changes are read).
        scene.placed.get_mut(&a).unwrap().1 = at(50.0);
        scene.update(&mut bounds, []);
        assert!(bounds.fat_aabb(a).unwrap().contains_point(Vec3::ZERO));
        scene.update(&mut bounds, [a]);
        assert!(bounds.fat_aabb(a).unwrap().contains_point(Vec3::new(50.0, 0.0, 0.0)));

        // Mesh 1 reloads bigger: its user is redone.
        let big = Aabb::new(Vec3::splat(-5.0), Vec3::splat(5.0));
        scene.meshes.insert(key(1), big);
        scene.update(&mut bounds, []);
        assert!(bounds.fat_aabb(a).unwrap().contains(big.transformed(at(50.0))));

        // b's draw goes.
        scene.placed.remove(&b);
        scene.update(&mut bounds, [b]);
        assert!(!bounds.contains(b));
        assert_eq!(bounds.len(), 1);
        for (_, tree) in bounds.trees() {
            tree.validate().unwrap();
        }
    }

    #[test]
    fn skinned_boxes_are_grown() {
        // Half the longest side (1) on every side: out to 1.0.
        let grown = mesh_bounds(unit(), Mat4::IDENTITY, true);
        assert!(grown.contains(Aabb::new(Vec3::splat(-1.0), Vec3::splat(1.0))));
        assert_eq!(mesh_bounds(unit(), Mat4::IDENTITY, false), unit());
    }

    #[test]
    fn a_posed_box_holds_what_its_joints_hold() {
        let far = Aabb::new(Vec3::splat(2.0), Vec3::splat(3.0));
        let held = [(0, unit()), (2, far)];
        let matrices = [at(1.0), at(99.0), at(5.0)];
        let posed = posed_bounds(&held, &matrices, at(10.0));
        assert_eq!((posed.min, posed.max), (Vec3::new(10.5, -0.5, -0.5), Vec3::new(18.0, 3.0, 3.0)));
        assert!(!posed_bounds(&[], &matrices, at(0.0)).is_valid());
    }

    #[test]
    fn an_entity_box_holds_all_it_draws_and_waits_for_its_assets() {
        let mut world = World::new();
        let (both, text) = (world.spawn(), world.spawn());
        let font = Source::Font(key(7));
        let mut font_there = false;
        let mut bounds = SceneBounds::default();
        let update = |bounds: &mut SceneBounds, changed: &[Entity], font_there: bool| {
            let assets = font_there.then_some((font, 1));
            bounds.update(changed.iter().copied(), assets, |e| {
                let mut drawn = Drawn::NOTHING;
                if e == both {
                    // A mesh at the origin and a sprite-like box far off.
                    drawn.add(unit(), Some(Source::Mesh(key(1))));
                    drawn.add(unit().transformed(at(10.0)), None);
                }
                if e == text {
                    match font_there {
                        true => drawn.add(unit().transformed(at(-10.0)), Some(font)),
                        false => drawn.wait(font),
                    }
                }
                drawn
            });
        };
        update(&mut bounds, &[both, text], font_there);
        let fat = bounds.fat_aabb(both).unwrap();
        assert!(fat.contains_point(Vec3::ZERO) && fat.contains_point(Vec3::new(10.0, 0.0, 0.0)));
        assert!(!bounds.contains(text), "its font isn't there: no box yet");

        font_there = true;
        update(&mut bounds, &[], font_there);
        assert!(bounds.fat_aabb(text).unwrap().contains_point(Vec3::new(-10.0, 0.0, 0.0)), "redone once it came");
    }

    #[test]
    fn drawn_watches_each_source_once() {
        let mut drawn = Drawn::NOTHING;
        drawn.add(unit(), Some(Source::Mesh(key(1))));
        drawn.add(unit(), Some(Source::Mesh(key(1))));
        drawn.wait(Source::Font(key(2)));
        assert_eq!(drawn.sources, [Some(Source::Mesh(key(1))), Some(Source::Font(key(2))), None]);
        assert!(drawn.waiting);
    }

    #[test]
    fn hidden_entities_and_what_is_under_them_are_not_drawn() {
        let mut world = World::new();
        let (root, lamp, light, other) = (world.spawn(), world.spawn(), world.spawn(), world.spawn());
        world.insert(lamp, okami_ecs::Parent::new(root));
        world.insert(light, okami_ecs::Parent::new(lamp));
        world.insert(other, okami_ecs::Parent::new(root));
        // (All but the hidden, which no frustum sees, so no pass draws or picks them.)
        let mut all = Everything::default();
        let mut drawn = |world: &World| {
            all.refresh(world, &SceneBounds::default(), &Layers::default());
            all.entities.iter().map(|d| (d.entity, all.scenes[d.scene as usize])).collect::<Vec<_>>()
        };
        assert_eq!(drawn(&world).len(), 4);
        world.insert(lamp, okami_ecs::Hidden {});
        assert_eq!(drawn(&world), [(root, root), (other, root)], "the lamp and its light left out");
        world.remove::<okami_ecs::Hidden>(lamp);
        assert_eq!(drawn(&world).len(), 4, "drawn again");
        world.insert(lamp, okami_ecs::Disabled {});
        assert_eq!(drawn(&world).len(), 4, "disabled: not simulated, still seen");
        world.insert(lamp, okami_ecs::PlayedBy { player: 2 });
        assert_eq!(drawn(&world), [(root, root), (other, root)], "a player nobody plays");
    }

    fn by(frustum: Frustum, scene: Option<Entity>) -> SeenBy {
        SeenBy { frustum, scene, layers: 1 }
    }

    /// Two layers through one camera, and a cascade only the first casts in.
    #[test]
    fn a_frustum_sees_only_its_layers() {
        let mut world = World::new();
        let [wall, weapon, behind] = std::array::from_fn(|_| world.spawn());
        let mut scene = Scene::default();
        scene.meshes.insert(key(1), unit());
        let places = [(wall, at(0.0)), (weapon, at(0.0)), (behind, Mat4::from_translation(Vec3::Z * 20.0))];
        scene.placed.extend(places.map(|(e, world)| (e, (key(1), world))));
        let mut bounds = SceneBounds::default();
        scene.update(&mut bounds, places.map(|(e, _)| e));
        let frustums = [0b01, 0b10, 0b01].map(|layers| SeenBy { layers, ..by(camera(), None) });
        let (mut visible, mut scratch) = (Visible::default(), VisibilityScratch::default());
        for cull in [true, false] {
            visible.compute(&bounds, &frustums, cull, &Everything::new(&bounds, [(wall, wall, 0), (weapon, weapon, 1), (behind, behind, 1)]), &mut scratch);
            assert_eq!((visible.mask(wall), visible.mask(weapon)), (0b101, 0b010), "cull: {cull}");
            assert_eq!(visible.mask(behind), if cull { 0 } else { 0b010 });
        }
        visible.compute(&bounds, &frustums, true, &Everything::new(&bounds, [(wall, wall, 99)]), &mut scratch);
        assert_eq!(visible.mask(wall), 0, "a layer there isn't");
    }

    #[test]
    fn each_view_sees_what_is_in_its_frustum() {
        let mut world = World::new();
        let (seen, beside, behind, untracked) = (world.spawn(), world.spawn(), world.spawn(), world.spawn());
        let mut scene = Scene::default();
        scene.meshes.insert(key(1), unit());
        let places = [(seen, at(0.0)), (beside, at(30.0)), (behind, Mat4::from_translation(Vec3::Z * 20.0))];
        scene.placed.extend(places.map(|(e, world)| (e, (key(1), world))));
        let mut bounds = SceneBounds::default();
        scene.update(&mut bounds, places.map(|(e, _)| e));

        // View 1: a box around x = 30, like a cascade's.
        let ortho = camera::rh::proj::directx::orthographic(-2.0, 2.0, -2.0, 2.0, 0.0, 20.0);
        let side = Frustum::from_view_proj(
            ortho * camera::rh::view::look_at_mat4(Vec3::new(30.0, 10.0, 0.0), Vec3::new(30.0, 0.0, 0.0), -Vec3::Z),
        );
        let mut visible = Visible::default();
        let mut scratch = VisibilityScratch::default();
        assert_eq!(bounds.trees().count(), 1, "every entity at the top: one tree, the top's");
        // Every entity at the top: each its own scene, the frustums
        // showing them all.
        let all = [seen, beside, behind, untracked].map(|e| (e, e, 0));
        let all = &Everything::new(&bounds, all);
        visible.compute(&bounds, &[by(camera(), None), by(side, None)], true, all, &mut scratch);
        assert_eq!(visible.frustums(), 2);
        assert_eq!(visible.mask(seen), 0b01);
        assert_eq!(visible.mask(beside), 0b10);
        assert_eq!(visible.mask(behind), 0b00);
        assert_eq!(visible.mask(untracked), 0b11, "not in the tree: never culled");
        assert!(visible.sees(0, seen) && !visible.sees(0, beside));

        // Next frame, one frustum: nothing left over from the last.
        visible.compute(&bounds, &[by(side, None)], true, all, &mut scratch);
        assert_eq!((visible.mask(seen), visible.mask(beside)), (0, 0b01));

        // Culling off: each frustum sees all of what it shows.
        visible.compute(&bounds, &[by(camera(), None)], false, all, &mut scratch);
        assert_eq!(visible.mask(behind), 0b01);
    }

    /// A frustum sees only its view's scene: its tree, and nothing of
    /// another scene, culled or not.
    #[test]
    fn a_frustum_sees_only_its_scene() {
        let mut world = World::new();
        let (here, there, a, b) = (world.spawn(), world.spawn(), world.spawn(), world.spawn());
        let mut scene = Scene::default();
        scene.meshes.insert(key(1), unit());
        scene.placed.extend([(a, (key(1), at(0.0))), (b, (key(1), at(0.0)))]);
        let scene_of = |e: Entity| if e == a { here } else if e == b { there } else { e };
        let mut bounds = SceneBounds::default();
        bounds.update_in([a, b], scene.assets(), |e| scene.drawn(e), scene_of, false);
        assert_eq!(bounds.trees().count(), 2, "a tree per scene");
        assert!(bounds.tree(None).is_none(), "no root draws");
        let entities = [a, b].map(|e| (e, scene_of(e), 0));
        let (mut visible, mut scratch) = (Visible::default(), VisibilityScratch::default());
        for cull in [true, false] {
            visible.compute(&bounds, &[by(camera(), Some(here)), by(camera(), Some(there))], cull, &Everything::new(&bounds, entities), &mut scratch);
            assert_eq!((visible.mask(a), visible.mask(b)), (0b01, 0b10), "cull: {cull}");
        }
        // `b` moves to `here`'s scene: into its tree.
        let scene_of = |e: Entity| if e == a || e == b { here } else { e };
        bounds.update_in([], scene.assets(), |e| scene.drawn(e), scene_of, true);
        assert_eq!(bounds.trees().count(), 1);
    }
}
