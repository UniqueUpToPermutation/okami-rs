//! [`SparseSet`]: one component type's storage (design E3); [`AssetSet`]:
//! the same in the asset section.

use std::{
    any::{Any, TypeId},
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    sync::atomic::{AtomicU64, Ordering},
};

use okami_asset::AssetKey;

use crate::{Component, Entity};

/// Entity indices per page of the sparse array. Pages are made when an
/// index in them is first used, so a few entities with large indices don't
/// cost a huge array.
const PAGE: usize = 1024;
const EMPTY: u32 = u32::MAX;

/// One component type's values: a paged sparse array (entity index →
/// dense slot) and dense arrays of entities and values. Insert, remove
/// and lookup are O(1); iterating walks the dense arrays.
#[derive(Clone)]
pub struct SparseSet<T> {
    pages: Vec<Option<Box<[u32; PAGE]>>>,
    entities: Vec<Entity>,
    values: Vec<T>,
    /// Which write each value is of: no two writes of the process have the
    /// same, so equal stamps mean an equal value (how a snapshot knows what
    /// changed since, without comparing values).
    stamps: Vec<u64>,
    /// See [`shape`](Self::shape) and [`written`](Self::written).
    shape: u64,
    written: u64,
}

/// A map by component type. A `TypeId` is a good hash already, and the maps are looked in
/// for every component read: hashing it again (std's hash holds off attackers, of which there are none
/// here) cost more than the rest of reading one.
pub(crate) type TypeMap<V> = HashMap<TypeId, V, BuildHasherDefault<TypeHasher>>;

#[derive(Default)]
pub(crate) struct TypeHasher(u64);

impl Hasher for TypeHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = n;
    }
    fn write(&mut self, bytes: &[u8]) {
        // Not what a `TypeId` does today; right all the same if it ever does.
        for &byte in bytes {
            self.0 = (self.0.rotate_left(5) ^ u64::from(byte)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }
}

/// The next write's stamp. (0: nothing was ever written.)
static NEXT_STAMP: AtomicU64 = AtomicU64::new(1);

pub(crate) fn stamp() -> u64 {
    // Only unique, in no order: nothing else is read by it.
    NEXT_STAMP.fetch_add(1, Ordering::Relaxed)
}

impl<T> Default for SparseSet<T> {
    fn default() -> Self {
        Self { pages: Vec::new(), entities: Vec::new(), values: Vec::new(), stamps: Vec::new(), shape: 0, written: 0 }
    }
}

impl<T> SparseSet<T> {
    fn slot(&self, index: u32) -> Option<usize> {
        let i = index as usize;
        let page = self.pages.get(i / PAGE)?.as_ref()?;
        let slot = page[i % PAGE];
        (slot != EMPTY).then_some(slot as usize)
    }

    fn set_slot(&mut self, index: u32, slot: u32) {
        let i = index as usize;
        if self.pages.len() <= i / PAGE {
            self.pages.resize_with(i / PAGE + 1, || None);
        }
        self.pages[i / PAGE].get_or_insert_with(|| Box::new([EMPTY; PAGE]))[i % PAGE] = slot;
    }

    /// `entity`'s value (`None`: it has none, or `entity` is stale).
    pub fn get(&self, entity: Entity) -> Option<&T> {
        let slot = self.slot(entity.index())?;
        (self.entities[slot] == entity).then(|| &self.values[slot])
    }

    /// `entity`'s value, to change in place.
    pub fn get_mut(&mut self, entity: Entity) -> Option<&mut T> {
        let slot = self.slot(entity.index())?;
        if self.entities[slot] != entity {
            return None;
        }
        self.written = stamp();
        self.stamps[slot] = self.written;
        Some(&mut self.values[slot])
    }

    pub fn contains(&self, entity: Entity) -> bool {
        self.slot(entity.index()).is_some_and(|slot| self.entities[slot] == entity)
    }

    /// Give `entity` a value, replacing any it had (or a stale entity's
    /// with the same index). Returns the one it had.
    pub fn insert(&mut self, entity: Entity, value: T) -> Option<T> {
        self.written = stamp();
        match self.slot(entity.index()) {
            Some(slot) => {
                let was = std::mem::replace(&mut self.entities[slot], entity);
                let old = std::mem::replace(&mut self.values[slot], value);
                self.stamps[slot] = self.written;
                if was != entity {
                    self.shape = self.written;
                }
                (was == entity).then_some(old)
            }
            None => {
                self.set_slot(entity.index(), self.entities.len() as u32);
                self.entities.push(entity);
                self.values.push(value);
                self.stamps.push(self.written);
                self.shape = self.written;
                None
            }
        }
    }

    /// Which write `entity`'s value is of.
    fn stamp_of(&self, entity: Entity) -> Option<u64> {
        let slot = self.slot(entity.index())?;
        (self.entities[slot] == entity).then(|| self.stamps[slot])
    }

    /// Give `entity` what it has in `other`, as the same write: its value, or
    /// none.
    fn copy_from(&mut self, other: &Self, entity: Entity)
    where
        T: Clone,
    {
        let Some(slot) = other.slot(entity.index()).filter(|&slot| other.entities[slot] == entity) else {
            self.remove(entity);
            return;
        };
        self.insert(entity, other.values[slot].clone());
        if let Some(at) = self.slot(entity.index()) {
            self.stamps[at] = other.stamps[slot];
        }
    }

    /// Take `entity`'s value away. The last value moves into its slot, so
    /// the arrays stay dense.
    pub fn remove(&mut self, entity: Entity) -> Option<T> {
        let slot = self.slot(entity.index())?;
        if self.entities[slot] != entity {
            return None;
        }
        self.written = stamp();
        self.shape = self.written;
        self.set_slot(entity.index(), EMPTY);
        self.entities.swap_remove(slot);
        self.stamps.swap_remove(slot);
        let value = self.values.swap_remove(slot);
        if let Some(&moved) = self.entities.get(slot) {
            self.set_slot(moved.index(), slot as u32);
        }
        Some(value)
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    /// Says which entities have a value, and in which order: while it's the same (of any two sets of this
    /// type in the process), they are. What's made from that alone needn't be made again.
    pub fn shape(&self) -> u64 {
        self.shape
    }

    /// As [`shape`](Self::shape), and the values are the same too.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// The entities that have a value, in storage order.
    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    pub fn iter(&self) -> impl Iterator<Item = (Entity, &T)> {
        self.entities.iter().copied().zip(&self.values)
    }
}

/// A sparse set of some component type, for the world's map of them.
pub(crate) trait AnyStorage: Send + Sync {
    fn remove_entity(&mut self, entity: Entity);
    fn contains_entity(&self, entity: Entity) -> bool;
    /// [`Component::GOES_BACK`].
    fn goes_back(&self) -> bool;
    /// Which write `entity`'s is of ([`SparseSet::stamp_of`]).
    fn stamp(&self, entity: Entity) -> Option<u64>;
    /// [`Component::made_from`].
    fn made_from(&self, entity: Entity) -> Option<(Entity, String)>;
    /// [`Component::made_changes`].
    fn made_changes(&self, entity: Entity) -> bool;
    /// Every entity [made](Component::made_from) from another's.
    fn each_made(&self, each: &mut dyn FnMut(Entity, (Entity, String)));
    /// [`Component::MADE`].
    fn is_made(&self) -> bool;
    fn type_name(&self) -> &'static str;
    /// Give `entity` what it has in `other` (one of the same type).
    fn copy_entity(&mut self, other: &dyn AnyStorage, entity: Entity);
    /// A copy, its values in the same order.
    fn clone_box(&self) -> Box<dyn AnyStorage>;
    /// One of the same type, with nothing in it.
    fn empty_box(&self) -> Box<dyn AnyStorage>;
    /// Each entity whose value isn't the one it had `then` (one of the same
    /// type, or `None`: nothing), and whether it has one here.
    fn differences(&self, then: Option<&dyn AnyStorage>, each: &mut dyn FnMut(Entity, bool));
    /// Whether `then` has the same entities, in the same order.
    fn same_order(&self, then: &dyn AnyStorage) -> bool;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: Component> AnyStorage for SparseSet<T> {
    fn remove_entity(&mut self, entity: Entity) {
        self.remove(entity);
    }
    fn contains_entity(&self, entity: Entity) -> bool {
        self.contains(entity)
    }
    fn goes_back(&self) -> bool {
        T::GOES_BACK
    }
    fn stamp(&self, entity: Entity) -> Option<u64> {
        self.stamp_of(entity)
    }
    fn made_from(&self, entity: Entity) -> Option<(Entity, String)> {
        self.get(entity)?.made_from()
    }
    fn made_changes(&self, entity: Entity) -> bool {
        self.get(entity).is_none_or(|value| value.made_changes())
    }
    fn each_made(&self, each: &mut dyn FnMut(Entity, (Entity, String))) {
        self.iter().for_each(|(e, value)| {
            if let Some(from) = value.made_from() {
                each(e, from);
            }
        });
    }
    fn is_made(&self) -> bool {
        T::MADE
    }
    fn type_name(&self) -> &'static str {
        std::any::type_name::<T>()
    }
    fn copy_entity(&mut self, other: &dyn AnyStorage, entity: Entity) {
        if let Some(other) = other.as_any().downcast_ref::<Self>() {
            self.copy_from(other, entity);
        }
    }
    fn clone_box(&self) -> Box<dyn AnyStorage> {
        Box::new(self.clone())
    }
    fn empty_box(&self) -> Box<dyn AnyStorage> {
        Box::new(Self::default())
    }
    fn differences(&self, then: Option<&dyn AnyStorage>, each: &mut dyn FnMut(Entity, bool)) {
        let then = then.and_then(|t| t.as_any().downcast_ref::<Self>());
        for (&entity, &stamp) in then.into_iter().flat_map(|t| t.entities.iter().zip(&t.stamps)) {
            let now = self.stamp_of(entity);
            if now != Some(stamp) {
                each(entity, now.is_some());
            }
        }
        for &entity in &self.entities {
            if !then.is_some_and(|t| t.contains(entity)) {
                each(entity, true);
            }
        }
    }
    fn same_order(&self, then: &dyn AnyStorage) -> bool {
        then.as_any().downcast_ref::<Self>().is_some_and(|t| t.entities == self.entities)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// One component type's values in the **asset section**: keyed by
/// [`AssetKey`] (a path) instead of an entity. A hash index into dense
/// arrays; insert, remove and lookup are O(1), iterating walks the arrays.
pub struct AssetSet<T> {
    index: HashMap<AssetKey, usize>,
    keys: Vec<AssetKey>,
    values: Vec<T>,
}

impl<T> Default for AssetSet<T> {
    fn default() -> Self {
        Self { index: HashMap::new(), keys: Vec::new(), values: Vec::new() }
    }
}

impl<T> AssetSet<T> {
    pub fn get(&self, key: AssetKey) -> Option<&T> {
        self.index.get(&key).map(|&slot| &self.values[slot])
    }

    pub fn get_mut(&mut self, key: AssetKey) -> Option<&mut T> {
        self.index.get(&key).map(|&slot| &mut self.values[slot])
    }

    pub fn contains(&self, key: AssetKey) -> bool {
        self.index.contains_key(&key)
    }

    /// Set `key`'s value, returning the one it replaced.
    pub fn insert(&mut self, key: AssetKey, value: T) -> Option<T> {
        match self.index.get(&key) {
            Some(&slot) => Some(std::mem::replace(&mut self.values[slot], value)),
            None => {
                self.index.insert(key, self.keys.len());
                self.keys.push(key);
                self.values.push(value);
                None
            }
        }
    }

    /// Take `key`'s value away. The last value moves into its slot.
    pub fn remove(&mut self, key: AssetKey) -> Option<T> {
        let slot = self.index.remove(&key)?;
        self.keys.swap_remove(slot);
        let value = self.values.swap_remove(slot);
        if let Some(&moved) = self.keys.get(slot) {
            self.index.insert(moved, slot);
        }
        Some(value)
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The keys that have a value, in storage order.
    pub fn keys(&self) -> &[AssetKey] {
        &self.keys
    }

    pub fn iter(&self) -> impl Iterator<Item = (AssetKey, &T)> {
        self.keys.iter().copied().zip(&self.values)
    }
}
