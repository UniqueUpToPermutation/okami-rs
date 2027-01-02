//! Queries: [`Query<Q>`], the value of a query pin, and what `Q` can be.

use std::{any::Any, marker::PhantomData, sync::Arc};

use atomic_refcell::AtomicRef;
use okami_asset::AssetKey;
use okami_block::{Mark, Marked, PortType};

use crate::{Component, Ecs, Entity, World};

/// One part of a query: a component type `T` (required, read as `&T`),
/// `Option<T>` (read if there), [`With<T>`] or [`Without<T>`] (filters,
/// nothing read).
pub trait Term: 'static {
    type Item<'w>;
    /// `entity`'s part, or `None` if it doesn't match.
    fn fetch(world: &World, entity: Entity) -> Option<Self::Item<'_>>;
    /// Whether `entity` matches, without making its part.
    fn matches(world: &World, entity: Entity) -> bool {
        Self::fetch(world, entity).is_some()
    }
    /// The entities that can match, if this part narrows them down (a
    /// required component: those that have it).
    fn candidates(world: &World) -> Option<&[Entity]> {
        let _ = world;
        None
    }
    /// Says which entities match: while it's the same, they are, in the same
    /// order ([`World::shape_of`] what it looks at; 0: all of them, always).
    fn shape(world: &World) -> u64;
}

impl<T: Component> Term for T {
    type Item<'w> = &'w T;
    fn fetch(world: &World, entity: Entity) -> Option<&T> {
        world.get::<T>(entity)
    }
    fn candidates(world: &World) -> Option<&[Entity]> {
        Some(world.storage::<T>().map_or(&[], |s| s.entities()))
    }
    fn shape(world: &World) -> u64 {
        world.shape_of::<T>()
    }
}

impl<T: Component> Term for Option<T> {
    type Item<'w> = Option<&'w T>;
    fn fetch(world: &World, entity: Entity) -> Option<Option<&T>> {
        Some(world.get::<T>(entity))
    }
    fn matches(_world: &World, _entity: Entity) -> bool {
        true
    }
    fn shape(_world: &World) -> u64 {
        0
    }
}

/// Matches entities that have a `T`, without reading it.
pub struct With<T>(PhantomData<fn() -> T>);

impl<T: Component> Term for With<T> {
    type Item<'w> = ();
    fn fetch(world: &World, entity: Entity) -> Option<()> {
        world.get::<T>(entity).map(|_| ())
    }
    fn candidates(world: &World) -> Option<&[Entity]> {
        Some(world.storage::<T>().map_or(&[], |s| s.entities()))
    }
    fn shape(world: &World) -> u64 {
        world.shape_of::<T>()
    }
}

/// Matches entities that have no `T`.
pub struct Without<T>(PhantomData<fn() -> T>);

impl<T: Component> Term for Without<T> {
    type Item<'w> = ();
    fn fetch(world: &World, entity: Entity) -> Option<()> {
        world.get::<T>(entity).is_none().then_some(())
    }
    fn shape(world: &World) -> u64 {
        world.shape_of::<T>()
    }
}

/// What a [`Query`] asks for: a tuple of [`Term`]s, `(A,)` to `(A, ..., H)`.
pub trait QueryData: 'static {
    type Item<'w>;
    fn fetch(world: &World, entity: Entity) -> Option<Self::Item<'_>>;
    /// Whether `entity` matches, without making its item.
    fn matches(world: &World, entity: Entity) -> bool;
    /// The smallest set of entities that can match (`None`: all of them).
    fn candidates(world: &World) -> Option<&[Entity]>;
    /// Every part's [`Term::shape`], in turn.
    fn shapes(world: &World, each: impl FnMut(u64));
    /// Whether all its [`candidates`](Self::candidates) match.
    const ALONE: bool;
    /// Whether what's [disabled](World::is_disabled) matches too ([`EvenDisabled`]).
    const EVEN_DISABLED: bool = false;
}

/// `Query<EvenDisabled<(A, B)>>`: as `Query<(A, B)>`, with what's
/// [`Disabled`](crate::Disabled) too: for what shows the world or makes it heard, not what
/// runs it.
pub struct EvenDisabled<Q>(PhantomData<fn() -> Q>);

impl<Q: QueryData> QueryData for EvenDisabled<Q> {
    type Item<'w> = Q::Item<'w>;
    fn fetch(world: &World, entity: Entity) -> Option<Self::Item<'_>> {
        Q::fetch(world, entity)
    }
    fn matches(world: &World, entity: Entity) -> bool {
        Q::matches(world, entity)
    }
    fn candidates(world: &World) -> Option<&[Entity]> {
        Q::candidates(world)
    }
    fn shapes(world: &World, each: impl FnMut(u64)) {
        Q::shapes(world, each)
    }
    const ALONE: bool = Q::ALONE;
    const EVEN_DISABLED: bool = true;
}

macro_rules! tuple_query {
    ($($t:ident),+) => {
        impl<$($t: Term),+> QueryData for ($($t,)+) {
            type Item<'w> = ($($t::Item<'w>,)+);
            fn fetch(world: &World, entity: Entity) -> Option<Self::Item<'_>> {
                Some(($($t::fetch(world, entity)?,)+))
            }
            fn matches(world: &World, entity: Entity) -> bool {
                $($t::matches(world, entity))&&+
            }
            fn candidates(world: &World) -> Option<&[Entity]> {
                [$($t::candidates(world)),+].into_iter().flatten().min_by_key(|c| c.len())
            }
            fn shapes(world: &World, mut each: impl FnMut(u64)) {
                $(each($t::shape(world));)+
            }
            const ALONE: bool = [$(stringify!($t)),+].len() == 1;
        }
    };
}
tuple_query!(A);
tuple_query!(A, B);
tuple_query!(A, B, C);
tuple_query!(A, B, C, D);
tuple_query!(A, B, C, D, E);
tuple_query!(A, B, C, D, E, F);
tuple_query!(A, B, C, D, E, F, G);
tuple_query!(A, B, C, D, E, F, G, H);

/// The value of a query pin, `In<Query<Q>>`: the entities matching `Q`, as
/// the world was at the start of the step. Left unlinked in the Parallel phase,
/// Database load provides it (one per query type, shared by every pin asking).
///
/// Read it through a [`view`](Self::view), which borrows the world:
///
/// ```ignore
/// let movers = io.read(self.movers);
/// for (entity, (position, velocity)) in movers.view().iter() { ... }
/// ```
pub struct Query<Q> {
    ecs: Option<Ecs>,
    matches: Vec<Entity>,
    /// What `matches` go by, as it was when they were listed ([`Self::shapes`]).
    listed: Vec<u64>,
    query: PhantomData<fn() -> Q>,
}

impl<Q> Default for Query<Q> {
    fn default() -> Self {
        Self { ecs: None, matches: Vec::new(), listed: Vec::new(), query: PhantomData }
    }
}

impl<Q: QueryData> Query<Q> {
    /// How many entities match.
    pub fn len(&self) -> usize {
        self.matches.len()
    }

    pub fn is_empty(&self) -> bool {
        self.matches.is_empty()
    }

    /// The matching entities.
    pub fn entities(&self) -> &[Entity] {
        &self.matches
    }

    /// Borrow the world to read the matches. Empty if the pin isn't fed
    /// by an ECS (e.g. the workstream has none).
    pub fn view(&self) -> QueryView<'_, Q> {
        QueryView { world: self.ecs.as_ref().map(Ecs::world), matches: &self.matches, query: PhantomData }
    }

    /// Recompute the matches from `ecs`'s world as it is now. Database load
    /// does this for query pins each step; call it to use a query outside
    /// a workstream (a renderer driven by hand, tests). Keeps its capacity.
    /// Panics if the world is being written.
    pub fn refresh_from(&mut self, ecs: &Ecs) {
        let world = ecs.world();
        if self.is_stale(ecs, &world) {
            self.list(&world);
        }
    }

    /// Everything that says what matches, and in which order.
    fn shapes(world: &World) -> impl Iterator<Item = u64> {
        let (mut parts, mut count) = ([0; 8], 0);
        Q::shapes(world, |shape| {
            parts[count] = shape;
            count += 1;
        });
        // (With no part to go by, all of them.)
        let all = if Q::candidates(world).is_none() { world.shape() } else { 0 };
        parts.into_iter().chain([all]).chain(world.leaving_out(Q::EVEN_DISABLED))
    }

    /// Whether the matches may not be those listed (database load asks each step): seldom, as what's
    /// there seldom changes, only its values. Then [`list`](Self::list) them.
    fn is_stale(&mut self, ecs: &Ecs, world: &World) -> bool {
        if self.ecs.as_ref().is_none_or(|own| !Arc::ptr_eq(&own.0, &ecs.0)) {
            self.ecs = Some(ecs.clone());
        }
        !Self::shapes(world).eq(self.listed.iter().copied())
    }

    /// List the matches. Keeps its capacity.
    fn list(&mut self, world: &World) {
        self.listed.clear();
        self.listed.extend(Self::shapes(world));
        self.matches.clear();
        // What's disabled (but for `EvenDisabled`), and scenes left out (World::exclude_scenes), aren't matched.
        let disables = !Q::EVEN_DISABLED && world.disables();
        let keep = |e: Entity| Q::matches(world, e) && !world.is_excluded(e) && !(disables && world.is_disabled(e));
        match Q::candidates(world) {
            Some(candidates) if Q::ALONE && !disables && world.excluded_scenes().is_empty() => self.matches.extend_from_slice(candidates),
            Some(candidates) => self.matches.extend(candidates.iter().copied().filter(|&e| keep(e))),
            None => self.matches.extend(world.entities().filter(|&e| keep(e))),
        }
    }
}

/// A [`Query`]'s matches, with the world borrowed to read them.
pub struct QueryView<'a, Q> {
    world: Option<AtomicRef<'a, World>>,
    matches: &'a [Entity],
    query: PhantomData<fn() -> Q>,
}

/// A query's matches by scene ([`QueryView::by_scene`]): each scene's root
/// and its matches.
pub type ByScene<'a, Q> = Vec<(Entity, Vec<(Entity, <Q as QueryData>::Item<'a>)>)>;

impl<Q: QueryData> QueryView<'_, Q> {
    /// Every match: the entity and its parts.
    pub fn iter(&self) -> impl Iterator<Item = (Entity, Q::Item<'_>)> + '_ {
        let world = self.world.as_deref();
        self.matches.iter().filter_map(move |&entity| Some((entity, Q::fetch(world?, entity)?)))
    }

    /// `entity`'s parts, if it matches (any entity, not only the listed
    /// ones: the world doesn't change during the step; one left out
    /// too: [`World::is_left_out`]).
    pub fn get(&self, entity: Entity) -> Option<Q::Item<'_>> {
        Q::fetch(self.world.as_deref()?, entity)
    }

    pub fn len(&self) -> usize {
        self.matches.len()
    }

    pub fn is_empty(&self) -> bool {
        self.matches.is_empty()
    }

    /// The scene `entity` is in: its root (docs/design/scene-forest.md).
    /// `entity` itself if the pin isn't fed by an ECS.
    pub fn scene_of(&self, entity: Entity) -> Entity {
        self.world.as_deref().map_or(entity, |w| w.scene_of(entity))
    }

    /// The matches grouped by scene (docs/design/scene-forest.md step 4):
    /// each scene's root and its matches, the scenes in the order their
    /// first match comes, each scene's matches in the query's order. For a
    /// block that works per scene ("the player" is each scene's).
    ///
    /// ```ignore
    /// for (scene, players) in io.read(self.players).view().by_scene() {
    ///     let Some((player, (state,))) = players.first() else { continue };
    /// }
    /// ```
    pub fn by_scene(&self) -> ByScene<'_, Q> {
        let mut scenes: ByScene<'_, Q> = Vec::new();
        for (entity, item) in self.iter() {
            let scene = self.scene_of(entity);
            match scenes.iter_mut().find(|(s, _)| *s == scene) {
                Some((_, matches)) => matches.push((entity, item)),
                None => scenes.push((scene, vec![(entity, item)])),
            }
        }
        scenes
    }

    /// The matches in the scene whose root is `scene`, in the query's order.
    pub fn in_scene(&self, scene: Entity) -> impl Iterator<Item = (Entity, Q::Item<'_>)> + '_ {
        self.iter().filter(move |&(entity, _)| self.scene_of(entity) == scene)
    }

    /// The whole world as the step began (read-only), for what a typed
    /// query can't ask: e.g. [`World::has_component`] by a type chosen at
    /// run time. `None` if the pin isn't fed by an ECS.
    pub fn world(&self) -> Option<&World> {
        self.world.as_deref()
    }
}

// ---- the asset section ----------------------------------------------------------

/// The value of an asset pin, `In<Assets<T>>`: the asset section's `T`s
/// (by [`AssetKey`]), as the world was at the start of the step. Left
/// unlinked in the Parallel phase, database load provides it, like a query.
///
/// ```ignore
/// let textures = io.read(self.textures);
/// let textures = textures.view();
/// if let Some(backend) = textures.get(sprite.texture.key()) { ... }
/// ```
pub struct Assets<T> {
    ecs: Option<Ecs>,
    _type: PhantomData<fn() -> T>,
}

impl<T> Default for Assets<T> {
    fn default() -> Self {
        Self { ecs: None, _type: PhantomData }
    }
}

impl<T: Component> Assets<T> {
    /// Borrow the world to read the assets. Empty if the pin isn't fed by
    /// an ECS.
    pub fn view(&self) -> AssetView<'_, T> {
        AssetView { world: self.ecs.as_ref().map(Ecs::world), _type: PhantomData }
    }

    /// Read `ecs`'s assets (database load does it for pins; call it outside a
    /// workstream).
    pub fn refresh_from(&mut self, ecs: &Ecs) {
        if self.ecs.as_ref().is_none_or(|own| !Arc::ptr_eq(&own.0, &ecs.0)) {
            self.ecs = Some(ecs.clone());
        }
    }
}

/// An [`Assets`] pin's values, with the world borrowed to read them.
pub struct AssetView<'a, T> {
    world: Option<AtomicRef<'a, World>>,
    _type: PhantomData<fn() -> T>,
}

impl<T: Component> AssetView<'_, T> {
    pub fn get(&self, key: AssetKey) -> Option<&T> {
        self.world.as_deref()?.asset::<T>(key)
    }

    pub fn contains(&self, key: AssetKey) -> bool {
        self.get(key).is_some()
    }

    /// Every asset with a `T`.
    pub fn iter(&self) -> impl Iterator<Item = (AssetKey, &T)> + '_ {
        self.world.as_deref().and_then(World::asset_storage::<T>).into_iter().flat_map(|set| set.iter())
    }

    pub fn len(&self) -> usize {
        self.world.as_deref().and_then(World::asset_storage::<T>).map_or(0, |set| set.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn refresh_assets<T: Component>(value: &mut dyn Any, ecs: &Ecs, _world: &World) -> bool {
    if let Some(assets) = value.downcast_mut::<Assets<T>>() {
        assets.refresh_from(ecs);
    }
    false
}

/// The same kind of mark as queries: database load feeds it, database store runs
/// after its readers.
impl<T: Component> Marked for Assets<T> {
    fn mark() -> Mark {
        let info = QueryInfo { port: PortType::of::<Assets<T>>(), refresh: Refresh { is_stale: refresh_assets::<T>, list: |_, _| {} } };
        Mark { kind: std::any::TypeId::of::<QueryKind>(), info: Arc::new(info) }
    }
}

// ---- for database load ---------------------------------------------------------------

/// The kind of [`Mark`] query pins carry.
pub(crate) struct QueryKind;

/// Brings a query pin's value (type-erased) up to date with the world: whether that
/// leaves matches to list, and listing them (many queries' side by side).
#[derive(Clone, Copy)]
pub(crate) struct Refresh {
    pub is_stale: fn(&mut dyn Any, &Ecs, &World) -> bool,
    pub list: fn(&mut dyn Any, &World),
}

/// What a query pin's mark carries: its port type, and how to refresh it.
pub(crate) struct QueryInfo {
    pub port: PortType,
    pub refresh: Refresh,
}

fn is_stale<Q: QueryData>(value: &mut dyn Any, ecs: &Ecs, world: &World) -> bool {
    value.downcast_mut::<Query<Q>>().is_some_and(|query| query.is_stale(ecs, world))
}

fn list<Q: QueryData>(value: &mut dyn Any, world: &World) {
    if let Some(query) = value.downcast_mut::<Query<Q>>() {
        query.list(world);
    }
}

impl<Q: QueryData> Marked for Query<Q> {
    fn mark() -> Mark {
        let info = QueryInfo { port: PortType::of::<Query<Q>>(), refresh: Refresh { is_stale: is_stale::<Q>, list: list::<Q> } };
        Mark { kind: std::any::TypeId::of::<QueryKind>(), info: Arc::new(info) }
    }
}
