//! Stores: staged changes, the values of store pins (`Out<Store<T>>`,
//! `Out<Spawn>`, `Out<Despawn>`).

use std::{any::Any, collections::HashMap, sync::Arc};

use okami_asset::AssetKey;
use okami_block::{Mark, Marked, Merge, MergeMode, PortType};

use crate::{
    behaviour::FieldEdit, Component, DynamicValue, Entity, Parent, PrefabInstance, Prefab, RemoveFn, World};
use okami_asset::Resource;

/// Staged writes of component `T`, applied by database store at the end of the
/// step: [`set`](Self::set) adds or replaces, [`remove`](Self::remove)
/// takes it away. Blocks write it each step; database store empties it (it
/// drains every writer), so it starts each step empty.
///
/// # What's derived
///
/// Some writes don't count where repeating them, or overruling the host, would be wrong
/// (docs/design/multiplayer.md §3): in a step stepped again to a local entity
/// ([`World::is_left_alone`]), and on a client to what follows the host ([`World::is_followed`]). That's for
/// what goes on from what it was: a fall, a timer.
///
/// A block that only **works out** things from other components when those change (a grid's brushes) comes to
/// the same in any step, and hears of a change only once. Its writes always count, if its pins say so:
///
/// ```ignore
/// #[output(initial = Store::derived())]
/// pub transforms: Out<Store<Transform>>,
/// ```
///
/// So do [`Spawn`], [`Despawn`] and [`DynamicStore`].
pub struct Store<T> {
    writes: Vec<StoreWrite<T>>,
    derived: bool,
}

/// One write of a [`Store`].
pub(crate) struct StoreWrite<T> {
    pub entity: Entity,
    /// `None`: a removal.
    pub value: Option<T>,
    /// By a block that derives it: never dropped.
    pub derived: bool,
}

impl<T> Default for Store<T> {
    fn default() -> Self {
        Self { writes: Vec::new(), derived: false }
    }
}

impl<T: Component> Store<T> {
    /// One whose writes are [derived](Self#whats-derived): a pin's `initial`.
    pub fn derived() -> Self {
        Self { derived: true, ..Self::default() }
    }

    /// Give `entity` this `T` (added, or replacing its value). `entity` may
    /// be a placeholder spawned this step.
    pub fn set(&mut self, entity: Entity, value: T) {
        self.writes.push(StoreWrite { entity, value: Some(value), derived: self.derived });
    }

    /// Take `entity`'s `T` away.
    pub fn remove(&mut self, entity: Entity) {
        self.writes.push(StoreWrite { entity, value: None, derived: self.derived });
    }

    /// Writes staged so far this step, in order.
    pub(crate) fn writes(&self) -> &[StoreWrite<T>] {
        &self.writes
    }

    /// Writes staged so far this step.
    pub fn len(&self) -> usize {
        self.writes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.writes.is_empty()
    }
}

/// Staged writes of components whose types are chosen at run time (made by
/// [`ComponentRegistry::make`](crate::ComponentRegistry::maker) from TOML):
/// what a scene's tracks animate. Applied by database store with the typed
/// [`Store`]s (last writer wins among them too).
#[derive(Default)]
pub struct DynamicStore {
    writes: Vec<(Entity, DynamicWrite, bool)>,
    derived: bool,
}

enum DynamicWrite {
    Set(Box<dyn DynamicValue>),
    Remove(RemoveFn),
    Edit(FieldEdit),
}

impl DynamicStore {
    /// One whose writes are [derived](Store#whats-derived).
    pub fn derived() -> Self {
        Self { derived: true, ..Self::default() }
    }

    /// Give `entity` this value (added, or replacing its type's).
    pub fn set(&mut self, entity: Entity, value: Box<dyn DynamicValue>) {
        self.writes.push((entity, DynamicWrite::Set(value), self.derived));
    }

    /// Change fields of a component of `entity`'s, the rest as they are when it's applied
    /// ([`Behaviour::edit`](crate::Behaviour::edit)).
    pub fn edit(&mut self, entity: Entity, edit: FieldEdit) {
        self.writes.push((entity, DynamicWrite::Edit(edit), self.derived));
    }

    /// Take away `entity`'s value of the type `remove` is of
    /// ([`ComponentRegistry::remover`](crate::ComponentRegistry::remover)).
    pub fn remove(&mut self, entity: Entity, remove: RemoveFn) {
        self.writes.push((entity, DynamicWrite::Remove(remove), self.derived));
    }

    pub fn len(&self) -> usize {
        self.writes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.writes.is_empty()
    }
}

/// Staged writes of component `T` in the **asset section**, by key,
/// applied by database store at the end of the step (with the entity writes).
/// Never dropped: any key may have components.
pub struct AssetStore<T> {
    writes: Vec<(AssetKey, Option<T>)>,
}

impl<T> Default for AssetStore<T> {
    fn default() -> Self {
        Self { writes: Vec::new() }
    }
}

impl<T: Component> AssetStore<T> {
    /// Give the asset `key` this `T` (added, or replacing its value).
    pub fn set(&mut self, key: AssetKey, value: T) {
        self.writes.push((key, Some(value)));
    }

    /// Take the asset `key`'s `T` away.
    pub fn remove(&mut self, key: AssetKey) {
        self.writes.push((key, None));
    }

    pub fn len(&self) -> usize {
        self.writes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.writes.is_empty()
    }
}

/// New entities, staged: [`spawn`](Self::spawn) returns a placeholder to
/// use in stores this step; database store makes the real entities first, before
/// any write.
#[derive(Default)]
pub struct Spawn {
    spawned: Vec<(Entity, bool)>,
    derived: bool,
}

impl Spawn {
    /// One that makes what's [derived](Store#whats-derived).
    pub fn derived() -> Self {
        Self { derived: true, ..Self::default() }
    }

    /// A new entity (a placeholder until the end of the step).
    pub fn spawn(&mut self) -> Entity {
        let entity = Entity::placeholder();
        self.spawned.push((entity, self.derived));
        entity
    }

    pub fn len(&self) -> usize {
        self.spawned.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spawned.is_empty()
    }
}

/// Instances of scenes, staged:
/// [`instantiate`](Self::instantiate) returns a placeholder for the
/// instance's entity, to use in stores this step (give it a `Transform`).
/// Database store makes the entity after the step's spawns and before its
/// writes, gives it a [`PrefabInstance`] (and its `parent`'s [`Parent`]), and
/// expands the scene under it at the end of the step, or of the step its
/// data arrives ([`PrefabBackend`](crate::PrefabBackend)).
#[derive(Default)]
pub struct Instantiate {
    instances: Vec<(Entity, Resource<Prefab>, Option<Entity>)>,
}

impl Instantiate {
    /// An instance of `scene`, under `parent` if given (a placeholder
    /// until the end of the step).
    pub fn instantiate(&mut self, scene: &Resource<Prefab>, parent: Option<Entity>) -> Entity {
        let entity = Entity::placeholder();
        self.instances.push((entity, scene.clone(), parent));
        entity
    }

    pub fn len(&self) -> usize {
        self.instances.len()
    }

    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

/// Entities to remove, staged. Applied last, so other changes to them this
/// step are dropped.
#[derive(Default)]
pub struct Despawn {
    entities: Vec<(Entity, bool)>,
    derived: bool,
}

impl Despawn {
    /// One that takes away what's [derived](Store#whats-derived).
    pub fn derived() -> Self {
        Self { derived: true, ..Self::default() }
    }

    pub fn despawn(&mut self, entity: Entity) {
        self.entities.push((entity, self.derived));
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }
}

// ---- merging: database store drains every writer -----------------------------------------

/// Only `Single` and `Drain`: changes are taken, never copied.
macro_rules! drained {
    ($t:ty, $field:ident $(, $bound:ident)?) => {
        impl$(<T: $bound>)? Merge for $t {
            fn supports(mode: MergeMode) -> bool {
                matches!(mode, MergeMode::Single | MergeMode::Drain)
            }
            fn clear(&mut self) {
                self.$field.clear();
            }
            /// Never called: copying isn't supported (see `supports`).
            fn merge(&mut self, _other: &Self, _mode: MergeMode) {}
            fn drain(&mut self, other: &mut Self) {
                self.$field.append(&mut other.$field);
            }
        }
    };
}
drained!(Store<T>, writes, Component);
drained!(AssetStore<T>, writes, Component);
drained!(DynamicStore, writes);
drained!(Spawn, spawned);
drained!(Instantiate, instances);
drained!(Despawn, entities);

// ---- applying (database store) -----------------------------------------------------------

/// The kind of [`Mark`] store pins carry.
pub(crate) struct StoreKind;

/// When a store applies, within database store's turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Stage {
    Spawn,
    Instantiate,
    Write,
    Despawn,
}

/// Applies a store pin's (drained) buffer to the world, emptying it.
pub(crate) type ApplyFn = fn(&mut dyn Any, &mut World, &mut Resolve);

/// What a store pin's mark carries.
pub(crate) struct StoreInfo {
    pub port: PortType,
    pub stage: Stage,
    pub apply: ApplyFn,
}

/// This step's placeholders and the real entities they became, each with whether it's
/// [derived](Store#whats-derived).
#[derive(Default)]
pub(crate) struct Resolve(HashMap<Entity, (Entity, bool)>);

impl Resolve {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Everything written: what a step stepped again made that's local goes, since it was
    /// made the first time, and stayed; and on a client, what the host makes. (Not what's
    /// [derived](Store#whats-derived).)
    pub fn finish(&self, world: &mut World) {
        if world.is_again() || matches!(world.role(), crate::Role::Client { .. }) {
            let extra: Vec<Entity> = self.0.values().filter(|&&(e, derived)| !derived && world.is_out_of_reach(e)).map(|&(e, _)| e).collect();
            extra.into_iter().for_each(|e| {
                world.despawn(e);
            });
        }
    }

    /// The entity a write is for (`None`: a placeholder not spawned this
    /// step).
    fn real(&self, entity: Entity) -> Option<Entity> {
        if entity.is_placeholder() { self.0.get(&entity).map(|&(e, _)| e) } else { Some(entity) }
    }
}

fn apply_store<T: Component>(buffer: &mut dyn Any, world: &mut World, resolve: &mut Resolve) {
    let Some(store) = buffer.downcast_mut::<Store<T>>() else { return };
    for StoreWrite { entity: written, value, derived } in store.writes.drain(..) {
        let applied = match (resolve.real(written), value) {
            // (One just spawned isn't known to be anybody's yet: `finish`.)
            (Some(entity), _) if !derived && !written.is_placeholder() && world.drops::<T>(entity) => continue,
            (Some(entity), Some(mut value)) => {
                // A value may refer to placeholders too (a `Parent`).
                value.map_entities(&mut |e| resolve.real(e).unwrap_or(e));
                world.insert(entity, value)
            }
            (Some(entity), None) => {
                world.remove::<T>(entity);
                world.contains(entity)
            }
            (None, _) => false,
        };
        if !applied {
            world.count_dropped();
        }
    }
}

fn apply_dynamic_store(buffer: &mut dyn Any, world: &mut World, resolve: &mut Resolve) {
    let Some(store) = buffer.downcast_mut::<DynamicStore>() else { return };
    for (entity, write, derived) in store.writes.drain(..) {
        let counts = derived || entity.is_placeholder();
        let component = match &write {
            DynamicWrite::Set(value) => (**value).as_any().type_id(),
            DynamicWrite::Remove(remove) => remove.component,
            DynamicWrite::Edit(edit) => edit.component(),
        };
        let entity = resolve.real(entity);
        if !counts && entity.is_some_and(|entity| world.drops_type(entity, component, false)) {
            continue;
        }
        let applied = entity.is_some_and(|entity| match write {
            DynamicWrite::Set(mut value) => {
                value.map_entities_in(&mut |e| resolve.real(e).unwrap_or(e));
                value.insert_into(world, entity)
            }
            DynamicWrite::Remove(remove) => {
                (remove.remove)(world, entity);
                world.contains(entity)
            }
            DynamicWrite::Edit(edit) => edit.apply(world, entity),
        });
        if !applied {
            world.count_dropped();
        }
    }
}

fn apply_asset_store<T: Component>(buffer: &mut dyn Any, world: &mut World, _resolve: &mut Resolve) {
    let Some(store) = buffer.downcast_mut::<AssetStore<T>>() else { return };
    for (key, value) in store.writes.drain(..) {
        match value {
            Some(value) => world.set_asset(key, value),
            None => {
                world.remove_asset::<T>(key);
            }
        }
    }
}

fn apply_spawn(buffer: &mut dyn Any, world: &mut World, resolve: &mut Resolve) {
    let Some(spawn) = buffer.downcast_mut::<Spawn>() else { return };
    for (placeholder, derived) in spawn.spawned.drain(..) {
        let entity = world.spawn();
        resolve.0.insert(placeholder, (entity, derived));
    }
}

fn apply_instantiate(buffer: &mut dyn Any, world: &mut World, resolve: &mut Resolve) {
    let Some(instantiate) = buffer.downcast_mut::<Instantiate>() else { return };
    // Every instance's entity first: one may be another's parent.
    for (placeholder, ..) in &instantiate.instances {
        let entity = world.spawn();
        resolve.0.insert(*placeholder, (entity, false));
    }
    for (placeholder, scene, parent) in instantiate.instances.drain(..) {
        let (entity, _) = resolve.0[&placeholder];
        world.insert(entity, PrefabInstance::new(scene));
        if let Some(parent) = parent
            && !resolve.real(parent).is_some_and(|parent| world.insert(entity, Parent::new(parent)))
        {
            world.count_dropped();
        }
    }
}

fn apply_despawn(buffer: &mut dyn Any, world: &mut World, resolve: &mut Resolve) {
    let Some(despawn) = buffer.downcast_mut::<Despawn>() else { return };
    for (entity, derived) in despawn.entities.drain(..) {
        let entity = resolve.real(entity);
        if !derived && entity.is_some_and(|entity| world.is_out_of_reach(entity)) {
            continue;
        }
        let gone = entity.is_some_and(|entity| world.despawn(entity));
        if !gone {
            world.count_dropped();
        }
    }
}

fn mark(port: PortType, stage: Stage, apply: ApplyFn) -> Mark {
    Mark { kind: std::any::TypeId::of::<StoreKind>(), info: Arc::new(StoreInfo { port, stage, apply }) }
}

impl<T: Component> Marked for Store<T> {
    fn mark() -> Mark {
        mark(PortType::merging::<Store<T>>(), Stage::Write, apply_store::<T>)
    }
}

impl<T: Component> Marked for AssetStore<T> {
    fn mark() -> Mark {
        mark(PortType::merging::<AssetStore<T>>(), Stage::Write, apply_asset_store::<T>)
    }
}

impl Marked for DynamicStore {
    fn mark() -> Mark {
        mark(PortType::merging::<DynamicStore>(), Stage::Write, apply_dynamic_store)
    }
}

impl Marked for Spawn {
    fn mark() -> Mark {
        mark(PortType::merging::<Spawn>(), Stage::Spawn, apply_spawn)
    }
}

impl Marked for Instantiate {
    fn mark() -> Mark {
        mark(PortType::merging::<Instantiate>(), Stage::Instantiate, apply_instantiate)
    }
}

impl Marked for Despawn {
    fn mark() -> Mark {
        mark(PortType::merging::<Despawn>(), Stage::Despawn, apply_despawn)
    }
}
