//! [`World`]: the entities and their components.

use std::{
    any::{Any, TypeId},
    collections::{HashMap, HashSet},
};

use okami_asset::AssetKey;

use crate::{
    Animator, AssetSet, Behaviour, Changed, Children, Component, ComponentSet, DatabaseDelta, Entity, Parent, PrefabInstance, PrefabBackend,
    SparseSet,
    delta::Logs,
    entity::{Adopted, Entities},
    history::AnyHistory,
    hierarchy::{Unplaced, WorldTransform},
    prefab::{MAX_PREFAB_DEPTH, PrefabIndex, Unexpanded},
    storage::{AnyStorage, TypeMap, stamp},
    tags::{TagSets, Tags},
};

/// Every entity and component of one ECS, and its **asset section**:
/// components kept by [`AssetKey`] (a path) instead of by entity, with no
/// spawning or despawning (an asset is there while it has a component).
/// Blocks never change it
/// directly: they read it through queries and stage changes through
/// stores, which database store applies at the end of the step. Change it
/// directly only to set it up, or between steps ([`Ecs::world_mut`]).
///
/// [`Ecs::world_mut`]: crate::Ecs::world_mut
#[derive(Default)]
pub struct World {
    pub(crate) entities: Entities,
    pub(crate) storages: TypeMap<Box<dyn AnyStorage>>,
    /// The asset section: per type, an `AssetSet<T>`.
    assets: TypeMap<Box<dyn Any + Send + Sync>>,
    /// Each tag's entities, kept from their `Tags`.
    pub(crate) tagged: TagSets,
    /// Staged changes that came to nothing (their entity was gone).
    dropped: u64,
    /// Component sets whose changes are recorded, for [`DatabaseDelta`]s.
    pub(crate) watches: Vec<Watch>,
    /// Component types whose changes are recorded, for [`Changed`]s.
    pub(crate) tracks: Vec<Track>,
    /// Scenes left out of what blocks are handed (by root): see
    /// [`exclude_scenes`](World::exclude_scenes).
    excluded: HashSet<Entity>,
    /// Another for every other choice of them (0: none).
    exclusion: u64,
    /// What chosen types were on past frames (`history.rs`).
    pub(crate) histories: TypeMap<Box<dyn AnyHistory>>,
    /// The frame changes are made on, if they're numbered.
    pub(crate) frame: Option<u64>,
    /// The newest frame there's been, however far it's gone back since.
    pub(crate) newest: Option<u64>,
    /// `frame` was stepped already ([`is_again`](World::is_again)).
    pub(crate) again: bool,
    /// What this program is to the others playing ([`role`](World::role)).
    pub(crate) role: crate::Role,
    /// The other players stepped ahead too ([`predict_players`](World::predict_players)).
    pub(crate) guessed: HashSet<Entity>,
    /// No deltas are made for now.
    held: bool,
    /// While it's a client: the types the host sends.
    pub(crate) hosts: HashSet<TypeId>,
    /// How far from the previous frame to the newest it's looked at (while
    /// frames are numbered); `None`: at the newest.
    pub(crate) between: Option<f32>,
    /// How far what the host put right is still drawn from where it is ([`ease`](World::ease)).
    pub(crate) eased: HashMap<Entity, crate::Correction>,
    /// The frame up to which [`Corrections`](crate::Corrections) are in `eased`.
    pub(crate) eased_to: Option<u64>,
}

/// One tracked component type: the entities its changes were on since the
/// last [`World::take_changes`].
pub(crate) struct Track {
    pub(crate) component: TypeId,
    /// Not taken since tracking (re)started: the next take reports every
    /// entity with one, and nothing is logged until then.
    pub(crate) fresh: bool,
    /// Per change, the entity and whether it had one just before (repeats
    /// allowed: the first of an entity's says what it had at the start).
    pub(crate) log: Vec<(Entity, bool)>,
    /// Reused when removing repeats.
    scratch: Vec<(Entity, u32, bool)>,
}

/// One watched [`ComponentSet`]: which entities each of its types was
/// changed on since the last [`World::collect`].
#[derive(Default)]
pub(crate) struct Watch {
    /// `None` only while taken out (see `collect`).
    set: Option<TypeId>,
    types: Vec<TypeId>,
    /// Per type, the entities set or removed on (repeats allowed).
    logs: Vec<Vec<Entity>>,
    /// Per type, the asset keys set or removed on (repeats allowed).
    asset_logs: Vec<Vec<AssetKey>>,
    despawned: Vec<Entity>,
    /// Not collected yet: the first delta holds every value.
    fresh: bool,
    /// Reused when removing repeats.
    scratch: Vec<(Entity, u32)>,
    asset_scratch: Vec<(AssetKey, u32)>,
}

/// Remove repeats from `log`, keeping the first of each (so the order
/// changes were first made in stays).
fn dedup<K: Copy + Ord>(log: &mut Vec<K>, scratch: &mut Vec<(K, u32)>) {
    scratch.clear();
    scratch.extend(log.iter().enumerate().map(|(i, &e)| (e, i as u32)));
    scratch.sort_unstable();
    scratch.dedup_by_key(|(e, _)| *e);
    scratch.sort_unstable_by_key(|&(_, i)| i);
    log.clear();
    log.extend(scratch.iter().map(|&(e, _)| e));
}

impl World {
    pub fn new() -> Self {
        Self::default()
    }

    /// A new entity, with no components, owned by this world: its id is
    /// new to every world of the process.
    pub fn spawn(&mut self) -> Entity {
        self.entities.spawn()
    }

    /// Hold `entity`, another world's, here under the same id (with no
    /// components yet). Deltas do this for every entity they mention.
    /// `false`: a later generation of its index is here (`entity` is
    /// gone). An earlier generation still here is despawned first (its
    /// despawn is on its way).
    pub fn adopt(&mut self, entity: Entity) -> bool {
        match self.entities.adopt(entity) {
            Adopted::Yes => true,
            Adopted::Stale => false,
            Adopted::Replacing(old) => {
                self.despawn(old);
                matches!(self.entities.adopt(entity), Adopted::Yes)
            }
        }
    }

    /// Remove `entity`, all its components and all its descendants
    /// ([`Children`]), children first. `false`: it didn't exist. Its id is
    /// freed for reuse only if this world spawned it.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.contains(entity) {
            return false;
        }
        if let Some(children) = self.get::<Children>(entity).map(|c| c.0.clone()) {
            for child in children {
                self.despawn(child);
            }
        }
        if let Some(parent) = self.get::<Parent>(entity).map(|p| p.get()) {
            self.unlink_child(parent, entity);
        }
        self.forget_tags(entity);
        self.entities.despawn(entity);
        for track in &mut self.tracks {
            let had = self.storages.get(&track.component).is_some_and(|s| s.contains_entity(entity));
            if had && !track.fresh {
                track.log.push((entity, true));
            }
        }
        for watch in &mut self.watches {
            let had = watch.types.iter().any(|t| self.storages.get(t).is_some_and(|s| s.contains_entity(entity)));
            if had && !watch.fresh {
                watch.despawned.push(entity);
            }
        }
        if let Some(frame) = self.frame {
            for (ty, history) in &mut self.histories {
                if let Some(storage) = self.storages.get(ty) {
                    history.despawn(entity, frame, &**storage);
                }
            }
        }
        for storage in self.storages.values_mut() {
            storage.remove_entity(entity);
        }
        true
    }

    /// The entities with `tag`; `None`: there are none.
    pub fn tagged(&self, tag: &str) -> Option<&std::collections::HashSet<Entity>> {
        self.tagged.get(tag)
    }

    /// Take `entity` out of its tags' sets.
    fn forget_tags(&mut self, entity: Entity) {
        let storage = self.storages.get(&TypeId::of::<Tags>()).and_then(|s| s.as_any().downcast_ref::<SparseSet<Tags>>());
        if let Some(tags) = storage.and_then(|s| s.get(entity)) {
            self.tagged.remove(entity, tags);
        }
    }

    /// Whether `entity` exists (a placeholder or a despawned one doesn't).
    pub fn contains(&self, entity: Entity) -> bool {
        self.entities.is_alive(entity)
    }

    /// Whether `entity` has a component of the type `component` (a
    /// `TypeId`: for code that holds components of types chosen at run
    /// time, as boxed `DynamicValue`s).
    pub fn has_component(&self, entity: Entity, component: TypeId) -> bool {
        self.storages.get(&component).is_some_and(|s| s.contains_entity(entity))
    }

    /// Give `entity` a `T` (replacing any it had). `false`: it doesn't
    /// exist, and nothing changed.
    ///
    /// The hierarchy is kept here: a [`Parent`] that doesn't exist or would
    /// make a cycle is refused (`false`), and so is a [`Children`] (the
    /// world keeps those).
    pub fn insert<T: Component>(&mut self, entity: Entity, value: T) -> bool {
        if !self.contains(entity) {
            return false;
        }
        let any = &value as &dyn Any;
        if any.is::<Children>() {
            return false;
        }
        if let Some(&parent) = any.downcast_ref::<Parent>() {
            return self.set_parent(entity, parent.get());
        }
        if let Some(tags) = any.downcast_ref::<Tags>() {
            self.forget_tags(entity);
            self.tagged.add(entity, tags);
        }
        // A new scene on this entity: expanded by `expand_prefabs`.
        let new_scene = any
            .downcast_ref::<PrefabInstance>()
            .is_some_and(|p| self.get::<PrefabInstance>(entity).is_none_or(|old| old.prefab != p.prefab));
        // A transform on something not placed yet: placed by `place_new`.
        let unplaced = any.is::<okami_asset::Transform>() && self.get::<WorldTransform>(entity).is_none();
        let had = self.get::<T>(entity).is_some();
        let old = self.storage_mut::<T>().insert(entity, value);
        self.remember::<T>(entity, |_| old);
        self.touch::<T>(entity, had);
        if unplaced {
            self.storage_mut::<Unplaced>().insert(entity, Unplaced);
        }
        if new_scene {
            self.storage_mut::<Unexpanded>().insert(entity, Unexpanded { depth: 0 });
        }
        true
    }

    /// Give every entity with a new [`PrefabInstance`] its scene's entities, as
    /// children (a scene with one top entity: that one is this entity,
    /// [`DynamicDelta::set_root`](crate::DynamicDelta::set_root)), if the scene's data is here ([`PrefabBackend`], in the
    /// asset section); the others wait (a scene that failed: they stay
    /// empty). Nested prefabs expand too, down to [`MAX_PREFAB_DEPTH`].
    /// Database store runs it at the end of every step.
    pub fn expand_prefabs(&mut self) {
        loop {
            let pending: Vec<(Entity, u32)> = match self.storage::<Unexpanded>() {
                Some(s) if !s.is_empty() => s.iter().map(|(e, u)| (e, u.depth)).collect(),
                _ => return,
            };
            let mut progress = false;
            for (entity, depth) in pending {
                let backend = self.get::<PrefabInstance>(entity).map(|p| self.asset::<PrefabBackend>(p.prefab.key()).cloned());
                let data = match backend {
                    Some(None) => continue, // not loaded yet
                    Some(Some(PrefabBackend::Loaded(data))) => Some(data),
                    Some(Some(PrefabBackend::Failed(_))) | None => None,
                };
                self.storage_mut::<Unexpanded>().remove(entity);
                progress = true;
                let Some(data) = data.filter(|_| depth < MAX_PREFAB_DEPTH) else { continue };
                let own_behaviour = self.get::<Behaviour>(entity).is_some();
                for (index, local) in data.spawn_on(self, entity).into_iter().enumerate() {
                    if self.get::<PrefabIndex>(local).is_none() {
                        self.insert(local, PrefabIndex { instance: entity, index: index as u32 });
                    }
                    // Which instance its behaviours are of (its own, if the
                    // entity placing the scene has some, aren't the scene's).
                    if !(local == entity && own_behaviour)
                        && let Some(behaviour) = self.storage_mut::<Behaviour>().get_mut(local)
                    {
                        behaviour.set_instance(entity);
                    }
                    if local == entity {
                        continue;
                    }
                    if let (Some(root), Some(&at)) = (data.root(), self.get::<okami_asset::Transform>(entity))
                        && let Some(animator) = self.storage_mut::<Animator>().get_mut(local)
                    {
                        let file = data.get::<okami_asset::Transform>(root).copied().unwrap_or_default();
                        animator.place(entity, &file, &at);
                    }
                    if self.get::<Parent>(local).is_none() {
                        self.insert(local, Parent::new(entity));
                    }
                    if let Some(nested) = self.storage_mut::<Unexpanded>().get_mut(local) {
                        nested.depth = depth + 1;
                    }
                }
            }
            if !progress {
                return;
            }
        }
    }

    /// Take `entity`'s `T` away. Removing a [`Parent`] makes the entity a
    /// root; a [`Children`] can't be removed (`None`).
    pub fn remove<T: Component>(&mut self, entity: Entity) -> Option<T> {
        if TypeId::of::<T>() == TypeId::of::<Children>() {
            return None;
        }
        if TypeId::of::<T>() == TypeId::of::<Tags>() {
            self.forget_tags(entity);
        }
        let removed =
            self.storages.get_mut(&TypeId::of::<T>())?.as_any_mut().downcast_mut::<SparseSet<T>>()?.remove(entity)?;
        self.touch::<T>(entity, true);
        if let Some(parent) = (&removed as &dyn Any).downcast_ref::<Parent>() {
            self.unlink_child(parent.get(), entity);
        }
        if (&removed as &dyn Any).is::<PrefabInstance>() {
            self.storage_mut::<Unexpanded>().remove(entity);
        }
        self.remember::<T>(entity, |clone| Some(clone(&removed)));
        Some(removed)
    }

    // ---- the hierarchy ----------------------------------------------------------------

    /// Move `entity` under `parent` (both exist; checked for cycles).
    fn set_parent(&mut self, entity: Entity, parent: Entity) -> bool {
        if !self.contains(parent) || self.is_ancestor_or_self(entity, parent) {
            return false;
        }
        let old = self.get::<Parent>(entity).map(|p| p.get());
        if old == Some(parent) {
            return true;
        }
        self.storage_mut::<Parent>().insert(entity, Parent::new(parent));
        self.touch::<Parent>(entity, old.is_some());
        if let Some(old) = old {
            self.unlink_child(old, entity);
        }
        self.link_child(parent, entity);
        true
    }

    /// Put `child` in `parent`'s list.
    pub(crate) fn link_child(&mut self, parent: Entity, child: Entity) {
        let had_children = self.get::<Children>(parent).is_some();
        match self.storage_mut::<Children>().get_mut(parent) {
            Some(children) => children.0.push(child),
            None => {
                self.storage_mut::<Children>().insert(parent, Children(vec![child]));
            }
        }
        self.touch::<Children>(parent, had_children);
    }

    /// Whether `ancestor` is `entity` or above it.
    fn is_ancestor_or_self(&self, ancestor: Entity, mut entity: Entity) -> bool {
        loop {
            if entity == ancestor {
                return true;
            }
            match self.get::<Parent>(entity) {
                Some(parent) => entity = parent.get(),
                None => return false,
            }
        }
    }

    pub(crate) fn unlink_child(&mut self, parent: Entity, child: Entity) {
        let Some(children) = self.storage_mut::<Children>().get_mut(parent) else {
            return;
        };
        children.0.retain(|&c| c != child);
        if children.0.is_empty() {
            self.storage_mut::<Children>().remove(parent);
        }
        self.touch::<Children>(parent, true);
    }

    pub fn get<T: Component>(&self, entity: Entity) -> Option<&T> {
        self.storage::<T>()?.get(entity)
    }

    /// `entity`'s `T`, to change in place (directly: setting up, or
    /// between steps; blocks stage changes through stores instead). Counts
    /// as a change for watches, whether or not you change it.
    pub fn get_mut<T: Component>(&mut self, entity: Entity) -> Option<&mut T> {
        self.get::<T>(entity)?;
        if let Some(clone) = self.frame.and_then(|_| self.cloner::<T>()) {
            let old = self.get::<T>(entity).map(clone);
            self.remember::<T>(entity, |_| old);
        }
        self.touch::<T>(entity, true);
        self.storages.get_mut(&TypeId::of::<T>())?.as_any_mut().downcast_mut::<SparseSet<T>>()?.get_mut(entity)
    }

    /// How many entities exist.
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Every entity, in index order.
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entities.iter()
    }

    /// Whether `entity` is neither seen nor heard: it or an ancestor is [`Hidden`](crate::Hidden),
    /// or is a player nobody plays ([`PlayedBy`](crate::PlayedBy) and
    /// [`Disabled`](crate::Disabled)). Cheap when nothing is.
    pub fn is_hidden(&self, entity: Entity) -> bool {
        self.marked_by::<crate::Hidden>(entity).is_some() || self.is_unplayed(entity)
    }

    /// Whether `entity` is a player nobody plays, or under one: its
    /// [`PlayedBy`](crate::PlayedBy) is beside a [`Disabled`](crate::Disabled). It's neither
    /// seen nor heard, and nobody looks through its camera or hears by its listener.
    pub fn is_unplayed(&self, entity: Entity) -> bool {
        let player = self.marked_by::<crate::PlayedBy>(entity);
        player.is_some_and(|player| self.get::<crate::Disabled>(player).is_some() && self.is_disabled(player))
    }

    /// Whether `entity` is switched off: it or an ancestor is
    /// [`Disabled`](crate::Disabled), not counting its scene's root (there it only
    /// says that the scene isn't looked at). Nothing is in a scene that's
    /// [edited](crate::Editing). Cheap when nothing is.
    pub fn is_disabled(&self, entity: Entity) -> bool {
        // The nearest one's the root: nothing below it is marked.
        self.marked_by::<crate::Disabled>(entity).is_some_and(|marked| self.get::<crate::Parent>(marked).is_some())
            && self.get::<crate::Editing>(self.scene_of(entity)).is_none()
    }

    /// Whether blocks aren't handed `entity`: it's [disabled](Self::is_disabled), or in
    /// a scene [left out](Self::exclude_scenes).
    pub fn is_left_out(&self, entity: Entity) -> bool {
        self.is_excluded(entity) || self.is_disabled(entity)
    }

    /// The scene `entity` is in: its root (docs/design/scene-forest.md).
    pub fn scene_of(&self, entity: Entity) -> Entity {
        crate::hierarchy::scene_of(entity, |e| self.get::<crate::Parent>(e).map(|p| p.get()))
    }

    /// Leave the scenes rooted at `roots` out of what blocks are handed
    /// from now on: queries don't match their entities, [`Changed`]s don't
    /// list them, tag look-ups don't find them (docs/design/scene-forest.md
    /// step 3c: the scene editor's other tabs while one plays). Replaces
    /// the scenes left out before. Their entities are still in the world:
    /// `get` reads them, despawning a root takes its scene, deltas carry
    /// their changes. A new scene (an entity spawned with no parent) isn't
    /// left out.
    pub fn exclude_scenes(&mut self, roots: impl IntoIterator<Item = Entity>) {
        let roots: HashSet<Entity> = roots.into_iter().collect();
        if roots != self.excluded {
            self.exclusion = if roots.is_empty() { 0 } else { stamp() };
            self.excluded = roots;
        }
    }

    /// The scenes left out ([`exclude_scenes`](Self::exclude_scenes)), by root.
    pub fn excluded_scenes(&self) -> &HashSet<Entity> {
        &self.excluded
    }

    /// Whether `entity` is in a scene left out. Nothing is left out by
    /// default, and then it costs nothing; else it walks up to the root.
    pub fn is_excluded(&self, entity: Entity) -> bool {
        !self.excluded.is_empty() && self.excluded.contains(&self.scene_of(entity))
    }

    /// Says which entities there are: while it's the same, they are.
    pub fn shape(&self) -> u64 {
        self.entities.shape()
    }

    /// [`SparseSet::shape`] of the `T`s (0: there never were any).
    pub fn shape_of<T: Component>(&self) -> u64 {
        self.storage::<T>().map_or(0, SparseSet::shape)
    }

    /// [`SparseSet::written`] of the `T`s (0: there never were any).
    pub fn written_of<T: Component>(&self) -> u64 {
        self.storage::<T>().map_or(0, SparseSet::written)
    }

    /// Says what's under what, and which entities are [hidden](Self::is_hidden): while it's the same, they are.
    pub fn hiding(&self) -> [u64; 6] {
        let [disabled, editing, parents, spawned] = self.disabling();
        [self.shape_of::<crate::Hidden>(), self.shape_of::<crate::PlayedBy>(), disabled, editing, parents, spawned]
    }

    /// Says which entities are [disabled](Self::is_disabled).
    fn disabling(&self) -> [u64; 4] {
        // (What's above what goes by `Parent`s' and `SpawnedBy`s' values.)
        [self.shape_of::<crate::Disabled>(), self.shape_of::<crate::Editing>(), self.written_of::<Parent>(), self.written_of::<crate::SpawnedBy>()]
    }

    /// Whether any entity may be [disabled](Self::is_disabled).
    pub(crate) fn disables(&self) -> bool {
        self.storage::<crate::Disabled>().is_some_and(|s| !s.is_empty())
    }

    /// Says which entities are [left out](Self::is_left_out), or only which are of scenes
    /// that are (`even_disabled`).
    pub(crate) fn leaving_out(&self, even_disabled: bool) -> [u64; 5] {
        let [disabled, editing, parents, spawned] = match !even_disabled && self.disables() {
            true => self.disabling(),
            false if self.exclusion != 0 => [0, 0, self.written_of::<Parent>(), 0],
            false => [0; 4],
        };
        [self.exclusion, disabled, editing, parents, spawned]
    }

    /// Every scene: the entities without a parent, in index order.
    pub fn scenes(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entities().filter(|&e| self.get::<crate::Parent>(e).is_none())
    }

    // ---- the asset section ----------------------------------------------------------

    /// Set the asset `key`'s `T` (replacing any it had). Any key may have
    /// components: there's nothing to spawn.
    pub fn set_asset<T: Component>(&mut self, key: AssetKey, value: T) {
        self.asset_storage_mut::<T>().insert(key, value);
        self.touch_asset::<T>(key);
    }

    /// Take the asset `key`'s `T` away.
    pub fn remove_asset<T: Component>(&mut self, key: AssetKey) -> Option<T> {
        let removed = self.assets.get_mut(&TypeId::of::<T>())?.downcast_mut::<AssetSet<T>>()?.remove(key)?;
        self.touch_asset::<T>(key);
        Some(removed)
    }

    pub fn asset<T: Component>(&self, key: AssetKey) -> Option<&T> {
        self.asset_storage::<T>()?.get(key)
    }

    /// The asset `key`'s `T`, to change in place (directly; blocks stage
    /// changes through `AssetStore`s). Counts as a change for watches.
    pub fn asset_mut<T: Component>(&mut self, key: AssetKey) -> Option<&mut T> {
        self.asset::<T>(key)?;
        self.touch_asset::<T>(key);
        self.assets.get_mut(&TypeId::of::<T>())?.downcast_mut::<AssetSet<T>>()?.get_mut(key)
    }

    /// Every asset's `T` (`None`: no asset ever had one).
    pub fn asset_storage<T: Component>(&self) -> Option<&AssetSet<T>> {
        self.assets.get(&TypeId::of::<T>())?.downcast_ref()
    }

    fn asset_storage_mut<T: Component>(&mut self) -> &mut AssetSet<T> {
        self.assets
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(AssetSet::<T>::default()))
            .downcast_mut()
            .expect("asset storages are keyed by their type")
    }

    // ---- entities ---------------------------------------------------------------------

    /// All the `T`s (`None`: no entity ever had one).
    pub fn storage<T: Component>(&self) -> Option<&SparseSet<T>> {
        self.storages.get(&TypeId::of::<T>())?.as_any().downcast_ref()
    }

    pub(crate) fn storage_mut<T: Component>(&mut self) -> &mut SparseSet<T> {
        self.storages
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(SparseSet::<T>::default()))
            .as_any_mut()
            .downcast_mut()
            .expect("storages are keyed by their type")
    }

    /// Which write `entity`'s component of type `ty` is of: another, another number. `None`: it
    /// has none.
    pub(crate) fn stamp(&self, entity: Entity, ty: TypeId) -> Option<u64> {
        self.storages.get(&ty)?.stamp(entity)
    }

    /// The types of `entity`'s components, and their names.
    pub(crate) fn component_types(&self, entity: Entity) -> impl Iterator<Item = (TypeId, &'static str)> + '_ {
        self.storages.iter().filter(move |(_, s)| s.contains_entity(entity)).map(|(&ty, s)| (ty, s.type_name()))
    }

    /// What `entity` was made from, if it was ([`Component::made_from`]).
    pub(crate) fn made_from(&self, entity: Entity) -> Option<(Entity, String)> {
        self.storages.values().filter(|s| s.is_made()).find_map(|s| s.made_from(entity))
    }

    /// Whether what happens to `entity`, made by each program itself, is sent ([`Component::made_changes`]).
    pub(crate) fn made_changes(&self, entity: Entity) -> bool {
        self.storages.values().filter(|s| s.is_made()).all(|s| s.made_changes(entity))
    }

    /// Whether each program makes `entity` itself, from another's components.
    pub fn is_made(&self, entity: Entity) -> bool {
        self.storages.values().any(|s| s.is_made() && s.contains_entity(entity))
    }

    /// Every entity made from another's components, by what it was made from.
    pub(crate) fn all_made(&self) -> HashMap<(Entity, String), Entity> {
        let mut all = HashMap::new();
        for storage in self.storages.values().filter(|s| s.is_made()) {
            storage.each_made(&mut |entity, from| {
                all.insert(from, entity);
            });
        }
        all
    }

    /// Staged changes that came to nothing because their entity was gone
    /// (despawned, or a placeholder of another step). Never an error: a
    /// block can't know what others did this step.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub(crate) fn count_dropped(&mut self) {
        self.dropped += 1;
    }

    // ---- deltas ---------------------------------------------------------------------

    /// Record changes to the components of `S` from now on, for
    /// [`collect`](Self::collect). Watching a set already watched changes
    /// nothing. Database store does this for its delta pins.
    pub fn watch<S: ComponentSet>(&mut self) {
        let set = TypeId::of::<S>();
        if !self.watches.iter().any(|w| w.set == Some(set)) {
            let types = S::types();
            let logs = types.iter().map(|_| Vec::new()).collect();
            let asset_logs = types.iter().map(|_| Vec::new()).collect();
            self.watches.push(Watch { set: Some(set), types, logs, asset_logs, fresh: true, ..Watch::default() });
        }
    }

    /// Stop recording changes for every set but `keep` (database store, rebuilt
    /// without some delta pin).
    pub(crate) fn keep_watches(&mut self, keep: &[TypeId]) {
        self.watches.retain(|w| w.set.is_some_and(|s| keep.contains(&s)));
    }

    /// While `held`, database store makes no deltas: what's changed is in the next one made after. For
    /// steps nobody is to see, on the way to one that is.
    pub fn hold_deltas(&mut self, held: bool) {
        self.held = held;
    }

    pub(crate) fn holds_deltas(&self) -> bool {
        self.held
    }

    /// Whether changes to `S` are recorded.
    pub fn is_watched<S: ComponentSet>(&self) -> bool {
        self.watches.iter().any(|w| w.set == Some(TypeId::of::<S>()))
    }

    /// Fill `delta` (cleared first) with what changed in `S` since the
    /// last `collect` of `S`: each value set (as it is now), each removed,
    /// each entity that had one and was despawned; the same for assets
    /// (by key). The first collect of a
    /// set (watched now if it wasn't) holds **every** value instead, so it
    /// describes the whole set. Changes are recorded until collected:
    /// collect every step.
    pub fn collect<S: ComponentSet>(&mut self, delta: &mut DatabaseDelta<S>) {
        delta.clear();
        delta.set_frame(self.frame);
        self.watch::<S>();
        let set = TypeId::of::<S>();
        let Some(index) = self.watches.iter().position(|w| w.set == Some(set)) else {
            return;
        };
        // Out while it reads the world.
        let mut watch = std::mem::take(&mut self.watches[index]);
        let (columns, despawned) = delta.parts_mut();
        if watch.fresh {
            S::collect(columns, self, None);
            watch.fresh = false;
        } else {
            for log in &mut watch.logs {
                dedup(log, &mut watch.scratch);
            }
            for log in &mut watch.asset_logs {
                dedup(log, &mut watch.asset_scratch);
            }
            S::collect(columns, self, Some(Logs { entities: &watch.logs, assets: &watch.asset_logs }));
            despawned.append(&mut watch.despawned);
        }
        for log in &mut watch.logs {
            log.clear();
        }
        for log in &mut watch.asset_logs {
            log.clear();
        }
        self.watches[index] = watch;
    }

    // ---- change tracking --------------------------------------------------------------

    /// Record changes to `T` from now on, for [`take_changes`](Self::take_changes).
    /// Tracking a type already tracked changes nothing. Database load does
    /// this for its `Changed` pins.
    pub fn track<T: Component>(&mut self) {
        self.track_type(TypeId::of::<T>());
    }

    fn track_type(&mut self, component: TypeId) {
        if !self.tracks.iter().any(|t| t.component == component) {
            self.tracks.push(Track { component, fresh: true, log: Vec::new(), scratch: Vec::new() });
        }
    }

    /// Track `components` too, and start every track from scratch: the
    /// next take of each reports every entity with one (database load,
    /// built or rebuilt: a block that's new, or kept its state, catches
    /// up). Others' tracks are kept: two workstreams may take turns on one
    /// world (the scene editor's and Play's), each its own `Changed` pins.
    pub(crate) fn track_also(&mut self, components: &[TypeId]) {
        for &component in components {
            self.track_type(component);
        }
        self.restart_changes();
    }

    /// Start every track from scratch: the next take of each reports every
    /// entity with one, as a first take does. A track starting from
    /// scratch records nothing until it's taken, so a workstream that isn't
    /// stepping (its turn on a shared world over) keeps no log. Done when
    /// one workstream hands the world to another: each sees it whole.
    pub fn restart_changes(&mut self) {
        for track in &mut self.tracks {
            track.fresh = true;
            track.log.clear();
        }
    }

    /// Whether changes to `T` are recorded.
    pub fn is_tracked<T: Component>(&self) -> bool {
        self.tracks.iter().any(|t| t.component == TypeId::of::<T>())
    }

    /// Fill `changed` (emptied first) with the entities whose `T` changed
    /// since the last take, and start again: in `set` those that have a
    /// `T` now, in `removed` those that had one at the last take and
    /// haven't now. The first take (tracked now if it wasn't) has every
    /// entity with a `T` in `set`.
    pub fn take_changes<T: Component>(&mut self, changed: &mut Changed<T>) {
        changed.set.clear();
        changed.removed.clear();
        self.track::<T>();
        let ty = TypeId::of::<T>();
        let Some(index) = self.tracks.iter().position(|t| t.component == ty) else {
            return;
        };
        let storage = self.storages.get(&ty).and_then(|s| s.as_any().downcast_ref::<SparseSet<T>>());
        let track = &mut self.tracks[index];
        if std::mem::replace(&mut track.fresh, false) {
            let excluded = &self.excluded;
            let storages = &self.storages;
            changed.set.extend(
                storage
                    .into_iter()
                    .flat_map(|s| s.iter().map(|(e, _)| e))
                    .filter(|&e| excluded.is_empty() || !excluded.contains(&scene_of_in(storages, e))),
            );
            track.log.clear();
            return;
        }
        // The first change of each entity (what it had at the start), in
        // the order they were first changed.
        track.scratch.clear();
        track.scratch.extend(track.log.iter().enumerate().map(|(i, &(e, had))| (e, i as u32, had)));
        track.scratch.sort_unstable_by_key(|&(e, i, _)| (e, i));
        track.scratch.dedup_by_key(|(e, _, _)| *e);
        track.scratch.sort_unstable_by_key(|&(_, i, _)| i);
        for &(entity, _, had) in &track.scratch {
            if storage.is_some_and(|s| s.contains(entity)) {
                if self.excluded.is_empty() || !self.excluded.contains(&scene_of_in(&self.storages, entity)) {
                    changed.set.push(entity);
                }
            } else if had {
                changed.removed.push(entity);
            }
        }
        track.log.clear();
    }

    /// Bring this world up to date with `delta`, the next of its sender's
    /// deltas of `S`, emptying it. Entities keep their ids (adopted when
    /// first mentioned, [`adopt`](Self::adopt)), and assets their keys:
    /// both mean the same in every world.
    pub fn apply_delta<S: ComponentSet>(&mut self, delta: &mut DatabaseDelta<S>) {
        // One per frame, in order (`DatabaseDelta::append`).
        let later = delta.take_later();
        self.apply_one(delta);
        for mut delta in later {
            self.apply_one(&mut delta);
        }
    }

    fn apply_one<S: ComponentSet>(&mut self, delta: &mut DatabaseDelta<S>) {
        if let Some(frame) = delta.take_frame() {
            self.set_frame(frame);
        }
        let (columns, despawned) = delta.parts_mut();
        S::apply(columns, self);
        for entity in despawned.drain(..) {
            self.despawn(entity);
        }
    }

    fn touch_asset<T: Component>(&mut self, key: AssetKey) {
        let ty = TypeId::of::<T>();
        for watch in &mut self.watches {
            if watch.fresh {
                continue;
            }
            if let Some(i) = watch.types.iter().position(|&t| t == ty) {
                watch.asset_logs[i].push(key);
            }
        }
    }

    /// `entity`'s `T` changed; `had`: it had one just before.
    fn touch<T: Component>(&mut self, entity: Entity, had: bool) {
        Self::log_changes(&mut self.tracks, &mut self.watches, TypeId::of::<T>(), &[(entity, had)]);
    }

    /// Each entity's component of type `ty` changed; and whether it had one
    /// just before.
    pub(crate) fn log_changes(tracks: &mut [Track], watches: &mut [Watch], ty: TypeId, changed: &[(Entity, bool)]) {
        for track in tracks {
            if track.component == ty && !track.fresh {
                track.log.extend_from_slice(changed);
            }
        }
        for watch in watches {
            if watch.fresh {
                continue;
            }
            if let Some(i) = watch.types.iter().position(|&t| t == ty) {
                watch.logs[i].extend(changed.iter().map(|&(entity, _)| entity));
            }
        }
    }

    /// `entities` were despawned, and are here again
    /// ([`load_snapshot`](Self::load_snapshot)): the next deltas don't say
    /// they went, and say all of what they have, and what they haven't (a
    /// mirror that never heard they went has what they had just before).
    pub(crate) fn came_back(&mut self, entities: &[Entity]) {
        if entities.is_empty() {
            return;
        }
        let back: HashSet<Entity> = entities.iter().copied().collect();
        for watch in self.watches.iter_mut().filter(|w| !w.fresh) {
            watch.despawned.retain(|e| !back.contains(e));
            for log in &mut watch.logs {
                log.extend_from_slice(entities);
            }
        }
    }
}

/// The scene `entity` is in, read from the storages alone (where `self`
/// is partly borrowed: [`World::take_changes`]).
fn scene_of_in(storages: &TypeMap<Box<dyn AnyStorage>>, entity: Entity) -> Entity {
    let parents = storages.get(&TypeId::of::<Parent>()).and_then(|s| s.as_any().downcast_ref::<SparseSet<Parent>>());
    crate::hierarchy::scene_of(entity, |e| parents.and_then(|p| p.get(e)).map(|p| p.get()))
}

