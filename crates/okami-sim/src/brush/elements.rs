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
//! Points and edges are known by their numbers, so when a mesh is given more
//! or fewer, those after may be others, whose brushes run again.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt::Debug,
    marker::PhantomData,
    sync::{Arc, OnceLock},
};

use glam::Vec3;
use okami_block::{Block, In, Io, Out, Ports, Registrar, Tag};
use okami_ecs::{Changed, Component, Entity, Hidden, EvenDisabled, Query, Store};
use okami_geometry::{ChannelValue, Channels, EdgeTopology, FaceTopology, Points};
use serde::{Deserialize, Serialize};

use crate::csg::{COMPOSITES_MADE, CompositesMade, FaceChange, HIDE_BRUSH_MADE, is_composed};

use super::{
    BRUSH, BrushMade, BrushOutputs, BrushSet, Cause, Data, DataChanges, Heard, ItemChange, Keeping, Made, MadeEntity, MadeKey, Output, Palette,
    adopted,
    data::{channel_values, walk},
};

/// Why a point's or an edge's brush runs.
pub type ElementChange = FaceChange;

/// A brush of a [`PointBrushes`] or an [`EdgeBrushes`]: its `type`, one of
/// the game's, its other fields the type's properties.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "toml::Table", into = "toml::Table")]
pub struct ElementBrush {
    pub kind: String,
    pub properties: toml::Table,
}

impl TryFrom<toml::Table> for ElementBrush {
    type Error = String;

    fn try_from(mut properties: toml::Table) -> Result<Self, String> {
        match properties.remove("type") {
            Some(toml::Value::String(kind)) => Ok(Self { kind, properties }),
            Some(other) => Err(format!("a brush's `type` is a name, not {other}")),
            None => Err("a brush needs a `type` (one of the game's)".into()),
        }
    }
}

impl From<ElementBrush> for toml::Table {
    fn from(ElementBrush { kind, mut properties }: ElementBrush) -> Self {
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
    /// Whether it's where it was, with the same beside it.
    fn same(before: &ElementData<Self>, now: &ElementData<Self>, item: u32) -> bool;
    /// Those beside each, in order.
    fn adjacent(data: &ElementData<Self>) -> Vec<Vec<u32>>;
    /// `item` (one that [`exists`](Self::exists)), with those of `near` beside it.
    fn seen<'a>(on: Entity, data: &'a ElementData<Self>, item: u32, change: ElementChange, near: &[u32]) -> Self::Seen<'a>;
    fn key(item: u32) -> MadeKey;
    fn item(key: &MadeKey) -> Option<u32>;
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
    /// Worked out when first asked for.
    adjacent: Arc<OnceLock<Vec<Vec<u32>>>>,
    of: PhantomData<E>,
}

impl<E: Element> Component for ElementData<E> {}

impl<E: Element> ElementData<E> {
    /// `set` over `points` and `edges`.
    pub fn new(set: &ElementBrushes<E>, points: Points, edges: EdgeTopology) -> Self {
        let mut brushes = BrushSet::default();
        for (number, brush) in set.palette.iter() {
            brushes.set_with(number, &brush.kind, brush.properties.clone());
        }
        Self { points, edges, brushes: Arc::new(brushes), default: set.brush, adjacent: Arc::default(), of: PhantomData }
    }

    /// `item`'s number: its own, or the set's (0: no brush, or no such item).
    pub fn number(&self, item: u32) -> u32 {
        if !E::exists(self, item) {
            return 0;
        }
        let own = E::channels(self).get::<u32>(BRUSH).and_then(|numbers| numbers.get(item as usize)).copied();
        own.filter(|&number| number != 0).unwrap_or(self.default)
    }

    /// Those beside `item`: points joined to it by an edge, edges sharing an end with it.
    pub fn neighbours(&self, item: u32) -> &[u32] {
        self.adjacent.get_or_init(|| E::adjacent(self)).get(item as usize).map_or(&[], Vec::as_slice)
    }

    fn kind(&self, item: u32) -> Option<Arc<str>> {
        self.brushes.kind(self.number(item)).cloned()
    }

    fn at(&self, point: u32) -> Vec3 {
        self.points.positions.get(point as usize).copied().unwrap_or_default()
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

/// The points or edges of entities' mesh data, as [`Data`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Elements<E: Element>(PhantomData<E>);

impl<E: Element> Data for Elements<E> {
    type View = ElementData<E>;
    type Item = u32;
    type Properties = toml::Table;
    const CHANGES: Tag<DataChanges<Self>> = E::CHANGES;

    fn brushes(view: &ElementData<E>) -> &BrushSet<toml::Table> {
        &view.brushes
    }

    fn number(view: &ElementData<E>, item: u32) -> u32 {
        view.number(item)
    }

    fn numbered(view: &ElementData<E>) -> Vec<(u32, u32)> {
        let all = 0..E::channels(view).items() as u32;
        all.map(|item| (item, view.number(item))).filter(|&(_, number)| number != 0).collect()
    }

    fn diff(before: &ElementData<E>, now: &ElementData<E>) -> Vec<ItemChange<u32>> {
        let same_mesh = before.points == now.points && before.edges == now.edges;
        if same_mesh && before.default == now.default && before.brushes == now.brushes {
            return Vec::new();
        }
        let (old, new) = (E::channels(before), E::channels(now));
        let same = |item| same_mesh || E::same(before, now, item) && channel_values(old, item) == channel_values(new, item);
        (0..old.items().max(new.items()) as u32)
            .filter_map(|item| {
                let (was, is) = (before.number(item), now.number(item));
                let there = (E::exists(before, item), E::exists(now, item));
                let kept = there == (false, false)
                    || there == (true, true) && before.brushes.brush(was) == now.brushes.brush(is) && same(item);
                (!kept).then_some(ItemChange { item, was, now: is })
            })
            .collect()
    }

    fn near(view: &ElementData<E>, item: u32, reach: u32, visit: &mut dyn FnMut(u32, u32)) {
        walk(item, reach, |at| view.neighbours(at), visit);
    }

    fn key(item: u32) -> MadeKey {
        E::key(item)
    }

    fn item(key: &MadeKey) -> Option<u32> {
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
    /// Its number.
    pub index: u32,
    pub position: Vec3,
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

    fn same(before: &ElementData<Self>, now: &ElementData<Self>, item: u32) -> bool {
        before.at(item) == now.at(item) && (before.edges == now.edges || before.neighbours(item) == now.neighbours(item))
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
        Point { on, index: item, position: data.at(item), change, neighbours, channels: &data.points.channels }
    }

    fn key(point: u32) -> MadeKey {
        MadeKey::Point { point }
    }

    fn item(key: &MadeKey) -> Option<u32> {
        match key {
            MadeKey::Point { point } => Some(*point),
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
    fn same(before: &ElementData<Self>, now: &ElementData<Self>, item: u32) -> bool {
        let ends = |data: &ElementData<Self>| data.ends(item).map(|ends| ends.map(|point| data.at(point)));
        ends(before) == ends(now)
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

    fn key(edge: u32) -> MadeKey {
        MadeKey::Edge { edge }
    }

    fn item(key: &MadeKey) -> Option<u32> {
        match key {
            MadeKey::Edge { edge } => Some(*edge),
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
type HeardQuery<E> = Query<EvenDisabled<(Heard<Elements<E>>,)>>;
type SetQuery<E> = Query<EvenDisabled<(ElementBrushes<E>, Option<Points>, Option<EdgeTopology>, Option<FaceTopology>)>>;

/// Keeps every entity's points or edges with a brush set, and says which
/// changed and which brushes that triggers: as a grid's
/// [`DataKeeper`](super::DataKeeper), but of a CSG object's mesh made this
/// very step, which isn't in the world yet.
#[derive(Ports)]
pub struct ElementKeeper<E: Element> {
    #[input]
    pub sets_changed: In<Changed<ElementBrushes<E>>>,
    #[input]
    pub points_changed: In<Changed<Points>>,
    #[input]
    pub edges_changed: In<Changed<EdgeTopology>>,
    #[input(requests = COMPOSITES_MADE)]
    pub composed: In<CompositesMade>,
    #[input]
    pub sets: In<SetQuery<E>>,
    #[input]
    pub made: In<Query<EvenDisabled<(BrushMade,)>>>,
    #[input]
    pub heard: In<HeardQuery<E>>,
    #[output(provides = E::CHANGES)]
    pub changes: Out<DataChanges<Elements<E>>>,
    #[output(name = "heard", initial = Store::derived())]
    pub write_heard: Out<Store<Heard<Elements<E>>>>,
    #[state]
    keeping: Keeping<Elements<E>>,
}

impl<E: Element> ElementKeeper<E> {
    /// Knowing each brush type's reach.
    pub fn new(types: &ElementTypes<E>) -> Self {
        let reaches = types.0.iter().map(|(name, (reach, _))| (name.clone(), *reach)).collect();
        Self {
            sets_changed: In::default(),
            points_changed: In::default(),
            edges_changed: In::default(),
            composed: In::default(),
            sets: In::default(),
            made: In::default(),
            heard: In::default(),
            changes: Out::default(),
            write_heard: Out::default(),
            keeping: Keeping::new(reaches, 0),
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
        let mut out = DataChanges::default();
        if !sources.is_empty() {
            let (sets, heard) = (io.read(self.sets), io.read(self.heard));
            let (sets, heard) = (sets.view(), heard.view());
            let adopted = adopted::<Elements<E>>(&io.read(self.made));
            for &source in &sources {
                let adopted = adopted.contains(&source);
                let data = sets.get(source).and_then(|(set, points, edges, faces)| match composed.0.get(&source) {
                    Some(Some(composite)) => composite.mesh.as_ref().map(|mesh| ElementData::new(set, mesh.points.clone(), mesh.edges.clone())),
                    // (What an object no more had made goes from the world this step.)
                    Some(None) if is_composed(faces) => None,
                    _ => Some(ElementData::new(set, points?.clone(), edges.cloned().unwrap_or_default())),
                });
                let Some(now) = data else {
                    self.keeping.gone(source, adopted, &mut out);
                    continue;
                };
                self.keeping.hear(source, &now, heard.get(source).map(|(Heard(before),)| before), adopted, &mut out);
                io.write(self.write_heard).set(source, Heard(now));
            }
        }
        self.keeping.finish(&mut out, !sources.is_empty());
        *io.write(self.changes) = out;
    }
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
        let result = match self.types.0.get(&brush.kind) {
            Some((reach, run)) => {
                let near = if *reach == 0 { &[] } else { data.neighbours(item) };
                run(&brush.properties, &E::seen(on, data, item, change, near))
            }
            None => Err(format!("no {} brush type of that name (the game's: {:?})", E::NAME, self.types)),
        };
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
                super::DataDelta::Items(items) => items.iter().map(|c| (c.item, c.now)).filter(|&(_, number)| number != 0).collect(),
                _ => Elements::<E>::numbered(data),
            };
            for (item, number) in changed.into_iter().filter(|&(_, number)| data.brushes.brush(number).is_none()) {
                self.warn(*on, item, &number.to_string(), &format!("its palette has no brush {number}"));
            }
        }
        // Each once, for the first of these that holds. (What's removed, the
        // spawner takes away.)
        let mut runs: BTreeMap<(Entity, u32), ElementChange> = BTreeMap::new();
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
            let Output::Replace(mut entities) = self.run(on, data, item, change) else { continue };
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
