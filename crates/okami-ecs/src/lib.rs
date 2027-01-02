//! okami's ECS (design: `docs/design/ecs.md`).
//!
//! Any workstream may have one. Its blocks reach it through **ports**:
//!
//! - an input `In<Query<Q>>` reads the entities matching `Q`, as the world
//!   was at the start of the step (`Q`: a tuple of component types, each
//!   required, or `Option<T>`, `With<T>`, `Without<T>`);
//! - an output `Out<Store<T>>` stages writes of component `T` (set or
//!   remove), `Out<Spawn>` new entities, `Out<Despawn>` removals: applied
//!   at the end of the step, the later writer winning.
//!
//! Nothing is linked by hand. Two blocks built last do it (`okami_block::late`),
//! both in the **Parallel** phase (so heavy loading and storing run on the
//! pool, alongside blocks that don't touch the world): **database load** runs
//! before every block reading a query, gets one output per query type left
//! unlinked in Parallel, and refreshes them each step; **database store** runs after
//! every block reading or writing the world, gets one input per store type,
//! draining every writer, and applies them: spawns, then sets and removes,
//! then despawns. [`phased`] builds a workstream root with both.
//!
//! **What changed**: an input `In<Changed<T>>` left unlinked gets, from
//! database load, the entities whose `T` changed since the previous step
//! (set or removed, by anyone: the previous step's writes and this step's
//! deltas), so a block can keep something derived from components up to date
//! without going through every entity (the world tracks `T` while asked).
//!
//! **The asset section** keeps components by [`AssetKey`](okami_asset::AssetKey)
//! (a path) instead of by entity: [`World::set_asset`], `In<Assets<T>>`
//! (read, fed by database load like a query), `Out<AssetStore<T>>` (staged,
//! applied by database store). Deltas carry asset changes too, by key: a path
//! means the same in every world, so they need no entity map.
//!
//! **Deltas** carry what changed in one world to another: an [`DatabaseDelta<S>`]
//! holds the changes to a [`ComponentSet`] `S` (a tuple of component
//! types). A pin `In<DatabaseDelta<S>>` left unlinked gets this step's changes
//! from database store (the world watches `S`); a pin `Out<DatabaseDelta<S>>` left
//! unlinked (in Begin, say, from mail) is applied by database load before it
//! refreshes the queries. The sim sends its scene to the renderer this
//! way; any other workstream (audio) can watch its own sets.
//!
//! ```
//! use okami_block::{Block, In, Io, Out, Ports, Workstream, Nothing};
//! use okami_ecs::{Component, Ecs, Query, Store};
//!
//! #[derive(Debug, Clone, Copy, PartialEq)]
//! struct Position(f32);
//! impl Component for Position {}
//! #[derive(Debug, Clone, Copy, PartialEq)]
//! struct Velocity(f32);
//! impl Component for Velocity {}
//!
//! #[derive(Ports, Default)]
//! struct Move {
//!     #[input]
//!     movers: In<Query<(Position, Velocity)>>,
//!     #[output]
//!     moved: Out<Store<Position>>,
//! }
//! #[okami_block::block]
//! impl Block for Move {
//!     fn process(&mut self, io: &Io) {
//!         let movers = io.read(self.movers);
//!         let mut moved = io.write(self.moved);
//!         for (entity, (position, velocity)) in movers.view().iter() {
//!             moved.set(entity, Position(position.0 + velocity.0));
//!         }
//!     }
//! }
//!
//! let ecs = Ecs::new();
//! let thing = {
//!     let mut world = ecs.world_mut();
//!     let thing = world.spawn();
//!     world.insert(thing, Position(0.0));
//!     world.insert(thing, Velocity(2.0));
//!     thing
//! };
//! let mut ws = Workstream::build(okami_ecs::phased(&ecs, Nothing, Move::default(), Nothing)).unwrap();
//! ws.step();
//! ws.step();
//! assert_eq!(ecs.world().get::<Position>(thing), Some(&Position(4.0)));
//! ```

// `#[derive(Component)]` writes `::okami_ecs::...`: in this crate too.
extern crate self as okami_ecs;

mod blocks;
mod changed;
#[doc(hidden)]
pub mod fields;
mod choices;
mod correction;
mod delta;
mod dump;
mod dynamic;
mod entity;
mod hierarchy;
mod query;
mod registry;
mod snapshot;
mod state;
mod prefab;
mod animation;
mod behaviour;
mod history;
mod marks;
mod storage;
mod store;
mod tags;
mod wire;
mod world;

pub use animation::{Animated, Animator, InstanceTracks, Playback, TimedClip, TimedSound, TrackAction, TrackCommand, TrackControl, TrackControlLinks, TriggerCommand};
pub use behaviour::Behaviour;
pub use blocks::{DatabaseLoad, DatabaseStore, EcsParallel, phased};
pub use changed::Changed;
pub use choices::{field_choices, field_types};
pub use delta::{Changes, ComponentSet, DatabaseDelta};
pub use dynamic::DynamicDelta;
pub use entity::Entity;
pub use correction::{Correction, Corrections, Easing, PutRight};
pub use history::{Blend, Jump, Shown, WorldTime};
pub use marks::{Client, PlayedBy, Role, Server, SpawnedBy};
pub use hierarchy::{Children, Disabled, Editing, Hidden, Name, PLACED, Parent, ParentQuery, Placed, PropagateTransforms, WorldTransform, propagate_transforms, scene_of};
pub use query::{AssetView, Assets, ByScene, EvenDisabled, Query, QueryData, QueryView, Term, With, Without};
pub use dump::{Dump, dump_world};
pub use fields::{AnimatedField, FieldError};
/// A field's value, as an animation track gives it.
pub use okami_animation::Value;
/// A [`Component`](trait@Component) whose fields can be set by name, so that a scene's
/// animation tracks and behaviours can: a number, 2–4 of them (`[f32; 3]`, `Vec3`, ...),
/// true or false, or an `Option` of one ([`AnimatedField`]); by a behaviour also from text, any
/// field serde reads from one (a `String`, an enum, an asset's path). By the names files
/// have (`#[serde(rename = "...")]`).
///
/// ```
/// use okami_ecs::{Component, Value};
///
/// #[derive(Clone, Default, Component)]
/// struct Glow {
///     level: f32,
///     color: [f32; 3],
///     label: String, // a behaviour's to set, not a track's
/// }
///
/// let mut glow = Glow::default();
/// glow.set_field("level", Value::number(0.5)).unwrap();
/// assert_eq!(glow.level, 0.5);
/// assert!(glow.set_field("color", Value::number(0.5)).is_err());
/// assert!(glow.set_field("label", Value::number(0.5)).is_err());
/// glow.set_text("label", "lamp").unwrap();
/// ```
///
/// In a crate that has okami_ecs only through another, say where it is:
/// `#[component(crate = okami_sim::okami_ecs)]`. One holding entities:
/// `#[component(map_entities = function)]`, called with each field and [`map_entities`](Component::map_entities)'s `map`.
pub use okami_ecs_derive::Component;
pub use registry::{ComponentError, ComponentRegistry, FieldMark, DynamicValue, MakeFn, RemoveFn, WriteFn};
pub use prefab::{MAX_PREFAB_DEPTH, PrefabInstance, Prefab, PrefabBackend, PrefabUploader, PrefabEntity, PrefabIndex, PrefabImporter, PrefabParams};
pub use snapshot::Snapshot;
pub use state::{Corrected, SceneChanges, SharedName, SharedNames, StateReader, StateWriter};
pub use wire::{from_bytes, to_bytes};
pub use storage::{AssetSet, SparseSet};
pub use behaviour::FieldEdit;
pub use store::{AssetStore, Despawn, DynamicStore, Instantiate, Spawn, Store};
pub use tags::{Tagged, TaggedView, Tags, check_tag, declare_tags, declared_tags};
pub use world::World;

use std::sync::Arc;

use atomic_refcell::AtomicRefCell;
/// The borrows [`Ecs::world`] and [`Ecs::world_mut`] hand out.
pub use atomic_refcell::{AtomicRef, AtomicRefMut};

/// A component: any `Send + Sync + 'static` Rust type, marked with
/// `impl Component for MyType {}` (the marker is what lets a query say
/// `Option<T>` or `With<T>` next to plain types), or with
/// [`#[derive(Component)]`](derive@Component), which lets a scene's animations and behaviours set its fields too.
///
/// `Clone`, so that a world can be copied whole and gone back to
/// ([`Snapshot`]): keep what's large in an `Arc`.
pub trait Component: Clone + Send + Sync + 'static {
    /// Whether it goes with the step rather than the entity: going back
    /// ([`World::load_snapshot`]) puts it back, and steps stepped again write it, on
    /// local entities too (those not [`Server`]). For what the engine or a game keeps
    /// about a whole scene on its root, like its clock.
    const GOES_BACK: bool = false;

    /// Whether it says that its entity was made from another's components
    /// ([`made_from`](Self::made_from)).
    const MADE: bool = false;

    /// For a component that says its entity was made from another's components (a grid's
    /// tile): that one, and what tells apart all that's made from it. Each program
    /// makes those by itself, so they aren't sent, and that's how they're called.
    fn made_from(&self) -> Option<(Entity, String)> {
        None
    }

    /// Whether what happens to an entity [made](Self::made_from) so afterwards is sent to others
    /// playing (a crate that's pushed). `false`: it's never more than what it was made from (a CSG
    /// object's collider), and has its name only for others to refer to it.
    fn made_changes(&self) -> bool {
        true
    }

    /// Replace every [`Entity`] this value refers to with `map(entity)`.
    /// Called whenever the value moves to entities it didn't know: a delta
    /// applied to another world, a scene instantiated, a placeholder
    /// resolved by database store. Only a component that holds entities
    /// (like [`Parent`]) needs it; the default does nothing.
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        let _ = map;
    }

    /// The field called `name`, if it's one an animation track can set.
    /// [`#[derive(Component)]`](derive@Component) writes it.
    fn field(&self, name: &str) -> Option<Value> {
        let _ = name;
        None
    }

    /// Whether it has a field called `name` that [`set_field`](Self::set_field) or
    /// [`set_text`](Self::set_text) knows (its type may still take neither).
    fn has_field(name: &str) -> bool {
        let _ = name;
        false
    }

    /// Set the field called `name`, as an animation track does each step.
    /// [`#[derive(Component)]`](derive@Component) writes it; without it, no field can be animated.
    fn set_field(&mut self, name: &str, value: Value) -> Result<(), FieldError> {
        let _ = (name, value);
        Err(FieldError::Unknown)
    }

    /// Set the field called `name` from text, as a behaviour may: read as from a file.
    /// [`#[derive(Component)]`](derive@Component) writes it.
    fn set_text(&mut self, name: &str, text: &str) -> Result<(), FieldError> {
        let _ = (name, text);
        Err(FieldError::Unknown)
    }
}

/// An entity of the scene editor's own (its camera), in the world it
/// lends to Play: no scene's, kept when a play is cleared away.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EditorOnly;

impl Component for EditorOnly {}

/// Here, not in okami-asset (which defines it, and which okami-ecs depends
/// on): the orphan rule lets only the trait's crate or the type's crate
/// write this impl.
impl Component for okami_asset::Transform {
    /// What a behaviour sets of one (the sim does it, typed).
    fn has_field(name: &str) -> bool {
        matches!(name, "translation" | "rotation_degrees" | "scale")
    }
}

/// Mesh data, for the same reason.
impl Component for okami_geometry::Points {}
impl Component for okami_geometry::EdgeTopology {}
impl Component for okami_geometry::FaceTopology {}
impl Component for okami_geometry::PointBvh {}
impl Component for okami_geometry::FaceBvh {}

/// One workstream's ECS: its [`World`], shared by its database load (reading,
/// from any pool thread) and database store (writing, at End, when nothing else
/// runs). Cheap to clone (shared).
#[derive(Clone, Default)]
pub struct Ecs(Arc<AtomicRefCell<World>>);

impl Ecs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read the world. Panics if it's being written (only database store writes
    /// it, at End; between steps, nothing does).
    pub fn world(&self) -> AtomicRef<'_, World> {
        self.0.borrow()
    }

    /// Change the world directly: for setting it up before the workstream
    /// runs, or between steps. Blocks stage their changes instead.
    pub fn world_mut(&self) -> AtomicRefMut<'_, World> {
        self.0.borrow_mut()
    }
}

impl std::fmt::Debug for Ecs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0.try_borrow() {
            Ok(world) => f.debug_struct("Ecs").field("entities", &world.len()).finish(),
            Err(_) => f.write_str("Ecs { <being written> }"),
        }
    }
}
