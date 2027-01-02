//! The entity hierarchy ([`Parent`], [`Children`]), world transforms
//! ([`WorldTransform`], the [`PropagateTransforms`] block) and [`Name`]
//! (docs/design/scenes.md S6, S11).

use std::{any::TypeId, collections::HashMap};

use okami_asset::Transform;
use okami_block::{
    AnyPort, Block, In, InterfaceKind, Io, Marked, Merge, MergeMode, Out, Phase, Ports, Registrar, Tag, Unlinked,
};
use glam::Mat4;
use serde::{Deserialize, Serialize};

use crate::{Changed, Component, Entity, Query, Store, World, store::StoreInfo};

/// An entity's name, as a scene file gives it: how game blocks find
/// "cube" (`Query<(Name, ..)>`). Not unique: two instances of a scene
/// have the same names.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Name(pub String);

impl Name {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Component for Name {}

/// The entity this one is a child of. Setting it (insert, a store, a
/// delta) moves the entity under the parent; removing it makes the entity
/// a root again. The world keeps the parents' [`Children`] in step, and
/// refuses a `Parent` that doesn't exist or would make a cycle (the
/// entity itself, or one of its descendants): the write is dropped.
///
/// Read-only once set (no `get_mut` can change it behind the world's
/// back): set a new `Parent` to move an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Parent(Entity);

impl Parent {
    pub fn new(parent: Entity) -> Self {
        Self(parent)
    }

    pub fn get(self) -> Entity {
        self.0
    }
}

impl Component for Parent {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.0 = map(self.0);
    }
}

/// The scene `entity` is in: the root above it, or `entity` itself if it
/// has no parent (docs/design/scene-forest.md: one world, every entity
/// without a parent a scene's root). `parent` gives an entity's parent.
/// The world refuses cycles, so this ends.
pub fn scene_of(entity: Entity, parent: impl Fn(Entity) -> Option<Entity>) -> Entity {
    let mut at = entity;
    while let Some(up) = parent(at) {
        at = up;
    }
    at
}

/// Not simulated, with everything under it ([`World::is_disabled`](crate::World::is_disabled)).
/// Queries and tag look-ups leave it out, so no block runs it; it hears no signals
/// and doesn't collide. **It's still seen, and its sounds are still heard**, as it
/// stands ([`EvenDisabled`](crate::EvenDisabled)); its particles stand still. Not to
/// be seen or heard either: [`Hidden`], too. (Where it is, is still worked out, and changes to it are still
/// told: [`Changed`](crate::Changed).) A player nobody plays
/// ([`PlayedBy`](crate::PlayedBy)) is disabled, and hidden without being marked so.
///
/// ```toml
/// [entity.Disabled]
/// ```
///
/// **On a scene's root it does less**: the scene's views aren't drawn (the
/// scene editor's tabs that aren't visible; docs/design/scene-forest.md), and
/// the editor goes on working on it.
/// The engine's own marker, not one of a project's tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Disabled {}

impl Component for Disabled {}

/// On a scene's root: it's being edited, not played (the scene editor's, but for
/// Play). What's [`Disabled`] in it is drawn and worked on like the rest, to be
/// selected and put where it starts. The editor's own marker, never in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Editing;

impl Component for Editing {}

/// Invisible and silent, on an entity: it and everything under it
/// (docs/design/csg.md §9). Unlike [`Disabled`] it's still simulated: its blocks run,
/// it collides; the renderer leaves it out of every pass, so it can't be
/// picked either, and its sounds aren't played
/// ([`World::is_hidden`](crate::World::is_hidden)).
///
/// ```toml
/// [entity.Hidden]
/// ```
///
/// The scene editor uses it too (brush mode on a CSG object hides what its
/// face brushes made). What a program hides while playing over the network it hides
/// only for itself: one's own body is hidden to oneself, not to the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hidden {}

impl Component for Hidden {}

/// Entities' parents, for finding their scenes in a block:
/// `io.read(self.parents).view().scene_of(e)`.
pub type ParentQuery = Query<(Parent,)>;


/// An entity's children, in the order they got their [`Parent`]. Kept by
/// the world (set a child's `Parent` instead): inserting or removing a
/// `Children` yourself is refused, and deltas don't need to carry it (the
/// receiving world rebuilds it from `Parent`). Despawning an entity
/// despawns its children.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Children(pub(crate) Vec<Entity>);

impl Children {
    pub fn as_slice(&self) -> &[Entity] {
        &self.0
    }

    pub fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.0.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Component for Children {}

/// Where an entity is in the world: its [`Transform`] (local, relative to
/// its parent) times every ancestor's. Written by [`PropagateTransforms`]; the
/// renderer draws by it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WorldTransform(pub Mat4);

impl WorldTransform {
    pub const IDENTITY: Self = Self(Mat4::IDENTITY);

    pub fn matrix(&self) -> Mat4 {
        self.0
    }
}

impl Component for WorldTransform {}

/// The entities whose [`WorldTransform`] changes in this step, and to what
/// ([`PLACED`]): in the world only at its end.
#[derive(Debug, Clone, Default)]
pub struct Placed(pub Vec<(Entity, Mat4)>);

/// Where things are at this step's end, from [`PropagateTransforms`]. What asks
/// for it can't move anything in the same step.
pub const PLACED: Tag<Placed> = Tag::named("okami_ecs::placed");

/// Works out where everything is in the world: each entity's position,
/// rotation and scale relative to its parent (`Transform`), combined down
/// the hierarchy into where it ends up (`WorldTransform`), which is what
/// gets drawn.
///
/// Keeps every [`WorldTransform`] up to date with the hierarchy, with
/// **no lag**: the world transforms database store applies at the end of a
/// step are made from that step's `Transform`s. An entity has a world
/// transform when it has a [`Transform`] or a [`Parent`]: its parent's
/// world transform (identity for a root) times its own `Transform`
/// (identity if it has none, so a child of an untransformed group still
/// follows its ancestors). Stale ones are removed.
///
/// A **late** block in the Parallel phase, added before database store
/// (whose late registration comes after the workstream's own blocks):
///
/// ```ignore
/// r.late_child("propagate transforms", PropagateTransforms::default(), LateScope::Parallel)
/// ```
///
/// Built late, it takes every unlinked `Out<Store<Transform>>` in Parallel
/// (so it runs after every block that moves things), lays those writes
/// over the start-of-step transforms its queries read, and passes them on
/// unchanged (`transforms`), with the world transforms (`write`), to
/// database store. Added as an ordinary child it would still work, but a
/// step behind: from the start-of-step transforms only.
///
/// Not seen this step (the step after): a `Parent` written this step (the
/// hierarchy is the start of the step's), and an entity that had no
/// `Transform` at the start of the step (spawned, or given its first):
/// database store places those itself ([`World::place_new`]). Blocks that
/// read `WorldTransform` this step see the last step's.
///
/// Blocks that must know where things are at this step's end ask for [`PLACED`],
/// and run after it.
///
/// It goes through only what moved, and all under it: entities whose
/// `Transform` is written this step, or whose `Transform` or `Parent` changed
/// since the last one. Of those it writes only values that changed, so a
/// watched world sends only those.
#[derive(Ports, Default)]
pub struct PropagateTransforms {
    /// The world, as the step began.
    #[input]
    pub transforms: In<Query<(Transform,)>>,
    #[input]
    pub changed: In<Changed<Transform>>,
    #[input]
    pub reparented: In<Changed<Parent>>,
    /// Only for those nothing places any more.
    #[input]
    pub placed: In<Changed<WorldTransform>>,
    #[output]
    pub write: Out<Store<WorldTransform>>,
    /// This step's `Transform` writes, passed on for database store.
    #[output]
    pub moved: Out<Store<Transform>>,
    /// What `write` sets, for blocks of this step.
    #[output(provides = PLACED)]
    pub placed_now: Out<Placed>,
    /// Every block's `Transform` writes, drained (made by `register_late`;
    /// `None` if no block writes transforms, or built as an ordinary child).
    writes: Option<AnyPort>,
    /// Reused each step: this step's transforms, by entity (`None`: removed).
    overlay: HashMap<Entity, Option<Transform>>,
    /// What moved, each once.
    moved_now: Vec<Entity>,
    /// By entity index: the last step it moved in.
    moved_in: Vec<u64>,
    step: u64,
    stack: Vec<(Entity, Mat4)>,
}

#[okami_block::block]
impl Block for PropagateTransforms {
    fn register_late(&mut self, r: &mut Registrar<'_>, unlinked: &[Unlinked]) {
        let mark = <Store<Transform> as Marked>::mark();
        let Some(info) = mark.info.downcast_ref::<StoreInfo>() else { return };
        let pins: Vec<&Unlinked> = unlinked
            .iter()
            .filter(|u| u.kind == InterfaceKind::Out && u.phase == Some(Phase::Parallel))
            .filter(|u| u.type_id == TypeId::of::<Store<Transform>>())
            .collect();
        if pins.is_empty() {
            return;
        }
        let port = r.input_of("writes", &info.port, MergeMode::Drain);
        for pin in pins {
            // Same type, so this can't fail but for a bug: never panic in a build.
            let _ = r.connect_late(pin.port, port);
        }
        self.writes = Some(port);
    }

    fn process(&mut self, io: &Io) {
        let transforms = io.read(self.transforms);
        let transforms = transforms.view();
        let dropped = |e| transforms.world().is_some_and(|world| world.drops::<Transform>(e));
        // This step's transform writes: laid over the world's, then passed on.
        self.overlay.clear();
        if let Some(port) = self.writes {
            let mut buffer = io.write_any(port);
            if let Some(writes) = buffer.downcast_mut::<Store<Transform>>() {
                // In the order they ran: the last write wins, as in database store.
                // Placeholders aren't entities yet (`place_new`'s).
                // What it drops doesn't count.
                let real = writes.writes().iter().filter(|w| !w.entity.is_placeholder() && (w.derived || !dropped(w.entity)));
                self.overlay.extend(real.map(|w| (w.entity, w.value)));
                io.write(self.moved).drain(writes);
            }
        }

        let (changed, reparented) = (io.read(self.changed), io.read(self.reparented));
        let Some(world) = transforms.world() else { return };
        self.step += 1;
        self.moved_now.clear();
        let lists = [changed.set(), changed.removed(), reparented.set(), reparented.removed()];
        let placed = io.read(self.placed);
        let stale = |e: &&Entity| world.get::<Transform>(**e).is_none() && world.get::<Parent>(**e).is_none();
        let listed = lists.into_iter().flatten().chain(placed.set().iter().filter(stale));
        for entity in self.overlay.keys().chain(listed).copied() {
            let index = entity.index() as usize;
            if world.contains(entity) {
                if self.moved_in.len() <= index {
                    self.moved_in.resize(index + 1, 0);
                }
                if std::mem::replace(&mut self.moved_in[index], self.step) != self.step {
                    self.moved_now.push(entity);
                }
            }
        }
        let moved = |entity: Entity| self.moved_in.get(entity.index() as usize) == Some(&self.step);
        let parent_of = |entity: Entity| world.get::<Parent>(entity).map(|p| p.get());

        let mut write = io.write(self.write);
        let mut placed_now = io.write(self.placed_now);
        placed_now.0.clear();
        for &top in &self.moved_now {
            // Under something else that moved: it's gone through with that.
            if std::iter::successors(parent_of(top), |&e| parent_of(e)).any(moved) {
                continue;
            }
            // What it's under didn't move, so is where it was.
            let above = parent_of(top).and_then(|parent| world.get::<WorldTransform>(parent));
            self.stack.push((top, above.map_or(Mat4::IDENTITY, |w| w.0)));
            while let Some((entity, above)) = self.stack.pop() {
                let local = match self.overlay.get(&entity) {
                    Some(written) => *written,
                    None => world.get::<Transform>(entity).copied(),
                };
                let matrix = local.map_or(above, |t| above * t.to_matrix());
                let was = world.get::<WorldTransform>(entity).map(|w| w.0);
                if local.is_none() && parent_of(entity).is_none() {
                    if was.is_some() {
                        write.remove(entity);
                    }
                } else if was != Some(matrix) {
                    write.set(entity, WorldTransform(matrix));
                    placed_now.0.push((entity, matrix));
                }
                if let Some(children) = world.get::<Children>(entity) {
                    self.stack.extend(children.iter().map(|child| (child, matrix)));
                }
            }
        }
    }
}

/// An entity given a [`Transform`] while it had no [`WorldTransform`]
/// (kept by the world, for [`World::place_new`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Unplaced;

impl Component for Unplaced {}

impl World {
    /// Give every entity that got a [`Transform`] while it had no
    /// [`WorldTransform`] its first one now, from its ancestors (their
    /// world transforms where they have them, else their transforms).
    /// Database store runs it at the end of every step, after expanding
    /// prefabs: a spawned thing, or a scene's, is drawn where it is from
    /// its first frame, not at the origin until [`PropagateTransforms`] (which only
    /// sees what had a transform at the start of the step) gets to it.
    /// Later moves are `PropagateTransforms`'s.
    pub fn place_new(&mut self) {
        let new: Vec<Entity> = match self.storage::<Unplaced>() {
            Some(s) if !s.is_empty() => s.entities().to_vec(),
            _ => return,
        };
        for &entity in &new {
            self.remove::<Unplaced>(entity);
        }
        for entity in new {
            if self.get::<WorldTransform>(entity).is_none() && self.get::<Transform>(entity).is_some() {
                let matrix = self.world_matrix(entity);
                self.insert(entity, WorldTransform(matrix));
            }
        }
    }

    /// `moved` were given other transforms between steps: have them, and all under them, where that
    /// puts them, as if the step before had.
    pub(crate) fn place_again(&mut self, moved: Vec<Entity>) {
        let mut stack = moved;
        while let Some(entity) = stack.pop() {
            stack.extend(self.get::<Children>(entity).into_iter().flat_map(|c| c.iter()));
            if self.remove::<WorldTransform>(entity).is_some() && self.get::<Transform>(entity).is_some() {
                self.storage_mut::<Unplaced>().insert(entity, Unplaced);
            }
        }
        self.place_new();
    }

    /// `entity`'s world matrix as it stands: its world transform, else its
    /// parent's times its own transform (identity for what has none).
    fn world_matrix(&self, entity: Entity) -> Mat4 {
        let mut chain = Vec::new();
        let mut at = Some(entity);
        // Up to the first ancestor placed already (the hierarchy has no cycles).
        while let Some(e) = at {
            if let Some(world) = self.get::<WorldTransform>(e) {
                return chain.iter().rev().fold(world.matrix(), |above, local: &Mat4| above * *local);
            }
            chain.push(self.get::<Transform>(e).map_or(Mat4::IDENTITY, Transform::to_matrix));
            at = self.get::<Parent>(e).map(|p| p.get());
        }
        chain.iter().rev().fold(Mat4::IDENTITY, |above, local| above * *local)
    }
}

// ---- outside a workstream ------------------------------------------------------------

/// Every [`WorldTransform`] from the hierarchy, as the sim's
/// `PropagateTransforms` keeps them: its parent's (identity for a root)
/// times its own `Transform` (identity if none), for whatever has a
/// `Transform` or a parent; written only where it changed (deltas carry
/// what moved), and stale ones removed.
pub fn propagate_transforms(world: &mut World) {
    let mut stack: Vec<(Entity, Mat4, bool)> = Vec::new();
    let roots = |stack: &mut Vec<(Entity, Mat4, bool)>, entities: Vec<Entity>| {
        stack.extend(entities.into_iter().map(|e| (e, Mat4::IDENTITY, false)));
    };
    let with_transform: Vec<Entity> =
        world.storage::<Transform>().map(|s| s.iter().map(|(e, _)| e).collect()).unwrap_or_default();
    let with_children: Vec<Entity> =
        world.storage::<Children>().map(|s| s.iter().map(|(e, _)| e).collect()).unwrap_or_default();
    let is_root = |e: &Entity| world.get::<Parent>(*e).is_none();
    roots(&mut stack, with_transform.iter().copied().filter(is_root).collect());
    roots(
        &mut stack,
        with_children.iter().copied().filter(is_root).filter(|&e| world.get::<Transform>(e).is_none()).collect(),
    );
    let mut computed: Vec<(Entity, Mat4)> = Vec::new();
    while let Some((entity, parent, has_parent)) = stack.pop() {
        let local = world.get::<Transform>(entity);
        let matrix = local.map_or(parent, |t| parent * t.to_matrix());
        if local.is_some() || has_parent {
            computed.push((entity, matrix));
        }
        if let Some(children) = world.get::<Children>(entity) {
            stack.extend(children.iter().map(|child| (child, matrix, true)));
        }
    }
    for &(entity, matrix) in &computed {
        if world.get::<WorldTransform>(entity).map(|w| w.matrix()) != Some(matrix) {
            world.insert(entity, WorldTransform(matrix));
        }
    }
    computed.sort_unstable_by_key(|&(e, _)| e);
    let stale: Vec<Entity> = world
        .storage::<WorldTransform>()
        .map(|s| s.iter().map(|(e, _)| e).filter(|e| computed.binary_search_by_key(e, |&(c, _)| c).is_err()).collect())
        .unwrap_or_default();
    for entity in stale {
        world.remove::<WorldTransform>(entity);
    }
}
