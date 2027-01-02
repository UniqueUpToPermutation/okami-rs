//! Brushes on points and edges (docs/design/data-and-brushes.md §3): an
//! entity with mesh data ([`Points`], [`EdgeTopology`]) and a
//! [`PointBrushes`] or an [`EdgeBrushes`], its brush set:
//!
//! ```toml
//! [entity.Points]
//! positions = [[0, 0, 0], [4, 0, 0], [4, 0, 4]]
//! brush = [0, 2, 0]                 # each point's number (left out: all 0)
//! [entity.EdgeTopology]
//! edges = [[0, 1], [1, 2]]
//! [entity.PointBrushes]
//! brush = 1                         # those with none of their own
//! palette.1 = { type = "post", height = 1.2 }
//! palette.2 = { type = "lamp" }
//! [entity.EdgeBrushes]
//! brush = 1
//! palette.1 = { type = "rail" }
//! ```
//!
//! The types are the game's ([`Game::point_brush_type`](crate::Game::point_brush_type),
//! [`Game::edge_brush_type`](crate::Game::edge_brush_type)): a function of a
//! [`Point`] or an [`Edge`], giving the entities to make under the one with
//! the mesh, in its space. One runs when its item changes, or one within its
//! reach: points joined by an edge, edges sharing an end.
//!
//! On a [`Csg`](crate::Csg) object they run on the mesh its pieces make,
//! whose points and edges have the numbers (and other channels) of the
//! corners and edges of the pieces they were; those CSG made have none, so
//! the set's own `brush`.
//!
//! Points and edges are known by their places, so when a mesh is given more
//! or fewer, those after may be others, whose brushes run again. Points with
//! a channel [`ID`] are known by that instead ([`ElementId::Lasting`]): what
//! one made stays its own whichever others come and go, and can have a
//! [`BrushOverride`].
//!
//! **Beside a [`Terrain`] points are on it** (docs/design/terrain-brushes.md
//! §6): x and z are where, y how high over the ground. When it's sculpted
//! they go with it, and their brushes run. The engine's own type `prefab`
//! ([`PrefabBrush`]) makes a prefab at each: trees, boulders.
//!
//! ```toml
//! [entity.Points]                   # beside a Terrain
//! positions = [[12.5, 0, -3], [20, 0, 4.2]]
//! brush = [1, 1]
//! channels.id = { type = "u32", values = [1, 2] }
//! channels.rotation = { type = "vec3", values = [[0, 40, 0], [0, 310, 0]] }   # degrees
//! channels.scale = { type = "vec3", values = [[1, 1, 1], [1.2, 1.2, 1.2]] }
//! [entity.PointBrushes]
//! palette.1 = { type = "prefab", prefab = "trees/oak.prefab.toml", spacing = 4.0 }
//! ```
//!
//! **Many are made over several steps**, those nearest the camera first
//! ([`Later`]): a wood of thousands of trees in one would stop the game
//! while they're made. In a scene for several players, those nearest any of
//! them.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt::Debug,
    marker::PhantomData,
    sync::{Arc, OnceLock},
};

use glam::{EulerRot, Mat4, Quat, Vec3, Vec3Swizzles};
use okami_block::{Block, In, Io, Out, Ports, Registrar, Tag};
use okami_ecs::{AssetView, Assets, Changed, Component, Entity, Hidden, EvenDisabled, Parent, PlayedBy, Prefab, PrefabBackend, PrefabInstance, Query, Store, World};
use okami_geometry::{ChannelValue, Channels, EdgeTopology, FaceTopology, Points};
use okami_visual::{CameraQuery, TextureCollection, Transform, looked_through_entity, okami_asset::Resource, terrain::Terrain};
use serde::{Deserialize, Serialize};

use crate::csg::{COMPOSITES_MADE, CompositesMade, FaceChange, HIDE_BRUSH_MADE, is_composed};

use super::{
    BRUSH, BrushMade, BrushOutputs, BrushOverride, BrushSet, Cause, Data, DataChanges, Ground, Heard, ItemChange, Keeping, Made, MadeEntity, MadeKey,
    Moved, Output, Palette, Trigger, adopted,
    data::{OverrideQuery, Overridden, walk},
};

/// Why a point's or an edge's brush runs.
pub type ElementChange = FaceChange;

/// The channel of points' lasting numbers (`u32`), each its own, from 1.
pub const ID: &str = "id";
/// The channel of how points are turned (`vec3`: degrees, as a `Transform`'s `rotation_degrees`).
pub const ROTATION: &str = "rotation";
/// The channel of how big points are (`vec3`).
pub const SCALE: &str = "scale";

/// How a point or an edge is known, from one step to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ElementId {
    /// By its place: another, once one before it is gone.
    Index(u32),
    /// By the number it has in the channel [`ID`].
    Lasting(u32),
}

/// The engine's own point brush type, `prefab`: a prefab at each point,
/// turned and sized by its channels [`ROTATION`] and [`SCALE`]. A point that
/// moves (the ground under it sculpted) takes it along: the same entities,
/// with what was changed in them.
///
/// All but `prefab` and `lean` are what the scene editor places new ones by.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PrefabBrush {
    /// Its path. (Loaded with the scene: [`ElementBrush::prefab`].)
    pub prefab: String,
    /// Tilted with the ground, as a boulder is; else upright.
    pub lean: bool,
    /// How far apart they're placed, in metres.
    pub spacing: f32,
    /// How big: from, to.
    pub size: [f32; 2],
    /// None are placed where the ground is steeper, in degrees.
    pub steepest: f32,
}

impl Default for PrefabBrush {
    fn default() -> Self {
        Self { prefab: String::new(), lean: false, spacing: 3.0, size: [0.8, 1.2], steepest: 45.0 }
    }
}

impl PrefabBrush {
    /// Its name as a brush's `type`.
    pub const TYPE: &str = "prefab";

    /// `brush` as one (none: of another type, or a property isn't right).
    pub fn of(brush: &ElementBrush) -> Option<Self> {
        (brush.kind == Self::TYPE).then(|| Self::deserialize(toml::Value::Table(brush.properties.clone())).ok())?
    }

    /// What its prefab is called: what it makes is.
    pub fn name(&self) -> &str {
        let file = self.prefab.rsplit('/').next().unwrap_or_default();
        file.split('.').next().unwrap_or_default()
    }

    fn run(&self, prefab: &Resource<Prefab>, point: &Point<'_>) -> Output {
        let (name, at) = (self.name().to_owned(), point.placed(self.lean));
        match point.change {
            ElementChange::Created => Output::Replace(vec![MadeEntity::new(name).with(at).with(PrefabInstance::new(prefab.clone()))]),
            _ => Output::Move(vec![(name, at)]),
        }
    }
}

/// A brush of a [`PointBrushes`] or an [`EdgeBrushes`]: its `type`, one of
/// the game's or `prefab`, its other fields the type's properties.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "toml::Table", into = "toml::Table")]
pub struct ElementBrush {
    pub kind: String,
    pub properties: toml::Table,
    /// A [`PrefabBrush`]'s, held while the brush is there.
    pub prefab: Option<Resource<Prefab>>,
}

impl TryFrom<toml::Table> for ElementBrush {
    type Error = String;

    fn try_from(mut properties: toml::Table) -> Result<Self, String> {
        match properties.remove("type") {
            Some(toml::Value::String(kind)) => {
                let path = properties.get("prefab").filter(|_| kind == PrefabBrush::TYPE).cloned();
                let prefab = path.map(Resource::deserialize).transpose().map_err(|err: toml::de::Error| err.message().to_owned())?;
                Ok(Self { kind, properties, prefab })
            }
            Some(other) => Err(format!("a brush's `type` is a name, not {other}")),
            None => Err("a brush needs a `type` (one of the game's)".into()),
        }
    }
}

impl From<ElementBrush> for toml::Table {
    fn from(ElementBrush { kind, mut properties, .. }: ElementBrush) -> Self {
        properties.insert("type".into(), toml::Value::String(kind));
        properties
    }
}

/// The brush set of an entity's points ([`PointBrushes`]) or edges
/// ([`EdgeBrushes`]), whose numbers are in its mesh data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, bound = "")]
pub struct ElementBrushes<E: Element> {
    /// The number of those that have none (0: they've no brush).
    pub brush: u32,
    /// The brushes by number, from 1.
    #[serde(skip_serializing_if = "Palette::is_empty")]
    pub palette: Palette<ElementBrush>,
    #[serde(skip)]
    of: PhantomData<E>,
}

pub type PointBrushes = ElementBrushes<AtPoints>;
pub type EdgeBrushes = ElementBrushes<OnEdges>;

impl<E: Element> Default for ElementBrushes<E> {
    fn default() -> Self {
        Self { brush: 0, palette: Palette::default(), of: PhantomData }
    }
}

impl<E: Element> Component for ElementBrushes<E> {}

/// What of a mesh a set is over: [`AtPoints`] or [`OnEdges`].
pub trait Element: Copy + Default + Debug + PartialEq + Eq + Send + Sync + 'static {
    /// One, as its brush type sees it.
    type Seen<'a>;
    /// What one is called, in messages.
    const NAME: &'static str;
    const CHANGES: Tag<DataChanges<Elements<Self>>>;

    fn channels(data: &ElementData<Self>) -> &Channels;
    /// Whether there's such a one, all of it.
    fn exists(data: &ElementData<Self>, item: u32) -> bool;
    /// Whether it's where it was (`was` its place before, `is` now), with the same beside it.
    fn same(before: &ElementData<Self>, was: u32, now: &ElementData<Self>, is: u32) -> bool;
    /// The lasting numbers it has, if any.
    fn lasting(_points: &Points) -> Option<&[u32]> {
        None
    }
    /// Where one that [`exists`](Self::exists) is.
    fn place(data: &ElementData<Self>, item: u32) -> Vec3;
    /// Those beside each, in order.
    fn adjacent(data: &ElementData<Self>) -> Vec<Vec<u32>>;
    /// `item` (one that [`exists`](Self::exists)), with those of `near` beside it.
    fn seen<'a>(on: Entity, data: &'a ElementData<Self>, item: u32, change: ElementChange, near: &[u32]) -> Self::Seen<'a>;
    /// What a type of the engine's own makes (none: `brush` isn't one).
    fn built_in(_brush: &super::Brush<toml::Table>, _prefab: Option<&Resource<Prefab>>, _seen: &Self::Seen<'_>) -> Option<Result<Output, String>> {
        None
    }
    fn key(item: ElementId) -> MadeKey;
    fn item(key: &MadeKey) -> Option<ElementId>;
}

/// The points of a mesh, as an [`Element`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AtPoints;

/// The edges of a mesh, as an [`Element`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OnEdges;

/// An entity's points or edges, and the brushes on them.
#[derive(Debug, Clone)]
pub struct ElementData<E: Element> {
    pub points: Points,
    pub edges: EdgeTopology,
    pub brushes: Arc<BrushSet<toml::Table>>,
    /// The number of those that have none.
    pub default: u32,
    /// What they're on: their y is over it.
    pub ground: Option<Ground>,
    /// The palette's prefabs, by number.
    prefabs: Arc<BTreeMap<u32, Resource<Prefab>>>,
    /// None: known by their places.
    ids: Option<Arc<Ids>>,
    /// Those whose brushes are yet to hear of them (none: they all have).
    later: Option<Later>,
    /// Worked out when first asked for.
    adjacent: Arc<OnceLock<Vec<Vec<u32>>>>,
    of: PhantomData<E>,
}

impl<E: Element> Component for ElementData<E> {}

/// Items whose brushes hear of them in later steps, a few each: until then it's as if they had no
/// brush. In the world with the rest ([`Heard`]), so a world gone back to goes on from where it was.
#[derive(Debug, Clone)]
struct Later {
    /// The items, in the order they're heard of.
    order: Arc<[u32]>,
    /// By item: its place in `order` (`u32::MAX`: not in it).
    places: Arc<[u32]>,
    /// How many have been heard of.
    heard: usize,
}

impl Later {
    /// `order`, of `of` items there are, none heard of yet.
    fn new(order: Vec<u32>, of: usize) -> Self {
        let mut places = vec![u32::MAX; of];
        order.iter().enumerate().for_each(|(place, &item)| places[item as usize] = place as u32);
        Self { order: order.into(), places: places.into(), heard: 0 }
    }

    fn waits(&self, item: u32) -> bool {
        self.places.get(item as usize).is_some_and(|&place| place != u32::MAX && place as usize >= self.heard)
    }

    /// Hear of more of them, until they make `left` entities or more (none are left: `false`).
    fn hear_more(&mut self, left: &mut usize, mut makes: impl FnMut(u32) -> usize) -> bool {
        while *left > 0 && self.heard < self.order.len() {
            *left = left.saturating_sub(makes(self.order[self.heard]));
            self.heard += 1;
        }
        self.heard < self.order.len()
    }
}

/// So many items or fewer are always made at once.
const FEW: usize = 50;
/// How many entities items new in a step make in it, and the rest in those after: so many, or a
/// part of those there are if that's more (as each step something is made in costs by all there
/// are, a big world is better filled in fewer).
const MOST_A_STEP: usize = 2000;
const PART_A_STEP: usize = 20;

/// Items' lasting numbers, and which item has each.
#[derive(Debug, PartialEq)]
struct Ids {
    of: Vec<ElementId>,
    at: HashMap<u32, u32>,
}

impl Ids {
    /// Of `numbers`; one that's 0, or another's already, is known by its place.
    fn new(numbers: &[u32]) -> Self {
        let mut at = HashMap::with_capacity(numbers.len());
        let mut id = |(index, &number): (usize, &u32)| {
            let index = index as u32;
            if number == 0 || *at.entry(number).or_insert(index) != index { ElementId::Index(index) } else { ElementId::Lasting(number) }
        };
        Self { of: numbers.iter().enumerate().map(&mut id).collect(), at }
    }
}

impl<E: Element> ElementData<E> {
    /// `set` over `points` and `edges`.
    pub fn new(set: &ElementBrushes<E>, points: Points, edges: EdgeTopology) -> Self {
        let mut brushes = BrushSet::default();
        for (number, brush) in set.palette.iter() {
            brushes.set_with(number, &brush.kind, brush.properties.clone());
        }
        let prefabs = set.palette.iter().filter_map(|(number, brush)| Some((number, brush.prefab.clone()?))).collect();
        let ids = E::lasting(&points).map(|numbers| Arc::new(Ids::new(numbers)));
        Self { points, edges, brushes: Arc::new(brushes), default: set.brush, ground: None, prefabs: Arc::new(prefabs), ids, later: None, adjacent: Arc::default(), of: PhantomData }
    }

    /// On `ground`: the points' y is over it.
    pub fn on(mut self, ground: Option<Ground>) -> Self {
        self.ground = ground;
        self
    }

    /// How the item at place `index` is known.
    pub fn id(&self, index: u32) -> ElementId {
        self.ids.as_ref().and_then(|ids| ids.of.get(index as usize)).copied().unwrap_or(ElementId::Index(index))
    }

    /// Where `id` is, if it's there.
    pub fn index(&self, id: ElementId) -> Option<u32> {
        let index = match id {
            ElementId::Index(index) => Some(index),
            ElementId::Lasting(number) => self.ids.as_ref()?.at.get(&number).copied(),
        };
        index.filter(|&index| self.id(index) == id && (index as usize) < E::channels(self).items())
    }

    /// The number of the one at `item`: its own, or the set's (0: no brush, one not heard of yet, or no such item).
    pub fn number(&self, item: u32) -> u32 {
        if !E::exists(self, item) || self.later.as_ref().is_some_and(|later| later.waits(item)) {
            return 0;
        }
        let own = E::channels(self).get::<u32>(BRUSH).and_then(|numbers| numbers.get(item as usize)).copied();
        own.filter(|&number| number != 0).unwrap_or(self.default)
    }

    /// How many entities the prefab at an item is, nested ones too (1: of the game's types, whatever
    /// they make). Worked out once a number, while none of them wait ([`number`](Self::number)).
    fn makes(&self, scenes: &AssetView<PrefabBackend>) -> impl FnMut(u32) -> usize {
        let mut known: HashMap<u32, usize> = HashMap::new();
        move |item| {
            let number = self.number(item);
            let of = || self.prefabs.get(&number).and_then(|prefab| entities_of(prefab, scenes, 0)).unwrap_or(0).max(1);
            *known.entry(number).or_insert_with(of)
        }
    }

    /// Whether a prefab of its set's is still loading.
    fn is_loading(&self, scenes: &AssetView<PrefabBackend>) -> bool {
        self.prefabs.values().any(|prefab| !prefab.is_failed() && entities_of(prefab, scenes, 0).is_none())
    }

    /// Leave those of `new` its brushes needn't hear of in this step for later ones: nearest to
    /// one of the `eyes` (in its entity's space) first, `left` entities for now.
    fn put_off(&mut self, mut new: Vec<u32>, eyes: &[Vec3], scenes: &AssetView<PrefabBackend>, left: &mut usize) {
        if !eyes.is_empty() {
            let from = |at: Vec3| eyes.iter().map(|eye| at.distance_squared(*eye)).fold(f32::INFINITY, f32::min);
            let mut far: Vec<(f32, u32)> = new.iter().map(|&item| (from(E::place(self, item)), item)).collect();
            far.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            new = far.into_iter().map(|(_, item)| item).collect();
        }
        let mut later = Later::new(new, E::channels(self).items());
        let waits = later.hear_more(left, self.makes(scenes));
        self.later = waits.then_some(later);
    }

    /// Its brushes hear of more of those put off.
    fn go_on(&mut self, scenes: &AssetView<PrefabBackend>, left: &mut usize) {
        let Some(mut later) = self.later.take() else { return };
        if later.hear_more(left, self.makes(scenes)) {
            self.later = Some(later);
        }
    }

    /// Those beside `item`: points joined to it by an edge, edges sharing an end with it.
    pub fn neighbours(&self, item: u32) -> &[u32] {
        self.adjacent.get_or_init(|| E::adjacent(self)).get(item as usize).map_or(&[], Vec::as_slice)
    }

    fn kind(&self, item: u32) -> Option<Arc<str>> {
        self.brushes.kind(self.number(item)).cloned()
    }

    fn at(&self, point: u32) -> Vec3 {
        let at = self.points.positions.get(point as usize).copied().unwrap_or_default();
        match &self.ground {
            Some(ground) => at + Vec3::Y * ground.height(at.xz()),
            None => at,
        }
    }

    /// Which way what point `point` is on faces (up, on nothing).
    fn normal(&self, point: u32) -> Vec3 {
        let at = self.points.positions.get(point as usize);
        at.zip(self.ground.as_ref()).map_or(Vec3::Y, |(at, ground)| ground.normal(at.xz()))
    }

    /// Edge `edge`'s ends that are there.
    fn ends(&self, edge: u32) -> Option<[u32; 2]> {
        let there = |point: u32| (point as usize) < self.points.positions.len();
        self.edges.ends(edge).filter(|ends| ends.iter().all(|&point| there(point)))
    }

    /// Every edge with both ends there.
    fn each_edge(&self) -> impl Iterator<Item = (u32, [u32; 2])> + '_ {
        (0..self.edges.len() as u32).filter_map(|edge| Some((edge, self.ends(edge)?)))
    }
}

/// How many entities `prefab` is, with those of the prefabs in it (`None`: one isn't there yet).
fn entities_of(prefab: &Resource<Prefab>, scenes: &AssetView<PrefabBackend>, depth: u32) -> Option<usize> {
    match scenes.get(prefab.key())? {
        PrefabBackend::Loaded(data) if depth < okami_ecs::MAX_PREFAB_DEPTH => {
            let nested = data.changes::<PrefabInstance>().into_iter().flat_map(|instances| instances.iter()).filter_map(|(_, instance)| instance);
            nested.map(|instance| entities_of(&instance.prefab, scenes, depth + 1)).sum::<Option<usize>>().map(|nested| nested + data.len())
        }
        _ => Some(0),
    }
}

/// The points or edges of entities' mesh data, as [`Data`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Elements<E: Element>(PhantomData<E>);

impl<E: Element> Data for Elements<E> {
    type View = ElementData<E>;
    type Item = ElementId;
    type Properties = toml::Table;
    const CHANGES: Tag<DataChanges<Self>> = E::CHANGES;

    fn brushes(view: &ElementData<E>) -> &BrushSet<toml::Table> {
        &view.brushes
    }

    fn number(view: &ElementData<E>, item: ElementId) -> u32 {
        view.index(item).map_or(0, |index| view.number(index))
    }

    fn numbered(view: &ElementData<E>) -> Vec<(ElementId, u32)> {
        let all = 0..E::channels(view).items() as u32;
        all.map(|index| (view.id(index), view.number(index))).filter(|&(_, number)| number != 0).collect()
    }

    fn diff(before: &ElementData<E>, now: &ElementData<E>) -> Vec<ItemChange<ElementId>> {
        let same_mesh = before.points == now.points && before.edges == now.edges;
        let same_ground = before.ground == now.ground;
        if same_mesh && same_ground && before.default == now.default && before.brushes == now.brushes {
            // Only those put off, if any: some more are heard of.
            match (&before.later, &now.later) {
                (None, None) => return Vec::new(),
                (Some(was), is) if is.as_ref().is_none_or(|is| Arc::ptr_eq(&was.order, &is.order)) => {
                    let more = &was.order[was.heard..is.as_ref().map_or(was.order.len(), |is| is.heard)];
                    return more.iter().map(|&item| ItemChange { item: now.id(item), was: 0, now: now.number(item) }).collect();
                }
                _ => {}
            }
        }
        let (old, new) = (E::channels(before), E::channels(now));
        let same = |was, is| {
            (same_mesh || old.same_values(was, new, is, BRUSH)) && (same_mesh && same_ground || E::same(before, was, now, is))
        };
        let change = |id: ElementId| {
            let (at, to) = (before.index(id).filter(|&i| E::exists(before, i)), now.index(id).filter(|&i| E::exists(now, i)));
            let number = |view: &ElementData<E>, index: Option<u32>| index.map_or(0, |index| view.number(index));
            let (was, is) = (number(before, at), number(now, to));
            let kept = match (at, to) {
                (None, None) => true,
                (Some(at), Some(to)) => before.brushes.brush(was) == now.brushes.brush(is) && same(at, to),
                _ => false,
            };
            (!kept).then_some(ItemChange { item: id, was, now: is })
        };
        let there = (0..new.items() as u32).map(|index| now.id(index));
        let gone = (0..old.items() as u32).map(|index| before.id(index)).filter(|&id| now.index(id).is_none());
        there.chain(gone).filter_map(change).collect()
    }

    fn near(view: &ElementData<E>, item: ElementId, reach: u32, visit: &mut dyn FnMut(ElementId, u32)) {
        let Some(index) = view.index(item) else { return };
        walk(index, reach, |at| view.neighbours(at), &mut |near, distance| visit(view.id(near), distance));
    }

    fn key(item: ElementId) -> MadeKey {
        E::key(item)
    }

    fn item(key: &MadeKey) -> Option<ElementId> {
        E::item(key)
    }

    fn made(key: &MadeKey) -> bool {
        E::item(key).is_some()
    }
}

/// A point of a mesh, as its brush type sees it: in the space of the entity
/// with the mesh (what it makes goes under that, so it's placed there too).
#[derive(Debug, Clone)]
pub struct Point<'a> {
    /// The entity with the mesh.
    pub on: Entity,
    /// Its place among them.
    pub index: u32,
    /// Where it is (on a terrain: on the ground there, or as high over it as it says).
    pub position: Vec3,
    /// Which way the ground it's on faces (up, if it's on none).
    pub normal: Vec3,
    /// Why its brush runs.
    pub change: ElementChange,
    /// The points joined to it by an edge (none for a type of reach 0).
    pub neighbours: Vec<PointNeighbour>,
    channels: &'a Channels,
}

/// A point joined to another by an edge.
#[derive(Debug, Clone, PartialEq)]
pub struct PointNeighbour {
    pub index: u32,
    pub position: Vec3,
    /// Its brush's type (none: no brush).
    pub brush: Option<Arc<str>>,
}

impl Point<'_> {
    /// Where something at it is: turned by its channel [`ROTATION`] and as
    /// big as [`SCALE`] says; `lean`: tilted with the ground.
    pub fn placed(&self, lean: bool) -> Transform {
        let [x, y, z] = self.value::<Vec3>(ROTATION).unwrap_or_default().to_array().map(f32::to_radians);
        let tilt = if lean { Quat::from_rotation_arc(Vec3::Y, self.normal) } else { Quat::IDENTITY };
        let scale = self.value::<Vec3>(SCALE).filter(|scale| *scale != Vec3::ZERO).unwrap_or(Vec3::ONE);
        Transform { translation: self.position, rotation: (tilt * Quat::from_euler(EulerRot::XYZ, x, y, z)).normalize(), scale }
    }

    /// Its value in the channel `name` (none: no such channel, or of
    /// another type).
    pub fn value<T: ChannelValue>(&self, name: &str) -> Option<T> {
        self.channels.get::<T>(name)?.get(self.index as usize).copied()
    }
}

/// An edge of a mesh, as its brush type sees it: in the space of the entity
/// with the mesh.
#[derive(Debug, Clone)]
pub struct Edge<'a> {
    /// The entity with the mesh.
    pub on: Entity,
    /// Its number.
    pub index: u32,
    /// Where it goes from and to.
    pub ends: [Vec3; 2],
    /// Why its brush runs.
    pub change: ElementChange,
    /// The edges sharing an end with it (none for a type of reach 0).
    pub neighbours: Vec<EdgeNeighbour>,
    channels: &'a Channels,
}

/// An edge sharing an end with another.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeNeighbour {
    pub index: u32,
    /// Which end of the other it's at: 0 or 1, in its `ends`.
    pub at: usize,
    /// Where it goes from there.
    pub to: Vec3,
    /// Its brush's type (none: no brush).
    pub brush: Option<Arc<str>>,
}

impl Edge<'_> {
    pub fn middle(&self) -> Vec3 {
        self.ends[0].midpoint(self.ends[1])
    }

    pub fn length(&self) -> f32 {
        self.ends[0].distance(self.ends[1])
    }

    /// Which way it goes, unit length (zero: its ends are at one place).
    pub fn direction(&self) -> Vec3 {
        (self.ends[1] - self.ends[0]).normalize_or_zero()
    }

    /// Its value in the channel `name` (none: no such channel, or of
    /// another type).
    pub fn value<T: ChannelValue>(&self, name: &str) -> Option<T> {
        self.channels.get::<T>(name)?.get(self.index as usize).copied()
    }
}

impl Element for AtPoints {
    type Seen<'a> = Point<'a>;
    const NAME: &'static str = "point";
    const CHANGES: Tag<DataChanges<Elements<Self>>> = Tag::named("okami_sim::brush::point_changes");

    fn channels(data: &ElementData<Self>) -> &Channels {
        &data.points.channels
    }

    fn exists(data: &ElementData<Self>, item: u32) -> bool {
        (item as usize) < data.points.positions.len()
    }

    fn same(before: &ElementData<Self>, was: u32, now: &ElementData<Self>, is: u32) -> bool {
        let beside = || {
            let ids = |view: &ElementData<Self>, item| view.neighbours(item).iter().map(|&near| view.id(near)).collect::<BTreeSet<_>>();
            before.edges == now.edges && (before.edges.is_empty() || before.ids == now.ids) || ids(before, was) == ids(now, is)
        };
        before.at(was) == now.at(is) && before.normal(was) == now.normal(is) && beside()
    }

    fn place(data: &ElementData<Self>, item: u32) -> Vec3 {
        data.at(item)
    }

    fn lasting(points: &Points) -> Option<&[u32]> {
        points.channels.get::<u32>(ID)
    }

    fn built_in(brush: &super::Brush<toml::Table>, prefab: Option<&Resource<Prefab>>, point: &Point<'_>) -> Option<Result<Output, String>> {
        if *brush.kind != *PrefabBrush::TYPE {
            return None;
        }
        let read = || {
            let settings = PrefabBrush::deserialize(toml::Value::Table(brush.properties.clone())).map_err(|e| e.message().to_owned())?;
            Ok(settings.run(prefab.ok_or("it names no `prefab`")?, point))
        };
        Some(read())
    }

    fn adjacent(data: &ElementData<Self>) -> Vec<Vec<u32>> {
        let mut near = vec![BTreeSet::new(); data.points.positions.len()];
        for (_, [a, b]) in data.each_edge().filter(|(_, [a, b])| a != b) {
            near[a as usize].insert(b);
            near[b as usize].insert(a);
        }
        near.into_iter().map(|near| near.into_iter().collect()).collect()
    }

    fn seen<'a>(on: Entity, data: &'a ElementData<Self>, item: u32, change: ElementChange, near: &[u32]) -> Point<'a> {
        let neighbour = |&index: &u32| PointNeighbour { index, position: data.at(index), brush: data.kind(index) };
        let neighbours = near.iter().map(neighbour).collect();
        Point { on, index: item, position: data.at(item), normal: data.normal(item), change, neighbours, channels: &data.points.channels }
    }

    fn key(point: ElementId) -> MadeKey {
        match point {
            ElementId::Index(point) => MadeKey::Point { point },
            ElementId::Lasting(id) => MadeKey::PointId { id },
        }
    }

    fn item(key: &MadeKey) -> Option<ElementId> {
        match key {
            MadeKey::Point { point } => Some(ElementId::Index(*point)),
            MadeKey::PointId { id } => Some(ElementId::Lasting(*id)),
            _ => None,
        }
    }
}

impl Element for OnEdges {
    type Seen<'a> = Edge<'a>;
    const NAME: &'static str = "edge";
    const CHANGES: Tag<DataChanges<Elements<Self>>> = Tag::named("okami_sim::brush::edge_changes");

    fn channels(data: &ElementData<Self>) -> &Channels {
        &data.edges.channels
    }

    fn exists(data: &ElementData<Self>, item: u32) -> bool {
        data.ends(item).is_some()
    }

    /// (Those beside it are the same unless one of them changed: a change of its own.)
    fn same(before: &ElementData<Self>, was: u32, now: &ElementData<Self>, is: u32) -> bool {
        let ends = |data: &ElementData<Self>, item| data.ends(item).map(|ends| ends.map(|point| data.at(point)));
        ends(before, was) == ends(now, is)
    }

    fn place(data: &ElementData<Self>, item: u32) -> Vec3 {
        data.ends(item).map_or(Vec3::ZERO, |[a, b]| data.at(a).midpoint(data.at(b)))
    }

    fn adjacent(data: &ElementData<Self>) -> Vec<Vec<u32>> {
        let mut at: HashMap<u32, Vec<u32>> = HashMap::new();
        for (edge, ends) in data.each_edge() {
            ends.into_iter().for_each(|point| at.entry(point).or_default().push(edge));
        }
        let mut near = vec![Vec::new(); data.edges.len()];
        for (edge, ends) in data.each_edge() {
            let beside: BTreeSet<u32> = ends.iter().flat_map(|point| &at[point]).copied().filter(|&other| other != edge).collect();
            near[edge as usize] = beside.into_iter().collect();
        }
        near
    }

    fn seen<'a>(on: Entity, data: &'a ElementData<Self>, item: u32, change: ElementChange, near: &[u32]) -> Edge<'a> {
        let ends = data.ends(item).unwrap_or_default();
        let neighbour = |&index: &u32| {
            let theirs = data.ends(index)?;
            let at = ends.iter().position(|end| theirs.contains(end))?;
            let to = if theirs[0] == ends[at] { theirs[1] } else { theirs[0] };
            Some(EdgeNeighbour { index, at, to: data.at(to), brush: data.kind(index) })
        };
        let neighbours = near.iter().filter_map(neighbour).collect();
        Edge { on, index: item, ends: ends.map(|point| data.at(point)), change, neighbours, channels: &data.edges.channels }
    }

    fn key(edge: ElementId) -> MadeKey {
        let (ElementId::Index(edge) | ElementId::Lasting(edge)) = edge;
        MadeKey::Edge { edge }
    }

    fn item(key: &MadeKey) -> Option<ElementId> {
        match key {
            MadeKey::Edge { edge } => Some(ElementId::Index(*edge)),
            _ => None,
        }
    }
}

type ElementFn<E> = Arc<dyn for<'a> Fn(&toml::Table, &<E as Element>::Seen<'a>) -> Result<Output, String> + Send + Sync>;

/// The game's point or edge brush types, by name: each one's reach, and what
/// it does.
#[derive(Clone)]
pub struct ElementTypes<E: Element>(BTreeMap<Arc<str>, (u32, ElementFn<E>)>);

impl<E: Element> Default for ElementTypes<E> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<E: Element> Debug for ElementTypes<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl<E: Element> ElementTypes<E> {
    /// A type named `name`: its properties read as `P` (missing ones its
    /// default's), run when its item changes or one within `reach` of it (0:
    /// only its own).
    pub fn add<P: serde::de::DeserializeOwned + Default + 'static>(
        &mut self,
        name: &str,
        reach: u32,
        run: impl for<'a> Fn(&P, &E::Seen<'a>) -> Output + Send + Sync + 'static,
    ) {
        let read = move |properties: &toml::Table, seen: &E::Seen<'_>| {
            let p = if properties.is_empty() {
                P::default()
            } else {
                P::deserialize(toml::Value::Table(properties.clone())).map_err(|e| e.to_string())?
            };
            Ok(run(&p, seen))
        };
        self.0.insert(name.into(), (reach, Arc::new(read)));
    }
}

/// An entity's set, and the mesh data it's over (a CSG object made this
/// step has none in the world yet).
/// Whether brushes on points or edges in `world` are still to make more, over the next steps.
pub fn is_making(world: &World) -> bool {
    fn later<E: Element>(world: &World) -> bool {
        world.storage::<Heard<Elements<E>>>().is_some_and(|heard| heard.iter().any(|(_, Heard(data))| data.later.is_some()))
    }
    later::<AtPoints>(world) || later::<OnEdges>(world)
}

type HeardQuery<E> = Query<EvenDisabled<(Heard<Elements<E>>,)>>;
type SetQuery<E> = Query<
    EvenDisabled<(ElementBrushes<E>, Option<Points>, Option<EdgeTopology>, Option<FaceTopology>, Option<Terrain>, Option<TextureCollection>)>,
>;

/// Keeps every entity's points or edges with a brush set, and says which
/// changed and which brushes that triggers: as a grid's
/// [`DataKeeper`](super::DataKeeper), but of a CSG object's mesh made this
/// very step, which isn't in the world yet. Those beside a [`Terrain`] are on
/// it: one whose heights haven't loaded waits for them, and they change with it.
#[derive(Ports)]
pub struct ElementKeeper<E: Element> {
    #[input]
    pub sets_changed: In<Changed<ElementBrushes<E>>>,
    #[input]
    pub points_changed: In<Changed<Points>>,
    #[input]
    pub edges_changed: In<Changed<EdgeTopology>>,
    #[input]
    pub terrain_changed: In<Changed<Terrain>>,
    #[input]
    pub textures_changed: In<Changed<TextureCollection>>,
    #[input]
    pub overrides_changed: In<Changed<BrushOverride>>,
    #[input]
    pub overrides: In<OverrideQuery>,
    #[input(requests = COMPOSITES_MADE)]
    pub composed: In<CompositesMade>,
    #[input]
    pub sets: In<SetQuery<E>>,
    #[input]
    pub made: In<Query<EvenDisabled<(BrushMade,)>>>,
    #[input]
    pub heard: In<HeardQuery<E>>,
    /// What prefabs at them are made of.
    #[input]
    pub scenes: In<Assets<PrefabBackend>>,
    /// The nearest to it are made first.
    #[input]
    pub cameras: In<CameraQuery>,
    #[output(provides = E::CHANGES)]
    pub changes: Out<DataChanges<Elements<E>>>,
    #[output(name = "heard", initial = Store::derived())]
    pub write_heard: Out<Store<Heard<Elements<E>>>>,
    #[state]
    keeping: Keeping<Elements<E>>,
    /// On ground that hasn't loaded, or many of prefabs that haven't.
    #[state]
    waiting: BTreeSet<Entity>,
    /// The last step was one stepped again.
    #[state]
    was_again: bool,
    #[state]
    overridden: Overridden,
}

impl<E: Element> ElementKeeper<E> {
    /// Knowing each brush type's reach.
    pub fn new(types: &ElementTypes<E>) -> Self {
        let reaches = types.0.iter().map(|(name, (reach, _))| (name.clone(), *reach)).collect();
        Self {
            sets_changed: In::default(),
            points_changed: In::default(),
            edges_changed: In::default(),
            terrain_changed: In::default(),
            textures_changed: In::default(),
            overrides_changed: In::default(),
            overrides: In::default(),
            composed: In::default(),
            sets: In::default(),
            made: In::default(),
            heard: In::default(),
            scenes: In::default(),
            cameras: In::default(),
            changes: Out::default(),
            write_heard: Out::default(),
            keeping: Keeping::new(reaches, 0),
            waiting: BTreeSet::new(),
            was_again: false,
            overridden: Overridden::default(),
        }
    }
}

#[okami_block::block]
impl<E: Element> Block for ElementKeeper<E> {
    fn process(&mut self, io: &Io) {
        let composed = io.read(self.composed);
        let (sets, points, edges) = (io.read(self.sets_changed), io.read(self.points_changed), io.read(self.edges_changed));
        let mut sources: BTreeSet<Entity> = composed.0.keys().copied().collect();
        for changed in [sets.set(), sets.removed(), points.set(), points.removed(), edges.set(), edges.removed()] {
            sources.extend(changed);
        }
        sources.append(&mut self.waiting);
        // (Most terrains have no points on them.)
        let (terrains, textures) = (io.read(self.terrain_changed), io.read(self.textures_changed));
        if [terrains.set(), terrains.removed(), textures.set(), textures.removed()].iter().any(|changed| !changed.is_empty()) {
            let sets = io.read(self.sets);
            let changed = [terrains.set(), terrains.removed(), textures.set(), textures.removed()].into_iter().flatten();
            sources.extend(changed.copied().filter(|&entity| sets.view().get(entity).is_some()));
        }
        let mut out = DataChanges::default();
        let (sets, heard) = (io.read(self.sets), io.read(self.heard));
        let (sets, heard) = (sets.view(), heard.view());
        let put_off: Vec<Entity> = heard.iter().filter(|(source, (Heard(data),))| data.later.is_some() && self.keeping.knows(*source) && !sources.contains(source)).map(|(source, _)| source).collect();
        let scenes = io.read(self.scenes);
        let scenes = scenes.view();
        // (A client steps several times a tick, from the host's state to ahead of it. Only the first of those
        // steps makes any: the next tick goes back to after it, so what it made stays made.)
        let again = heard.world().is_some_and(World::is_again);
        let went_on = std::mem::replace(&mut self.was_again, again);
        let mut left = if went_on { 0 } else { MOST_A_STEP.max(heard.world().map_or(0, World::len) / PART_A_STEP) };
        for &source in &put_off {
            if left == 0 {
                break;
            }
            let Some((Heard(before),)) = heard.get(source) else { continue };
            let mut now = before.clone();
            now.go_on(&scenes, &mut left);
            self.keeping.hear(source, &now, Some(before), true, &mut out);
            io.write(self.write_heard).set(source, Heard(now));
        }
        if !sources.is_empty() {
            // (Asking goes through all that's made.)
            let adopted = match sources.iter().all(|&source| self.keeping.knows(source)) {
                true => HashSet::new(),
                false => adopted::<Elements<E>>(&io.read(self.made)),
            };
            for &source in &sources {
                let adopted = adopted.contains(&source);
                let of = sets.get(source);
                // What its points are on. (A terrain with no heights at all is none.)
                let ground = of.and_then(|(_, _, _, _, terrain, textures)| {
                    let (terrain, textures) = (terrain?, textures?);
                    textures.height().is_some_and(|height| !height.file.is_failed()).then(|| Ground::new(terrain, textures))
                });
                if let Some(None) = ground {
                    self.waiting.insert(source);
                    continue;
                }
                let data = of.and_then(|(set, points, edges, faces, ..)| match composed.0.get(&source) {
                    Some(Some(composite)) => composite.mesh.as_ref().map(|mesh| ElementData::new(set, mesh.points.clone(), mesh.edges.clone())),
                    // (What an object no more had made goes from the world this step.)
                    Some(None) if is_composed(faces) => None,
                    _ => Some(ElementData::new(set, points?.clone(), edges.cloned().unwrap_or_default()).on(ground.flatten())),
                });
                let Some(mut now) = data else {
                    self.keeping.gone(source, adopted, &mut out);
                    if heard.get(source).is_some() {
                        io.write(self.write_heard).remove(source);
                    }
                    continue;
                };
                let many = E::channels(&now).items() > FEW;
                if many && now.is_loading(&scenes) {
                    self.waiting.insert(source);
                    continue;
                }
                let before = heard.get(source).map(|(Heard(before),)| before).filter(|_| adopted || self.keeping.knows(source));
                let mut heard = DataChanges::default();
                self.keeping.hear(source, &now, before, adopted, &mut heard);
                let created = |t: &Trigger<Elements<E>>| (t.cause == Cause::Created).then(|| now.index(t.item)).flatten();
                let new: Vec<u32> = heard.triggers.iter().filter_map(created).collect();
                if new.len() > FEW {
                    // (Those changed from another brush aren't new: what that made goes now.)
                    let new = new.into_iter().filter(|&item| before.is_none_or(|before| before.index(now.id(item)).is_none_or(|was| before.number(was) == 0))).collect();
                    let eyes = sets.world().map(|world| eyes(world, source, &io.read(self.cameras))).unwrap_or_default();
                    now.put_off(new, &eyes, &scenes, &mut left);
                    heard = DataChanges::default();
                    self.keeping.hear(source, &now, before, adopted, &mut heard);
                }
                out.deltas.append(&mut heard.deltas);
                out.triggers.append(&mut heard.triggers);
                io.write(self.write_heard).set(source, Heard(now));
            }
        }
        for (source, key) in self.overridden.changed(&io.read(self.overrides_changed), &io.read(self.overrides)) {
            self.keeping.overridden(source, &key, &mut out);
        }
        self.keeping.finish(&mut out, !(sources.is_empty() && put_off.is_empty()));
        *io.write(self.changes) = out;
    }
}

/// Where what's made on `source` is first needed, in its space: round the camera; in a scene for several
/// players, round each of those, also if nobody plays it yet: every program has the same order then, and the
/// host, who says what's run into, has what's round the others as soon as they do. (Not asked of who's
/// playing: a host may not know yet that it is one when its scene loads.)
fn eyes(world: &World, source: Entity, cameras: &CameraQuery) -> Vec<Vec3> {
    let scene = world.scene_of(source);
    let players = world.storage::<PlayedBy>().into_iter().flat_map(|players| players.iter()).map(|(player, _)| player);
    let mut eyes: Vec<Entity> = players.filter(|&player| world.scene_of(player) == scene).collect();
    if eyes.len() < 2 {
        eyes.clear();
        eyes.extend(looked_through_entity(cameras).map(|(camera, _)| camera));
    }
    let to_source = placed(world, source).inverse();
    eyes.into_iter().map(|eye| to_source.transform_point3(placed(world, eye).w_axis.truncate())).collect()
}

/// Where `entity` is, by its `Transform` and those above it: as its scene loads it has no `WorldTransform` yet.
fn placed(world: &World, entity: Entity) -> Mat4 {
    let above = std::iter::successors(Some(entity), |&e| world.get::<Parent>(e).map(|parent| parent.get()));
    above.filter_map(|e| world.get::<Transform>(e)).fold(Mat4::IDENTITY, |below, transform| transform.to_matrix() * below)
}

/// Runs the set brushes on points or edges: the game's types.
#[derive(Ports)]
pub struct ElementRunner<E: Element> {
    #[input(requests = E::CHANGES)]
    pub changes: In<DataChanges<Elements<E>>>,
    /// CSG objects whose brushes' entities are made hidden ([`HIDE_BRUSH_MADE`]).
    #[input(requests = HIDE_BRUSH_MADE)]
    pub hide: In<Vec<Entity>>,
    #[output]
    pub made: Out<BrushOutputs>,
    #[state]
    types: ElementTypes<E>,
    /// Those whose brush failed, said once (entity, type or number).
    #[state]
    warned: HashSet<(Entity, String)>,
}

impl<E: Element> ElementRunner<E> {
    /// With the game's brush types.
    pub fn new(types: ElementTypes<E>) -> Self {
        Self { changes: In::default(), hide: In::default(), made: Out::default(), types, warned: HashSet::new() }
    }

    /// What `item`'s brush answers; nothing, said once, if it fails.
    fn run(&mut self, on: Entity, data: &ElementData<E>, item: u32, change: ElementChange) -> Output {
        let Some(brush) = data.brushes.brush(data.number(item)) else { return Output::Keep };
        let prefab = data.prefabs.get(&data.number(item));
        let result = E::built_in(brush, prefab, &E::seen(on, data, item, change, &[])).unwrap_or_else(|| match self.types.0.get(&brush.kind) {
            Some((reach, run)) => {
                let near = if *reach == 0 { &[] } else { data.neighbours(item) };
                run(&brush.properties, &E::seen(on, data, item, change, near))
            }
            None => Err(format!("no {} brush type of that name (the game's: {:?})", E::NAME, self.types)),
        });
        result.unwrap_or_else(|err| {
            self.warn(on, item, &brush.kind, &format!("`{}`: {err}", brush.kind));
            Output::Replace(Vec::new())
        })
    }

    fn warn(&mut self, on: Entity, item: u32, about: &str, what: &str) {
        if self.warned.insert((on, about.to_owned())) {
            log::warn!("brushes: {on:?}, {} {item}: {what}; it makes nothing", E::NAME);
        }
    }
}

#[okami_block::block]
impl<E: Element> Block for ElementRunner<E> {
    fn process(&mut self, io: &Io) {
        let changes = io.read(self.changes);
        for (on, delta) in &changes.deltas {
            let Some(data) = changes.now.get(on) else { continue };
            let changed = match delta {
                super::DataDelta::Items(items) => items.iter().map(|c| (c.item, c.now)).filter(|&(_, number)| number != 0).collect::<Vec<_>>(),
                _ => Elements::<E>::numbered(data),
            };
            for (item, number) in changed.into_iter().filter(|&(_, number)| data.brushes.brush(number).is_none()) {
                let item = data.index(item).unwrap_or_default();
                self.warn(*on, item, &number.to_string(), &format!("its palette has no brush {number}"));
            }
        }
        // Each once, for the first of these that holds. (What's removed, the
        // spawner takes away.)
        let mut runs: BTreeMap<(Entity, ElementId), ElementChange> = BTreeMap::new();
        for trigger in &changes.triggers {
            let change = match trigger.cause {
                Cause::Removed { .. } => continue,
                Cause::Created => ElementChange::Created,
                Cause::Changed => ElementChange::Changed,
                Cause::Touched(_) => ElementChange::Touched,
            };
            let run = runs.entry((trigger.source, trigger.item)).or_insert(change);
            *run = change.min(*run);
        }
        if runs.is_empty() {
            return;
        }
        let hide = io.read(self.hide);
        let mut made = io.write(self.made);
        for ((on, item), change) in runs {
            let Some(data) = changes.now.get(&on) else { continue };
            let Some(index) = data.index(item) else { continue };
            let mut entities = match self.run(on, data, index, change) {
                Output::Keep => continue,
                Output::Move(to) => {
                    made.push_move(Moved { grid: on, key: E::key(item), to });
                    continue;
                }
                Output::Replace(entities) => entities,
            };
            if hide.contains(&on) {
                entities = entities.into_iter().map(|entity: MadeEntity| entity.with(Hidden {})).collect();
            }
            made.push(Made { grid: on, key: E::key(item), entities });
        }
    }
}

/// The blocks of point and edge brushes (see the [module docs](self)): a
/// composite in a Parallel phase with an ECS (the sim's, the play's, the
/// editor's).
#[derive(Default)]
pub struct MeshBrushBlocks {
    points: ElementTypes<AtPoints>,
    edges: ElementTypes<OnEdges>,
}

impl MeshBrushBlocks {
    /// With the game's point and edge brush types.
    pub fn new(points: ElementTypes<AtPoints>, edges: ElementTypes<OnEdges>) -> Self {
        Self { points, edges }
    }
}

impl Ports for MeshBrushBlocks {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "Point and edge brushes: says which points and edges of mesh data changed, and runs \
         their brushes. (The brush spawner makes what they describe.)"
    }
}

#[okami_block::block]
impl Block for MeshBrushBlocks {
    /// What they make is seen in the scene editor too.
    fn in_editor(&self) -> bool {
        true
    }

    fn register(&mut self, r: &mut Registrar) {
        r.child("point keeper", ElementKeeper::new(&self.points));
        r.child("point brushes", ElementRunner::new(self.points.clone()));
        r.child("edge keeper", ElementKeeper::new(&self.edges));
        r.child("edge brushes", ElementRunner::new(self.edges.clone()));
    }
}
