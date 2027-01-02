//! What brushes make: descriptions ([`Made`]), gathered from every brush
//! type's and chunk generator's block ([`BrushOutputs`], linked by
//! [`BrushOutputLinks`]) and made by [`BrushSpawner`].

use std::{
    any::TypeId,
    collections::{HashMap, HashSet},
    sync::Arc,
};

use glam::{IVec2, IVec3};
use okami_block::{
    Block, In, InterfaceKind, Io, Mark, Marked, Merge, MergeMode, Out, Phase, PortType, Ports, Registrar, Unlinked,
};
use okami_visual::Transform;
use okami_ecs::{Component, Despawn, DynamicStore, DynamicValue, Entity, Parent, EvenDisabled, Query, Spawn, Store};
use serde::{Deserialize, Serialize};

use crate::csg::Faces;

use super::{AtPoints, Cause, Data, DataChanges, Dim, Elements, OnEdges, Pixels, Voxels};

/// What a description replaces: a cell's brush's, or a chunk's (by its
/// generator's name and the grid's chunk coordinate); a voxel grid's or a
/// pixel grid's (the key says its dimension); or a CSG object's face's, or
/// what's made of all its faces. No two brushes have the same
/// one, so what they make can't clash: a global brush's has its name, and
/// a set brush's is its item, which has one number.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MadeKey {
    Cell(IVec3),
    Chunk { generator: Arc<str>, chunk: IVec3 },
    /// A pixel grid's cell.
    Pixel(IVec2),
    /// A pixel grid's chunk.
    PixelChunk { generator: Arc<str>, chunk: IVec2 },
    /// A CSG object's face: face `face` of the child at place `child`
    /// ([`Composite::child`](crate::csg::Composite::child)), all its pieces
    /// together. The same after the object is combined again, and in every
    /// program playing.
    Face { child: u32, face: u32 },
    /// A mesh's point or edge, by its place.
    Point { point: u32 },
    /// A point with a lasting number ([`ID`](super::elements::ID)), by that:
    /// what it made can have a [`BrushOverride`].
    PointId { id: u32 },
    Edge { edge: u32 },
    /// All of a CSG object's faces, by a global brush's name: its meshes, its
    /// collider.
    AllFaces { brush: Arc<str> },
}

impl MadeKey {
    /// Whether it's of what a brush on mesh data makes: a CSG object's
    /// faces' (its meshes and collider too), a mesh's points' or edges'; not
    /// what's placed on it ([`PointId`](Self::PointId)).
    pub fn is_of_mesh(&self) -> bool {
        let placed = matches!(self, MadeKey::PointId { .. }); // (things put on it, not it)
        Faces::made(self) || Elements::<AtPoints>::made(self) && !placed || Elements::<OnEdges>::made(self)
    }

    /// The cell, if it's a brush's (a pixel's at z = 0).
    pub fn cell(&self) -> Option<IVec3> {
        match self {
            MadeKey::Cell(cell) => Some(*cell),
            MadeKey::Pixel(cell) => Some(cell.extend(0)),
            _ => None,
        }
    }

    /// The chunk generator's name and the chunk, if it's a chunk's.
    pub fn chunk(&self) -> Option<(&Arc<str>, IVec3)> {
        match self {
            MadeKey::Chunk { generator, chunk } => Some((generator, *chunk)),
            MadeKey::PixelChunk { generator, chunk } => Some((generator, chunk.extend(0))),
            _ => None,
        }
    }
}

/// One entity to make: its name (the brush's own, unique in its
/// [`Made`]), its parent (another of the same `Made`, by name; none: the
/// grid's entity), and its components, any registered or not (a `PrefabInstance`
/// among them expands as usual). Placed in the grid's entity's space.
pub struct MadeEntity {
    pub name: String,
    pub parent: Option<String>,
    pub components: Vec<Box<dyn DynamicValue>>,
}

impl std::fmt::Debug for MadeEntity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MadeEntity")
            .field("name", &self.name)
            .field("parent", &self.parent)
            .field("components", &self.components.len())
            .finish()
    }
}

impl MadeEntity {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), parent: None, components: Vec::new() }
    }

    /// With `component`.
    pub fn with<T: Component>(mut self, component: T) -> Self {
        self.components.push(Box::new(component));
        self
    }

    /// Under the entity named `parent` (of the same [`Made`]).
    pub fn under(mut self, parent: impl Into<String>) -> Self {
        self.parent = Some(parent.into());
        self
    }
}

/// A description: what `key` of `grid` makes now (empty: nothing),
/// replacing what it made before.
#[derive(Debug)]
pub struct Made {
    pub grid: Entity,
    pub key: MadeKey,
    pub entities: Vec<MadeEntity>,
}

/// What `key` of `grid` made, moved: its entities stay, with all that's been
/// done to them, each named one's `Transform` now this.
#[derive(Debug)]
pub struct Moved {
    pub grid: Entity,
    pub key: MadeKey,
    pub to: Vec<(String, Transform)>,
}

/// A block's descriptions this step: every brush type's and chunk
/// generator's `Out<BrushOutputs>` is linked to the spawner (by
/// [`BrushOutputLinks`]), which drains them all.
#[derive(Debug, Default)]
pub struct BrushOutputs(Vec<Made>, Vec<Moved>);

impl BrushOutputs {
    pub fn push(&mut self, made: Made) {
        self.0.push(made);
    }

    pub fn push_move(&mut self, moved: Moved) {
        self.1.push(moved);
    }

    pub fn iter(&self) -> impl Iterator<Item = &Made> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn take(&mut self) -> (Vec<Made>, Vec<Moved>) {
        (std::mem::take(&mut self.0), std::mem::take(&mut self.1))
    }
}

/// Many blocks write it: the spawner drains them all.
impl Merge for BrushOutputs {
    fn supports(mode: MergeMode) -> bool {
        matches!(mode, MergeMode::Single | MergeMode::Drain)
    }
    fn clear(&mut self) {
        self.0.clear();
        self.1.clear();
    }
    /// Never called: copying isn't supported (see `supports`).
    fn merge(&mut self, _other: &Self, _mode: MergeMode) {}
    fn drain(&mut self, other: &mut Self) {
        self.0.append(&mut other.0);
        self.1.append(&mut other.1);
    }
}

/// Marked, so [`BrushOutputLinks`] finds every block's.
impl Marked for BrushOutputs {
    fn mark() -> Mark {
        Mark { kind: TypeId::of::<BrushOutputs>(), info: Arc::new(PortType::merging::<BrushOutputs>()) }
    }
}

/// Links every block's unlinked `Out<BrushOutputs>` in a workstream's
/// Parallel phase to the spawner's `In<BrushOutputs>`: a game's brush types
/// and chunk generators write descriptions without a tag. A late block; it
/// does nothing when it runs.
#[derive(Default)]
pub struct BrushOutputLinks;

impl Ports for BrushOutputLinks {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "Links every voxel brush type's and chunk generator's descriptions to the brush spawner."
    }
}

#[okami_block::block]
impl Block for BrushOutputLinks {
    fn register_late(&mut self, r: &mut Registrar<'_>, unlinked: &[Unlinked]) {
        let of = |kind: InterfaceKind| {
            unlinked
                .iter()
                .filter(move |u| u.kind == kind && u.phase == Some(Phase::Parallel))
                .filter(|u| u.type_id == TypeId::of::<BrushOutputs>())
        };
        for to in of(InterfaceKind::In) {
            for from in of(InterfaceKind::Out) {
                // Same type, so this can't fail but for a bug: never panic in a build.
                let _ = r.connect_late(from.port, to.port);
            }
        }
    }
}

/// On every entity a brush made: which grid (or CSG object), which brush or chunk
/// (`key`), and the brush's own name for it. How the spawner finds what
/// to replace, and the editor what a brush made. On an override entity
/// ([`BrushOverride`]), `written` lists the component types the spawner
/// gave it: the others are the file's, and a brush doesn't touch them.
#[derive(Debug, Clone, PartialEq)]
pub struct BrushMade {
    pub grid: Entity,
    pub key: MadeKey,
    pub name: String,
    pub written: Vec<TypeId>,
}

impl Component for BrushMade {
    const MADE: bool = true;

    fn made_from(&self) -> Option<(Entity, String)> {
        Some((self.grid, format!("{:?} {}", self.key, self.name)))
    }

    /// (An object's meshes and its collider are only ever made again. But a body touches the collider.)
    fn made_changes(&self) -> bool {
        !matches!(self.key, MadeKey::AllFaces { .. })
    }

    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.grid = map(self.grid);
    }
}

/// An edit to what a brush made (design/brushes.md §2): an entity of the
/// file, a child of the grid's entity, that **is** the entity the brush
/// names `name` for its cell (or a chunk generator for its chunk). Its own
/// components win: the brush's are given only where it has none of the
/// type. It's made from then on in place of a new entity; erased with its
/// cell at run time, as anything the brush made.
///
/// ```toml
/// [[entity]]
/// name = "blue top"
/// parent = "blocks"            # the grid's entity
/// [entity.BrushOverride]
/// cell = [0, 0, 2]
/// name = "block"               # what the brush names it
/// [entity.Block]               # replaces the brush's Block
/// top = "blue"
/// ```
///
/// For a chunk generator's: `chunk = [0, 0, 0]` and `generator = "Maze"`
/// (its component's name) in place of `cell`. A pixel grid's have two
/// numbers (`cell = [3, 1]`); of what a point with a lasting number made
/// (docs/design/terrain-brushes.md §6), that: `point = 7`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "OverrideFile", into = "OverrideFile")]
pub struct BrushOverride {
    pub key: MadeKey,
    pub name: String,
}

impl Component for BrushOverride {}

/// [`BrushOverride`] as a file writes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OverrideFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cell: Option<Vec<i32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chunk: Option<Vec<i32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    point: Option<u32>,
    name: String,
}

impl TryFrom<OverrideFile> for BrushOverride {
    type Error = String;

    fn try_from(file: OverrideFile) -> Result<Self, String> {
        if let Some(id) = file.point {
            let alone = file.cell.is_none() && file.chunk.is_none() && file.generator.is_none();
            let key = alone.then_some(MadeKey::PointId { id }).ok_or("an override is of a `point`, or a `cell`, or a `chunk`")?;
            return Ok(Self { key, name: file.name });
        }
        let key = match (file.cell, file.chunk, file.generator) {
            (Some(cell), None, None) => match cell[..] {
                [x, y, z] => MadeKey::Cell(IVec3::new(x, y, z)),
                [x, y] => MadeKey::Pixel(IVec2::new(x, y)),
                _ => return Err(format!("cell: {} numbers (3 for a voxel grid's, 2 for a pixel grid's)", cell.len())),
            },
            (None, Some(chunk), Some(generator)) => match chunk[..] {
                [x, y, z] => MadeKey::Chunk { generator: generator.into(), chunk: IVec3::new(x, y, z) },
                [x, y] => MadeKey::PixelChunk { generator: generator.into(), chunk: IVec2::new(x, y) },
                _ => return Err(format!("chunk: {} numbers (3 for a voxel grid's, 2 for a pixel grid's)", chunk.len())),
            },
            (None, Some(_), None) => return Err("a chunk's override needs its `generator`".into()),
            _ => return Err("an override has a `cell`, a `chunk` and its `generator`, or a `point`".into()),
        };
        Ok(Self { key, name: file.name })
    }
}

impl From<BrushOverride> for OverrideFile {
    fn from(o: BrushOverride) -> Self {
        let mut point = None;
        let (cell, chunk, generator) = match o.key {
            MadeKey::PointId { id } => {
                point = Some(id);
                (None, None, None)
            }
            MadeKey::Cell(cell) => (Some(cell.to_array().to_vec()), None, None),
            MadeKey::Pixel(cell) => (Some(cell.to_array().to_vec()), None, None),
            MadeKey::Chunk { generator, chunk } => (None, Some(chunk.to_array().to_vec()), Some(generator.to_string())),
            MadeKey::PixelChunk { generator, chunk } => (None, Some(chunk.to_array().to_vec()), Some(generator.to_string())),
            // (Files have no overrides of what brushes on meshes make.)
            MadeKey::Face { .. } | MadeKey::AllFaces { .. } | MadeKey::Point { .. } | MadeKey::Edge { .. } => (None, None, None),
        };
        Self { cell, chunk, generator, point, name: o.name }
    }
}

/// Makes what brushes describe (design/brushes.md §3, 5): each [`Made`]
/// replaces what its key made before (despawned: found by their
/// [`BrushMade`]), its entities spawned under the grid's entity, each
/// marked. An entity a [`BrushOverride`] names is that override entity,
/// given the brush's components but those it has of its own (its parent
/// too). What's only [`Moved`] stays, placed anew. A `Remove` (a cell erased
/// or repainted) despawns what its brush
/// made, unless a description for it comes the same step (a repaint);
/// a grid's `VoxelGrid` (or an object's `Csg`) gone despawns all it made. At the end of the
/// step, like every write: a removed brush's entities are still there
/// while it reacts.
#[derive(Ports, Default)]
pub struct BrushSpawner {
    #[input(requests = <Voxels as Dim>::CHANGES)]
    pub changes: In<DataChanges<Voxels>>,
    #[input(requests = <Pixels as Dim>::CHANGES)]
    pub pixel_changes: In<DataChanges<Pixels>>,
    #[input(requests = Faces::CHANGES)]
    pub face_changes: In<DataChanges<Faces>>,
    #[input(requests = Elements::<AtPoints>::CHANGES)]
    pub point_changes: In<DataChanges<Elements<AtPoints>>>,
    #[input(requests = Elements::<OnEdges>::CHANGES)]
    pub edge_changes: In<DataChanges<Elements<OnEdges>>>,
    /// Every block's descriptions (linked by [`BrushOutputLinks`]).
    #[input(merge = Drain, take)]
    pub made: In<BrushOutputs>,
    #[input]
    pub existing: In<Query<EvenDisabled<(BrushMade,)>>>,
    #[input]
    pub overrides: In<Query<EvenDisabled<(BrushOverride, Parent)>>>,
    #[output(initial = Spawn::derived())]
    pub spawn: Out<Spawn>,
    #[output(initial = Despawn::derived())]
    pub despawn: Out<Despawn>,
    #[output(initial = Store::derived())]
    pub parents: Out<Store<Parent>>,
    #[output(initial = Store::derived())]
    pub marks: Out<Store<BrushMade>>,
    /// Made `Transform`s, typed: `propagate transforms` takes these (not a
    /// `DynamicStore`'s), so a made entity's world transform is right the
    /// step it's made (an override entity, which exists already, too).
    #[output(initial = Store::derived())]
    pub transforms: Out<Store<Transform>>,
    #[output(initial = DynamicStore::derived())]
    pub components: Out<DynamicStore>,
    /// Overrides that matched nothing, said once.
    #[state]
    warned: HashSet<Entity>,
}

#[okami_block::block]
impl Block for BrushSpawner {
    fn process(&mut self, io: &Io) {
        let (made, moved) = io.take(self.made).take();
        let going = [
            Going::of(&io.read(self.changes)),
            Going::of(&io.read(self.pixel_changes)),
            Going::of(&io.read(self.face_changes)),
            Going::of(&io.read(self.point_changes)),
            Going::of(&io.read(self.edge_changes)),
        ];
        let removed: Vec<&(Entity, MadeKey)> = going.iter().flat_map(|going| &going.keys).collect();
        // By its kind of data: an entity may have others left.
        let cleared = |source: Entity, key: &MadeKey| going.iter().any(|going| going.all.contains(&source) && (going.made)(key));
        if made.is_empty() && moved.is_empty() && removed.is_empty() && going.iter().all(|going| going.all.is_empty()) {
            return;
        }
        // What each key made, from the world as the step began.
        let existing = io.read(self.existing);
        let existing = existing.view();
        let overrides = io.read(self.overrides);
        let overrides = overrides.view();
        let mut by_key: HashMap<(Entity, &MadeKey), Vec<Entity>> = HashMap::new();
        let mut gone: Vec<Entity> = Vec::new();
        for (entity, (mark,)) in existing.iter() {
            if cleared(mark.grid, &mark.key) {
                gone.push(entity);
            } else {
                by_key.entry((mark.grid, &mark.key)).or_default().push(entity);
            }
        }
        // The overrides, by (grid, key, name).
        let mut overridden: HashMap<(Entity, &MadeKey, &str), Entity> = HashMap::new();
        for (entity, (o, parent)) in overrides.iter() {
            overridden.insert((parent.get(), &o.key, o.name.as_str()), entity);
        }
        // The last description of a key this step is the one made.
        let mut last: HashMap<(Entity, MadeKey), usize> = HashMap::new();
        for (i, m) in made.iter().enumerate() {
            last.insert((m.grid, m.key.clone()), i);
        }
        for (grid, key) in removed {
            if !last.contains_key(&(*grid, key.clone())) {
                // Erased: overrides go too (run time; the editor makes all
                // again from its text).
                gone.extend(by_key.get(&(*grid, key)).into_iter().flatten());
            }
        }
        for (grid, key) in last.keys() {
            // Made again: override entities stay, made again in place.
            let made_by = by_key.get(&(*grid, key)).into_iter().flatten();
            gone.extend(made_by.filter(|&&e| overrides.get(e).is_none()));
        }
        let mut despawn = io.write(self.despawn);
        for entity in gone {
            despawn.despawn(entity);
        }
        let world = existing.world();
        let mut spawn = io.write(self.spawn);
        let mut parents = io.write(self.parents);
        let mut marks = io.write(self.marks);
        let mut components = io.write(self.components);
        let mut transforms = io.write(self.transforms);
        let mut give = |id: Entity, component: Box<dyn DynamicValue>| {
            if component.as_any().is::<Transform>() {
                if let Ok(transform) = component.into_any().downcast::<Transform>() {
                    transforms.set(id, *transform);
                }
            } else {
                components.set(id, component);
            }
        };
        for m in moved.iter().filter(|m| !last.contains_key(&(m.grid, m.key.clone())) && !cleared(m.grid, &m.key)) {
            for &entity in by_key.get(&(m.grid, &m.key)).into_iter().flatten() {
                let Some((mark,)) = existing.get(entity) else { continue };
                // (An override's own place is the file's.)
                let ours = overrides.get(entity).is_none() || mark.written.contains(&TypeId::of::<Transform>());
                if let Some((_, to)) = m.to.iter().find(|(name, _)| ours && *name == mark.name) {
                    give(entity, Box::new(*to));
                }
            }
        }
        for (i, m) in made.into_iter().enumerate() {
            if last.get(&(m.grid, m.key.clone())) != Some(&i) || cleared(m.grid, &m.key) {
                continue;
            }
            let mut named: HashMap<String, (Entity, bool)> = HashMap::new();
            for e in &m.entities {
                let id = match overridden.get(&(m.grid, &m.key, e.name.as_str())) {
                    Some(&o) => (o, true),
                    None => (spawn.spawn(), false),
                };
                named.insert(e.name.clone(), id);
            }
            for (&(grid, key, name), &o) in &overridden {
                if grid == m.grid && *key == m.key && !named.contains_key(name) && self.warned.insert(o) {
                    log::warn!("brushes: an override of `{name}` at {key:?}, which its brush doesn't make: it does nothing");
                }
            }
            for entity in m.entities {
                let (id, is_override) = named[&entity.name];
                let mut written = Vec::new();
                if is_override {
                    // The file's own components win; the brush's from before are its.
                    let before = existing.get(id).map(|(mark,)| mark.written.clone()).unwrap_or_default();
                    for component in entity.components {
                        // The boxed value's type (deref first: not the reference's).
                        let ty = (*component.as_any()).type_id();
                        let own = world.is_some_and(|w| w.has_component(id, ty)) && !before.contains(&ty);
                        if !own {
                            written.push(ty);
                            give(id, component);
                        }
                    }
                } else {
                    let parent = entity.parent.as_ref().and_then(|p| named.get(p)).map_or(m.grid, |(e, _)| *e);
                    parents.set(id, Parent::new(parent));
                    for component in entity.components {
                        give(id, component);
                    }
                }
                marks.set(id, BrushMade { grid: m.grid, key: m.key.clone(), name: entity.name, written });
            }
        }
    }
}

/// What goes with a kind of data's changes.
struct Going {
    /// What items' brushes made that they no longer have.
    keys: Vec<(Entity, MadeKey)>,
    /// The entities whose data of this kind is gone: all it `made`.
    all: HashSet<Entity>,
    made: fn(&MadeKey) -> bool,
}

impl Going {
    fn of<D: Data>(changes: &DataChanges<D>) -> Self {
        let removed = changes.triggers.iter().filter(|t| matches!(t.cause, Cause::Removed { .. }));
        Self { keys: removed.map(|t| (t.source, D::key(t.item))).collect(), all: changes.gone().collect(), made: D::made }
    }
}
