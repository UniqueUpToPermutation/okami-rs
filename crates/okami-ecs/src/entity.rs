//! [`Entity`]: a generational index, and the allocator behind it.

use std::{
    collections::{BTreeSet, VecDeque},
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

/// An entity: an index and a generation, **the same in every world of the
/// process**: one allocator hands them out, so the renderer's entity for a
/// thing is the sim's. A world holds the entities it spawned (it owns
/// them) and those it mirrors through deltas. When the owner despawns an
/// entity its index is reused with the next generation, so an old
/// `Entity` is recognised as gone instead of naming the new one.
///
/// A **placeholder** ([`is_placeholder`](Self::is_placeholder)) is an
/// entity spawned this step ([`Spawn::spawn`](crate::Spawn::spawn)):
/// usable in any store this step, in no query (it isn't in the world
/// yet), and replaced by a real entity when database store applies the step
/// (blocks.md decision 21).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Entity {
    index: u32,
    generation: u32,
}

/// The generation that marks a placeholder (real entities skip it).
const PLACEHOLDER: u32 = u32::MAX;

/// Placeholder numbers: unique across every block and workstream (Parallel
/// blocks spawn in parallel), without coordination.
static NEXT_PLACEHOLDER: AtomicU32 = AtomicU32::new(0);

impl Entity {
    pub fn index(self) -> u32 {
        self.index
    }

    pub fn generation(self) -> u32 {
        self.generation
    }

    /// The entity as one number (its generation in the high 32 bits, its
    /// index in the low): how plain-data crates name it (okami-geometry's
    /// collision world keys nodes by it). [`from_bits`](Self::from_bits)
    /// gives it back.
    pub fn to_bits(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.index)
    }

    /// The entity [`to_bits`](Self::to_bits) made `bits` of.
    pub fn from_bits(bits: u64) -> Self {
        Self { index: bits as u32, generation: (bits >> 32) as u32 }
    }

    /// Spawned this step: not in the world until database store applies it.
    pub fn is_placeholder(self) -> bool {
        self.generation == PLACEHOLDER
    }

    /// An entity by number: the `index`th entity of a [`DynamicDelta`]
    /// (generation 0), which names entities in file order.
    ///
    /// [`DynamicDelta`]: crate::DynamicDelta
    pub(crate) fn numbered(index: u32) -> Self {
        Self { index, generation: 0 }
    }

    /// One that no world ever has: what an entity that can't be found is.
    pub(crate) const NOBODY: Self = Self { index: u32::MAX, generation: PLACEHOLDER - 1 };

    pub(crate) fn placeholder() -> Self {
        Self { index: NEXT_PLACEHOLDER.fetch_add(1, Ordering::Relaxed), generation: PLACEHOLDER }
    }
}

/// Only for the state sent to others ([`ComponentRegistry::add_state`](crate::ComponentRegistry::add_state)),
/// which writes places in a list of names instead of these. An entity's number means nothing
/// in a file or in another process.
impl serde::Serialize for Entity {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.to_bits())
    }
}

impl<'de> serde::Deserialize<'de> for Entity {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        u64::deserialize(deserializer).map(Self::from_bits)
    }
}

impl std::fmt::Debug for Entity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_placeholder() {
            write!(f, "spawned#{}", self.index)
        } else {
            write!(f, "{}v{}", self.index, self.generation)
        }
    }
}

/// The ids of every world in the process: one allocator, so an entity is
/// the same `Entity` in every workstream (the sim's, the renderer's).
/// Locked briefly by spawning and despawning an owned entity: never do
/// either on the audio thread.
#[derive(Default)]
struct Allocator {
    /// Per index: the generation in use, or the next to hand out if free.
    generations: Vec<u32>,
    /// Free indices, oldest first: reused as late as possible.
    free: VecDeque<u32>,
    /// The leases out ([`Lease`]), by number, and the next one's.
    leases: BTreeSet<u64>,
    next_lease: u64,
    /// Released while a lease was out, oldest first, with the lease that
    /// would have come next: those before it may still want it back.
    kept: VecDeque<(u64, Entity)>,
}

static ALLOCATOR: Mutex<Allocator> = Mutex::new(Allocator {
    generations: Vec::new(),
    free: VecDeque::new(),
    leases: BTreeSet::new(),
    next_lease: 0,
    kept: VecDeque::new(),
});

fn allocator() -> std::sync::MutexGuard<'static, Allocator> {
    // A panic while holding it can't leave it half-changed: carry on.
    ALLOCATOR.lock().unwrap_or_else(|p| p.into_inner())
}

impl Allocator {
    /// A new id, unique until released.
    fn allocate(&mut self) -> Entity {
        if let Some(index) = self.free.pop_front() {
            return Entity { index, generation: self.generations[index as usize] };
        }
        let index = self.generations.len() as u32;
        self.generations.push(0);
        Entity { index, generation: 0 }
    }

    /// `entity` is gone: its id is free once no lease may want it back.
    fn release(&mut self, entity: Entity) {
        if self.leases.is_empty() {
            self.free(entity);
        } else {
            self.kept.push_back((self.next_lease, entity));
        }
    }

    /// Have `entity`, released, back. `false`: it wasn't kept.
    fn reclaim(&mut self, entity: Entity) -> bool {
        let at = self.kept.iter().rposition(|&(_, e)| e == entity);
        at.and_then(|at| self.kept.remove(at)).is_some()
    }

    fn lease(&mut self) -> u64 {
        let lease = self.next_lease;
        self.next_lease += 1;
        self.leases.insert(lease);
        lease
    }

    fn end_lease(&mut self, lease: u64) {
        self.leases.remove(&lease);
        let oldest = self.leases.first().copied().unwrap_or(u64::MAX);
        while let Some((_, entity)) = self.kept.pop_front_if(|&mut (before, _)| before <= oldest) {
            self.free(entity);
        }
    }

    /// Free `entity`'s id: its index comes back with the next generation.
    fn free(&mut self, entity: Entity) {
        let next = entity.generation.wrapping_add(1);
        self.generations[entity.index as usize] = if next == PLACEHOLDER { 0 } else { next };
        self.free.push_back(entity.index);
    }
}

fn allocate() -> Entity {
    allocator().allocate()
}

fn release(entity: Entity) {
    allocator().release(entity)
}

/// While it's out, ids released since aren't given to other entities, so a
/// [`Snapshot`](crate::Snapshot) can bring them back.
pub(crate) struct Lease(u64);

impl Lease {
    pub fn take() -> Self {
        Self(allocator().lease())
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        allocator().end_lease(self.0);
    }
}

/// Whether generation `a` is later than `b` (wrapping).
fn later(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    No,
    /// Another world's entity, mirrored here (through a delta).
    Mirrored,
    /// Spawned here: this world frees its id when it despawns it.
    Owned,
}

/// What [`Entities::adopt`] did.
pub(crate) enum Adopted {
    /// It's here (already, or now).
    Yes,
    /// It's here now, replacing an earlier generation of its index, which
    /// the caller must despawn first.
    Replacing(Entity),
    /// A later generation of its index is here: `entity` is gone.
    Stale,
}

/// Which entities one world holds, by their process-wide ids.
#[derive(Default, Clone)]
pub(crate) struct Entities {
    generations: Vec<u32>,
    held: Vec<Held>,
    count: usize,
    /// Another with every other set of them.
    shape: u64,
}

impl Entities {
    /// A new entity, owned by this world.
    pub fn spawn(&mut self) -> Entity {
        let entity = allocate();
        self.hold(entity, Held::Owned);
        entity
    }

    fn hold(&mut self, entity: Entity, held: Held) {
        let i = entity.index as usize;
        if self.held.len() <= i {
            self.held.resize(i + 1, Held::No);
            self.generations.resize(i + 1, 0);
        }
        self.held[i] = held;
        self.generations[i] = entity.generation;
        self.count += 1;
        self.shape = crate::storage::stamp();
    }

    /// Hold another world's `entity` here, as it is there.
    pub fn adopt(&mut self, entity: Entity) -> Adopted {
        if entity.is_placeholder() {
            return Adopted::Stale;
        }
        let i = entity.index as usize;
        match self.held.get(i).copied().unwrap_or(Held::No) {
            Held::No => {
                self.hold(entity, Held::Mirrored);
                Adopted::Yes
            }
            _ if self.generations[i] == entity.generation => Adopted::Yes,
            _ if later(entity.generation, self.generations[i]) => {
                Adopted::Replacing(Entity { index: entity.index, generation: self.generations[i] })
            }
            _ => Adopted::Stale,
        }
    }

    /// Hold `entity`, despawned since a snapshot was taken, again; `owned`:
    /// this world spawned it.
    pub fn revive(&mut self, entity: Entity, owned: bool) {
        // Not kept: another world's. Mirrored, its id is never freed here.
        let owned = owned && allocator().reclaim(entity);
        self.hold(entity, if owned { Held::Owned } else { Held::Mirrored });
    }

    pub fn is_owned(&self, entity: Entity) -> bool {
        self.is_alive(entity) && self.held[entity.index as usize] == Held::Owned
    }

    /// Whether `entity` was despawned now (`false`: it wasn't here). Its
    /// id is freed if this world owned it.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.is_alive(entity) {
            return false;
        }
        let i = entity.index as usize;
        if self.held[i] == Held::Owned {
            release(entity);
        }
        self.held[i] = Held::No;
        self.count -= 1;
        self.shape = crate::storage::stamp();
        true
    }

    pub fn is_alive(&self, entity: Entity) -> bool {
        let i = entity.index as usize;
        !entity.is_placeholder()
            && self.held.get(i).is_some_and(|&h| h != Held::No)
            && self.generations[i] == entity.generation
    }

    pub fn len(&self) -> usize {
        self.count
    }

    /// While it's the same, so are they.
    pub fn shape(&self) -> u64 {
        self.shape
    }

    /// Every entity here, in index order.
    pub fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.held
            .iter()
            .enumerate()
            .filter(|(_, h)| **h != Held::No)
            .map(|(i, _)| Entity { index: i as u32, generation: self.generations[i] })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indices_come_back_oldest_first_with_the_next_generation() {
        let mut a = Allocator::default();
        let (x, y) = (a.allocate(), a.allocate());
        a.release(y);
        a.release(x);
        let again = a.allocate();
        assert_eq!((again.index, again.generation), (y.index, 1), "y went first");
        assert_ne!(again, y, "a stale id never names the new entity");
        assert_eq!(a.allocate().index, x.index);
        assert_eq!(a.allocate().index, 2, "then new indices");
    }

    #[test]
    fn a_released_id_waits_for_the_leases_from_before() {
        let mut a = Allocator::default();
        let (x, y) = (a.allocate(), a.allocate());
        let first = a.lease();
        a.release(x);
        let second = a.lease();
        a.release(y);
        assert_eq!(a.allocate().index, 2, "both are kept");
        a.end_lease(first);
        assert_eq!(a.allocate().index, x.index, "only the first could want x");
        assert!(!a.reclaim(x));
        assert!(a.reclaim(y), "y back, and not freed by the lease's end");
        a.end_lease(second);
        assert_eq!(a.allocate().index, 3);
    }

    #[test]
    fn a_mirror_adopts_a_later_generation_over_an_earlier_one() {
        let mut held = Entities::default();
        let old = Entity { index: 7, generation: 3 };
        let new = Entity { index: 7, generation: 4 };
        assert!(matches!(held.adopt(old), Adopted::Yes));
        assert!(matches!(held.adopt(old), Adopted::Yes), "already here");
        assert!(matches!(held.adopt(new), Adopted::Replacing(e) if e == old));
        assert!(matches!(held.adopt(Entity::placeholder()), Adopted::Stale));
        // (World::adopt despawns the old one, then adopts again.)
        held.despawn(old);
        assert!(matches!(held.adopt(new), Adopted::Yes));
        assert!(matches!(held.adopt(old), Adopted::Stale), "an earlier one can't come back");
        assert!(!held.despawn(old));
        assert_eq!(held.len(), 1);
    }
}
