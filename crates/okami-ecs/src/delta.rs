//! [`DatabaseDelta`]: what changed in a set of components, to bring another
//! world up to date, and the [`ComponentSet`]s it's watched for.

use std::{
    any::{Any, TypeId},
    sync::Arc,
};

use okami_asset::AssetKey;
use okami_block::{Mark, Marked, Merge, MergeMode, PortType};

use crate::{Component, Entity, World};

/// Changes to one component type, in the order they were made: `Some` sets
/// the entity's value (adding it), `None` removes it. For one entity the
/// later change wins. The same, by key, for the asset section.
#[derive(Debug, Clone)]
pub struct Changes<T> {
    changes: Vec<(Entity, Option<T>)>,
    assets: Vec<(AssetKey, Option<T>)>,
}

impl<T> Default for Changes<T> {
    fn default() -> Self {
        Self { changes: Vec::new(), assets: Vec::new() }
    }
}

impl<T> Changes<T> {
    pub fn set(&mut self, entity: Entity, value: T) {
        self.changes.push((entity, Some(value)));
    }

    pub fn remove(&mut self, entity: Entity) {
        self.changes.push((entity, None));
    }

    /// Set the asset `key`'s value.
    pub fn set_asset(&mut self, key: AssetKey, value: T) {
        self.assets.push((key, Some(value)));
    }

    /// Remove the asset `key`'s value.
    pub fn remove_asset(&mut self, key: AssetKey) {
        self.assets.push((key, None));
    }

    /// Every change to entities, in order: `None` is a removal.
    pub fn iter(&self) -> impl Iterator<Item = (Entity, Option<&T>)> {
        self.changes.iter().map(|(entity, value)| (*entity, value.as_ref()))
    }

    /// Every change to assets, in order: `None` is a removal.
    pub fn iter_assets(&self) -> impl Iterator<Item = (AssetKey, Option<&T>)> {
        self.assets.iter().map(|(key, value)| (*key, value.as_ref()))
    }

    /// Changes to entities.
    pub fn len(&self) -> usize {
        self.changes.len()
    }

    /// Changes to assets.
    pub fn assets_len(&self) -> usize {
        self.assets.len()
    }

    /// No change to entities or assets.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.assets.is_empty()
    }

    /// How many changes to entities fit before it allocates.
    pub fn capacity(&self) -> usize {
        self.changes.capacity()
    }

    /// Forget every change, keeping the capacity.
    pub fn clear(&mut self) {
        self.changes.clear();
        self.assets.clear();
    }

    fn append(&mut self, other: &mut Self) {
        self.changes.append(&mut other.changes);
        self.assets.append(&mut other.assets);
    }
}

/// A set of component types to watch and send as [`DatabaseDelta`]s: a tuple,
/// `(A,)` to sixteen types, each a [`Component`] that is `Clone` (a delta
/// carries copies of the values).
///
/// ```ignore
/// pub type RenderSet = (Transform, MeshDraw, SpriteDraw);
/// ```
pub trait ComponentSet: Send + Sync + 'static {
    /// One [`Changes<T>`] per type of the set.
    type Columns: Default + Clone + Send + Sync + 'static;

    /// The set's types, in order.
    fn types() -> Vec<TypeId>;
    #[doc(hidden)]
    fn clear(columns: &mut Self::Columns);
    #[doc(hidden)]
    fn is_empty(columns: &Self::Columns) -> bool;
    #[doc(hidden)]
    fn append(columns: &mut Self::Columns, other: &mut Self::Columns);
    #[doc(hidden)]
    fn column<T: Component>(columns: &Self::Columns) -> Option<&Changes<T>>;
    #[doc(hidden)]
    fn column_mut<T: Component>(columns: &mut Self::Columns) -> Option<&mut Changes<T>>;
    /// Fill `columns` from `world`: every value (`logs` is `None`), or the
    /// entities and asset keys each log lists (one log per type, in order).
    #[doc(hidden)]
    fn collect(columns: &mut Self::Columns, world: &World, logs: Option<Logs<'_>>);
    /// Apply `columns` to `world` (emptying them).
    #[doc(hidden)]
    fn apply(columns: &mut Self::Columns, world: &mut World);
}

/// A watch's logs, one per type of the set: entities, and asset keys.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct Logs<'a> {
    pub(crate) entities: &'a [Vec<Entity>],
    pub(crate) assets: &'a [Vec<AssetKey>],
}

fn collect_column<T: Component + Clone>(out: &mut Changes<T>, world: &World, logs: Option<Logs<'_>>, i: usize) {
    match logs {
        None => {
            if let Some(storage) = world.storage::<T>() {
                out.changes.extend(storage.iter().map(|(entity, value)| (entity, Some(value.clone()))));
            }
            if let Some(storage) = world.asset_storage::<T>() {
                out.assets.extend(storage.iter().map(|(key, value)| (key, Some(value.clone()))));
            }
        }
        Some(logs) => {
            for &entity in logs.entities.get(i).into_iter().flatten() {
                // Despawned since: the delta's despawns say so.
                if world.contains(entity) {
                    out.changes.push((entity, world.get::<T>(entity).cloned()));
                }
            }
            for &key in logs.assets.get(i).into_iter().flatten() {
                out.assets.push((key, world.asset::<T>(key).cloned()));
            }
        }
    }
}

fn apply_column<T: Component>(changes: &mut Changes<T>, world: &mut World) {
    // Assets first: no map (a key means the same in every world).
    for (key, value) in changes.assets.drain(..) {
        match value {
            Some(value) => world.set_asset(key, value),
            None => {
                world.remove_asset::<T>(key);
            }
        }
    }
    for (entity, value) in changes.changes.drain(..) {
        match value {
            Some(mut value) => {
                // Entities the value refers to (a parent) are here too.
                value.map_entities(&mut |e| {
                    world.adopt(e);
                    e
                });
                if world.adopt(entity) {
                    world.insert(entity, value);
                }
            }
            None => {
                world.remove::<T>(entity);
            }
        }
    }
}

/// A set's columns, one [`Changes<T>`] per type: a tuple in a type of our
/// own, so `Default` and `Clone` can be implemented for any length (the
/// standard library's stop at twelve).
#[doc(hidden)]
pub struct Columns<T>(T);

fn downcast<T: 'static, C: 'static>(column: &C) -> Option<&T> {
    (column as &dyn Any).downcast_ref()
}

fn downcast_mut<T: 'static, C: 'static>(column: &mut C) -> Option<&mut T> {
    (column as &mut dyn Any).downcast_mut()
}

macro_rules! component_set {
    ($($t:ident $i:tt),+) => {
        impl<$($t: Component + Clone),+> Default for Columns<($(Changes<$t>,)+)> {
            fn default() -> Self {
                Self(($(Changes::<$t>::default(),)+))
            }
        }

        impl<$($t: Component + Clone),+> Clone for Columns<($(Changes<$t>,)+)> {
            fn clone(&self) -> Self {
                Self(($(self.0.$i.clone(),)+))
            }
        }

        impl<$($t: Component + Clone),+> ComponentSet for ($($t,)+) {
            type Columns = Columns<($(Changes<$t>,)+)>;

            fn types() -> Vec<TypeId> {
                vec![$(TypeId::of::<$t>()),+]
            }
            fn clear(columns: &mut Self::Columns) {
                $(columns.0.$i.clear();)+
            }
            fn is_empty(columns: &Self::Columns) -> bool {
                true $(&& columns.0.$i.is_empty())+
            }
            fn append(columns: &mut Self::Columns, other: &mut Self::Columns) {
                $(columns.0.$i.append(&mut other.0.$i);)+
            }
            fn column<T: Component>(columns: &Self::Columns) -> Option<&Changes<T>> {
                None $(.or_else(|| downcast(&columns.0.$i)))+
            }
            fn column_mut<T: Component>(columns: &mut Self::Columns) -> Option<&mut Changes<T>> {
                $(if TypeId::of::<$t>() == TypeId::of::<T>() {
                    return downcast_mut(&mut columns.0.$i);
                })+
                None
            }
            fn collect(columns: &mut Self::Columns, world: &World, logs: Option<Logs<'_>>) {
                $(collect_column(&mut columns.0.$i, world, logs, $i);)+
            }
            fn apply(columns: &mut Self::Columns, world: &mut World) {
                $(apply_column(&mut columns.0.$i, world);)+
            }
        }
    };
}
component_set!(A 0);
component_set!(A 0, B 1);
component_set!(A 0, B 1, C 2);
component_set!(A 0, B 1, C 2, D 3);
component_set!(A 0, B 1, C 2, D 3, E 4);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22, Y 23);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22, Y 23, Z 24);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22, Y 23, Z 24, Aa 25);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22, Y 23, Z 24, Aa 25, Ab 26);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22, Y 23, Z 24, Aa 25, Ab 26, Ac 27);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22, Y 23, Z 24, Aa 25, Ab 26, Ac 27, Ad 28);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22, Y 23, Z 24, Aa 25, Ab 26, Ac 27, Ad 28, Ae 29);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22, Y 23, Z 24, Aa 25, Ab 26, Ac 27, Ad 28, Ae 29, Af 30);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22, Y 23, Z 24, Aa 25, Ab 26, Ac 27, Ad 28, Ae 29, Af 30, Ag 31);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22, Y 23, Z 24, Aa 25, Ab 26, Ac 27, Ad 28, Ae 29, Af 30, Ag 31, Ah 32);
component_set!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15, Q 16, R 17, S 18, U 19, V 20, W 21, X 22, Y 23, Z 24, Aa 25, Ab 26, Ac 27, Ad 28, Ae 29, Af 30, Ag 31, Ah 32, Ai 33);

/// What changed in one world's components of the set `S`, to bring
/// another world up to date: per type, the values set and removed, and
/// the entities despawned. Plain data, keyed by [`Entity`] (the same in
/// every world) and by [`AssetKey`] for the asset section (applied first); `Send`, so it can be mailed between workstreams.
///
/// - **Made** by the sending world, which watches `S`
///   ([`World::collect`]). In a workstream, database store does it: a pin
///   `In<DatabaseDelta<S>>` left unlinked gets this step's changes, made after
///   the step's writes are applied. The first delta of a watch holds
///   every value, so it describes the whole set.
/// - **Applied** to the receiving world ([`World::apply_delta`]): entities
///   keep their ids there (one allocator serves every world), held from
///   the first delta that mentions them. In a workstream, database load does it: a pin `Out<DatabaseDelta<S>>` left
///   unlinked (in Begin, or in Parallel) is applied **before** the queries are
///   refreshed, so the step reads the world with the delta in it.
/// - Applied in order, deltas rebuild the set exactly, so **none may be
///   skipped**.
///
/// Within one delta, changes to one type apply in order (the later one
/// wins), types in the set's order, and despawns last. Applying empties a
/// delta and keeps its memory, so deltas can circulate (sent, applied,
/// returned) without allocating, except for values that own memory.
///
/// If the sender numbers its frames ([`World::set_frame`]), a delta says which
/// it is, and applying it takes the receiver there: both have the same frames,
/// so the receiver can keep what was on them ([`World::keep_history`]).
pub struct DatabaseDelta<S: ComponentSet> {
    columns: S::Columns,
    despawned: Vec<Entity>,
    frame: Option<u64>,
    /// Other frames' changes, appended: applied after, in order.
    later: Vec<Self>,
}

impl<S: ComponentSet> Default for DatabaseDelta<S> {
    fn default() -> Self {
        Self { columns: S::Columns::default(), despawned: Vec::new(), frame: None, later: Vec::new() }
    }
}

impl<S: ComponentSet> Clone for DatabaseDelta<S> {
    fn clone(&self) -> Self {
        Self {
            columns: self.columns.clone(),
            despawned: self.despawned.clone(),
            frame: self.frame,
            later: self.later.clone(),
        }
    }
}

impl<S: ComponentSet> std::fmt::Debug for DatabaseDelta<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DatabaseDelta")
            .field("empty", &self.is_empty())
            .field("despawned", &self.despawned.len())
            .field("frame", &self.frame)
            .field("later", &self.later.len())
            .finish()
    }
}

impl<S: ComponentSet> DatabaseDelta<S> {
    pub fn new() -> Self {
        Self::default()
    }

    /// The changes to `T` (`None`: `T` isn't in the set).
    pub fn changes<T: Component>(&self) -> Option<&Changes<T>> {
        S::column::<T>(&self.columns)
    }

    /// The changes to `T`, to add some by hand (`None`: `T` isn't in the
    /// set). Usually a world makes deltas ([`World::collect`]).
    pub fn changes_mut<T: Component>(&mut self) -> Option<&mut Changes<T>> {
        S::column_mut::<T>(&mut self.columns)
    }

    /// Set `entity`'s `T`. Ignored if `T` isn't in the set (`false`).
    pub fn set<T: Component>(&mut self, entity: Entity, value: T) -> bool {
        self.changes_mut::<T>().map(|c| c.set(entity, value)).is_some()
    }

    /// Remove `entity`'s `T`. Ignored if `T` isn't in the set (`false`).
    pub fn remove<T: Component>(&mut self, entity: Entity) -> bool {
        self.changes_mut::<T>().map(|c| c.remove(entity)).is_some()
    }

    /// Set the asset `key`'s `T`. Ignored if `T` isn't in the set (`false`).
    pub fn set_asset<T: Component>(&mut self, key: AssetKey, value: T) -> bool {
        self.changes_mut::<T>().map(|c| c.set_asset(key, value)).is_some()
    }

    /// Remove the asset `key`'s `T`. Ignored if `T` isn't in the set (`false`).
    pub fn remove_asset<T: Component>(&mut self, key: AssetKey) -> bool {
        self.changes_mut::<T>().map(|c| c.remove_asset(key)).is_some()
    }

    /// Remove `entity` and everything it has (applied last).
    pub fn despawn(&mut self, entity: Entity) {
        self.despawned.push(entity);
    }

    pub fn despawned(&self) -> &[Entity] {
        &self.despawned
    }

    /// Nothing changed.
    pub fn is_empty(&self) -> bool {
        S::is_empty(&self.columns) && self.despawned.is_empty() && self.later.iter().all(Self::is_empty)
    }

    /// Forget every change, keeping the memory.
    pub fn clear(&mut self) {
        S::clear(&mut self.columns);
        self.despawned.clear();
        self.frame = None;
        self.later.clear();
    }

    /// The sender's frame it's of (`None`: they aren't numbered). With others
    /// appended: the first's.
    pub fn frame(&self) -> Option<u64> {
        self.frame
    }

    pub(crate) fn set_frame(&mut self, frame: Option<u64>) {
        self.frame = frame;
    }

    pub(crate) fn take_frame(&mut self) -> Option<u64> {
        self.frame.take()
    }

    pub(crate) fn take_later(&mut self) -> Vec<Self> {
        std::mem::take(&mut self.later)
    }

    /// Move `later`'s changes after this one's (`later` is left empty): one
    /// delta that applies as the two would, in order. Of another frame, they're
    /// kept apart: [`changes`](Self::changes) are the first frame's.
    pub fn append(&mut self, later: &mut Self) {
        let nothing = self.frame.is_none() && self.is_empty();
        if later.frame.is_some() && !nothing && (later.frame != self.frame || !self.later.is_empty()) {
            let rest = later.take_later();
            self.later.push(std::mem::take(later));
            self.later.extend(rest);
            return;
        }
        if let Some(last) = self.later.last_mut() {
            return last.append(later); // of no frame: the last one's
        }
        if nothing {
            self.frame = later.frame;
        }
        later.frame = None;
        self.later.append(&mut later.later);
        S::append(&mut self.columns, &mut later.columns);
        self.despawned.append(&mut later.despawned);
    }

    pub(crate) fn parts_mut(&mut self) -> (&mut S::Columns, &mut Vec<Entity>) {
        (&mut self.columns, &mut self.despawned)
    }
}

// ---- in a workstream: database store makes deltas, database load applies them -----------------

/// Several writers' deltas drain into database load's input, in the order the
/// writers run: the later writer's apply after.
impl<S: ComponentSet> Merge for DatabaseDelta<S> {
    fn supports(mode: MergeMode) -> bool {
        matches!(mode, MergeMode::Single | MergeMode::Drain)
    }
    fn clear(&mut self) {
        DatabaseDelta::clear(self);
    }
    /// Never called: copying isn't supported (see `supports`).
    fn merge(&mut self, _other: &Self, _mode: MergeMode) {}
    fn drain(&mut self, other: &mut Self) {
        self.append(other);
    }
}

/// The kind of [`Mark`] delta pins carry.
pub(crate) struct DeltaKind;

/// What a delta pin's mark carries.
pub(crate) struct DeltaInfo {
    pub port: PortType,
    pub set: TypeId,
    /// Start watching the set (database store, when it's built).
    pub watch: fn(&mut World),
    /// Fill the (type-erased) delta with what changed since the last time.
    pub collect: fn(&mut dyn Any, &mut World),
    /// Apply the (type-erased) delta, emptying it.
    pub apply: fn(&mut dyn Any, &mut World),
    /// Applied after the others.
    pub last: bool,
}

fn watch<S: ComponentSet>(world: &mut World) {
    world.watch::<S>();
}

fn collect<S: ComponentSet>(delta: &mut dyn Any, world: &mut World) {
    if let Some(delta) = delta.downcast_mut::<DatabaseDelta<S>>() {
        world.collect(delta);
    }
}

fn apply<S: ComponentSet>(delta: &mut dyn Any, world: &mut World) {
    if let Some(delta) = delta.downcast_mut::<DatabaseDelta<S>>() {
        world.apply_delta(delta);
    }
}

impl<S: ComponentSet> Marked for DatabaseDelta<S> {
    fn mark() -> Mark {
        let info = DeltaInfo {
            port: PortType::merging::<DatabaseDelta<S>>(),
            set: TypeId::of::<S>(),
            watch: watch::<S>,
            collect: collect::<S>,
            apply: apply::<S>,
            last: false,
        };
        Mark { kind: TypeId::of::<DeltaKind>(), info: Arc::new(info) }
    }
}
