//! What brushes make: descriptions ([`Made`]), gathered from every brush
//! type's and chunk generator's block ([`VoxelMade`], linked by
//! [`VoxelMadeLinks`]) and made by [`BrushSpawner`].

use std::{
    any::TypeId,
    collections::{HashMap, HashSet},
    sync::Arc,
};

use glam::IVec3;
use okami_block::{
    Block, In, InterfaceKind, Io, Mark, Marked, Merge, MergeMode, Out, Phase, PortType, Ports, Registrar, Unlinked,
};
use okami_ecs::{Component, Despawn, DynamicStore, DynamicValue, Entity, Parent, Query, Spawn, Store};

use super::{VOXEL_CHANGES, VoxelChange, VoxelChanges};

/// What a description replaces: a cell's brush's, or a chunk's (by its
/// generator's name and the grid's chunk coordinate).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MadeKey {
    Cell(IVec3),
    Chunk { generator: Arc<str>, chunk: IVec3 },
}

/// One entity to make: its name (the brush's own, unique in its
/// [`Made`]), its parent (another of the same `Made`, by name; none: the
/// grid's entity), and its components, any registered or not (a `Prefab`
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

/// A block's descriptions this step: every brush type's and chunk
/// generator's `Out<VoxelMade>` is linked to the spawner (by
/// [`VoxelMadeLinks`]), which drains them all.
#[derive(Debug, Default)]
pub struct VoxelMade(Vec<Made>);

impl VoxelMade {
    pub fn push(&mut self, made: Made) {
        self.0.push(made);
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

    fn take(&mut self) -> Vec<Made> {
        std::mem::take(&mut self.0)
    }
}

/// Many blocks write it: the spawner drains them all.
impl Merge for VoxelMade {
    fn supports(mode: MergeMode) -> bool {
        matches!(mode, MergeMode::Single | MergeMode::Drain)
    }
    fn clear(&mut self) {
        self.0.clear();
    }
    /// Never called: copying isn't supported (see `supports`).
    fn merge(&mut self, _other: &Self, _mode: MergeMode) {}
    fn drain(&mut self, other: &mut Self) {
        self.0.append(&mut other.0);
    }
}

/// Marked, so [`VoxelMadeLinks`] finds every block's.
impl Marked for VoxelMade {
    fn mark() -> Mark {
        Mark { kind: TypeId::of::<VoxelMade>(), info: Arc::new(PortType::merging::<VoxelMade>()) }
    }
}

/// Links every block's unlinked `Out<VoxelMade>` in a workstream's
/// Parallel phase to the spawner's `In<VoxelMade>`: a game's brush types
/// and chunk generators write descriptions without a tag. A late block; it
/// does nothing when it runs.
#[derive(Default)]
pub struct VoxelMadeLinks;

impl Ports for VoxelMadeLinks {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "Links every voxel brush type's and chunk generator's descriptions to the brush spawner."
    }
}

impl Block for VoxelMadeLinks {
    fn register_late(&mut self, r: &mut Registrar<'_>, unlinked: &[Unlinked]) {
        let of = |kind: InterfaceKind| {
            unlinked
                .iter()
                .filter(move |u| u.kind == kind && u.phase == Some(Phase::Parallel))
                .filter(|u| u.type_id == TypeId::of::<VoxelMade>())
        };
        for to in of(InterfaceKind::In) {
            for from in of(InterfaceKind::Out) {
                // Same type, so this can't fail but for a bug: never panic in a build.
                let _ = r.connect_late(from.port, to.port);
            }
        }
    }
}

/// On every entity a brush made: which grid, which brush or chunk
/// (`key`), and the brush's own name for it. How the spawner finds what
/// to replace, and the editor what a brush made.
#[derive(Debug, Clone, PartialEq)]
pub struct BrushMade {
    pub grid: Entity,
    pub key: MadeKey,
    pub name: String,
}

impl Component for BrushMade {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.grid = map(self.grid);
    }
}

/// Makes what brushes describe (design/brushes.md §3, 5): each [`Made`]
/// replaces what its key made before (despawned: found by their
/// [`BrushMade`]), its entities spawned under the grid's entity, each
/// marked. A `Remove` (a cell erased or repainted) despawns what its brush
/// made, unless a description for it comes the same step (a repaint);
/// a grid's `VoxelGrid` gone despawns all it made. At the end of the
/// step, like every write: a removed brush's entities are still there
/// while it reacts.
#[derive(Ports, Default)]
pub struct BrushSpawner {
    #[input(requests = VOXEL_CHANGES)]
    pub changes: In<VoxelChanges>,
    /// Every block's descriptions (linked by [`VoxelMadeLinks`]).
    #[input(merge = Drain, take)]
    pub made: In<VoxelMade>,
    #[input]
    pub existing: In<Query<(BrushMade,)>>,
    #[output]
    pub spawn: Out<Spawn>,
    #[output]
    pub despawn: Out<Despawn>,
    #[output]
    pub parents: Out<Store<Parent>>,
    #[output]
    pub marks: Out<Store<BrushMade>>,
    #[output]
    pub components: Out<DynamicStore>,
}

impl Block for BrushSpawner {
    fn process(&mut self, io: &Io) {
        let changes = io.read(self.changes);
        let made = io.take(self.made).take();
        let removed: Vec<(Entity, MadeKey)> = changes
            .events
            .iter()
            .filter(|e| matches!(e.change, VoxelChange::Remove { .. }))
            .map(|e| (e.grid, MadeKey::Cell(e.cell)))
            .collect();
        if made.is_empty() && removed.is_empty() && changes.cleared.is_empty() {
            return;
        }
        // What each key made, from the world as the step began.
        let existing = io.read(self.existing);
        let existing = existing.view();
        let mut by_key: HashMap<(Entity, &MadeKey), Vec<Entity>> = HashMap::new();
        let cleared: HashSet<Entity> = changes.cleared.iter().copied().collect();
        let mut gone: Vec<Entity> = Vec::new();
        for (entity, (mark,)) in existing.iter() {
            if cleared.contains(&mark.grid) {
                gone.push(entity);
            } else {
                by_key.entry((mark.grid, &mark.key)).or_default().push(entity);
            }
        }
        // The last description of a key this step is the one made.
        let mut last: HashMap<(Entity, MadeKey), usize> = HashMap::new();
        for (i, m) in made.iter().enumerate() {
            last.insert((m.grid, m.key.clone()), i);
        }
        for (grid, key) in &removed {
            if !last.contains_key(&(*grid, key.clone())) {
                gone.extend(by_key.get(&(*grid, key)).into_iter().flatten());
            }
        }
        for (grid, key) in last.keys() {
            gone.extend(by_key.get(&(*grid, key)).into_iter().flatten());
        }
        let mut despawn = io.write(self.despawn);
        for entity in gone {
            despawn.despawn(entity);
        }
        let mut spawn = io.write(self.spawn);
        let mut parents = io.write(self.parents);
        let mut marks = io.write(self.marks);
        let mut components = io.write(self.components);
        for (i, m) in made.into_iter().enumerate() {
            if last.get(&(m.grid, m.key.clone())) != Some(&i) || cleared.contains(&m.grid) {
                continue;
            }
            let named: HashMap<String, Entity> = m.entities.iter().map(|e| (e.name.clone(), spawn.spawn())).collect();
            for entity in m.entities {
                let id = named[&entity.name];
                let parent = entity.parent.as_ref().and_then(|p| named.get(p)).copied().unwrap_or(m.grid);
                parents.set(id, Parent::new(parent));
                marks.set(id, BrushMade { grid: m.grid, key: m.key.clone(), name: entity.name });
                for component in entity.components {
                    components.set(id, component);
                }
            }
        }
    }
}
