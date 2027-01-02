//! What brushes run on (docs/design/data-and-brushes.md §3): [`Data`], of
//! items (a grid's cells) with a brush number each; [`DataDelta`], what
//! changed in it; and [`DataKeeper`], one for every kind of data, which
//! says what changed and which items' brushes that triggers.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    fmt::Debug,
    hash::Hash,
    sync::Arc,
};

use okami_block::{Block, In, Io, Out, Ports, Tag};
use glam::IVec3;
use okami_ecs::{Changed, Component, Entity, Parent, EvenDisabled, Query, Store};

use okami_geometry::Channels;

use super::{BRUSH, BrushMade, BrushOverride, BrushSet, BrushSets, Dim, Grid, MadeKey, Painted};

/// The furthest a brush looks, whatever its type's reach says.
const MAX_REACH: u32 = 8;

/// A kind of data brushes run on. Implemented by a marker ([`Voxels`](super::Voxels),
/// [`Pixels`](super::Pixels), a CSG object's [`Faces`](crate::csg::Faces));
/// an entity's data is its [`View`](Self::View).
pub trait Data: Copy + Debug + Send + Sync + 'static {
    /// It and the brushes on it, cheap to clone (its arrays shared).
    type View: Clone + Send + Sync + 'static;
    /// What names one of its items: a grid's cell, a face.
    type Item: Copy + Eq + Hash + Debug + Send + Sync + 'static;
    /// What a brush of its set has besides its type.
    type Properties: PartialEq;
    /// The keeper's output.
    const CHANGES: Tag<DataChanges<Self>>;

    /// Its brush set.
    fn brushes(view: &Self::View) -> &BrushSet<Self::Properties>;
    /// `item`'s number (0: no brush).
    fn number(view: &Self::View, item: Self::Item) -> u32;
    /// Every item with a number, in a fixed order.
    fn numbered(view: &Self::View) -> Vec<(Self::Item, u32)>;
    /// The items that differ (their brush, compared by value, or a value in a
    /// channel), in a fixed order.
    /// One that must be made anew though its number didn't change (a grid's
    /// cells are of another size) goes and comes back: two changes, to 0 and
    /// from 0.
    fn diff(before: &Self::View, now: &Self::View) -> Vec<ItemChange<Self::Item>>;
    /// Every item within `reach` of `item`, but itself, and how far.
    /// None if it isn't in `view`.
    fn near(view: &Self::View, item: Self::Item, reach: u32, visit: &mut dyn FnMut(Self::Item, u32));
    /// The key of what `item`'s brush makes.
    fn key(item: Self::Item) -> MadeKey;
    /// The item whose brush makes what has `key`, if one of this data's does.
    fn item(key: &MadeKey) -> Option<Self::Item>;
    /// Whether what has `key` was made by a brush on this kind of data (a
    /// set brush or a global one).
    fn made(key: &MadeKey) -> bool;
}

/// An item changed: its number (`was` and `now` differ), its brush, or a
/// value it has in another channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemChange<I> {
    pub item: I,
    pub was: u32,
    pub now: u32,
}

/// What changed in an entity's data this step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataDelta<I> {
    /// All of it: its brushes haven't heard of it before.
    All,
    /// These items (one twice: twice), in order.
    Items(Vec<ItemChange<I>>),
    /// It's gone (its component removed, or despawned): all they made goes.
    Gone,
}

/// An item's brush to run, and why.
#[derive(Debug, Clone)]
pub struct Trigger<D: Data> {
    /// The entity whose data it is.
    pub source: Entity,
    pub item: D::Item,
    /// The brush's type.
    pub kind: Arc<str>,
    pub cause: Cause<D::Item>,
}

/// Why a brush runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause<I> {
    /// Its item was given its number, or an override of what its brush made
    /// came or went ([`BrushOverride`]).
    Created,
    /// Its item was given another (`by`; 0: none), or its number means
    /// another brush now: it's going.
    Removed { by: u32 },
    /// Its item has the brush it had, and another value in a channel.
    Changed,
    /// An item within its type's reach changed.
    Touched(ItemChange<I>),
}

/// [`DataKeeper`]'s output: what changed this step, the set brushes that
/// triggers, and the data as it is now. (Global brushes read the deltas:
/// any change is theirs.)
#[derive(Debug)]
pub struct DataChanges<D: Data> {
    /// By entity, in order.
    pub deltas: Vec<(Entity, DataDelta<D::Item>)>,
    /// In the order the items changed.
    pub triggers: Vec<Trigger<D>>,
    /// Chunks to build again now, whatever their generator's policy: an
    /// override of what it made there came or went (grid, generator, chunk).
    pub again: Vec<(Entity, Arc<str>, IVec3)>,
    /// The data of every entity the keeper keeps.
    pub now: Arc<HashMap<Entity, D::View>>,
}

impl<D: Data> Default for DataChanges<D> {
    fn default() -> Self {
        Self { deltas: Vec::new(), triggers: Vec::new(), again: Vec::new(), now: Arc::default() }
    }
}

impl<D: Data> DataChanges<D> {
    /// The entities whose data is gone.
    pub fn gone(&self) -> impl Iterator<Item = Entity> + '_ {
        self.deltas.iter().filter(|(_, delta)| *delta == DataDelta::Gone).map(|(source, _)| *source)
    }
}

/// On the entity with the data: the data as its brushes last heard of it, so
/// what they've made is of. In the world, not the keeper's own, so it's always
/// of the same moment as what they made: a world gone back to
/// ([`okami_ecs::Snapshot`]) has both, and nothing is made again.
pub struct Heard<D: Data>(pub D::View);

impl<D: Data> Clone for Heard<D> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<D: Data> Component for Heard<D> {}

/// What every keeper does, wherever it has the data from: compares each
/// entity's with what its brushes last [`Heard`], and says what changed and
/// which brushes that triggers.
#[derive(Debug)]
pub struct Keeping<D: Data> {
    /// Each brush type's reach (none: `others`).
    reach: HashMap<Arc<str>, u32>,
    /// The reach of kinds no brush type has (content brushes').
    others: u32,
    /// Every entity's data, as it is: a copy, to hand out.
    kept: HashMap<Entity, D::View>,
    /// `kept` as last output (shared, not copied, while nothing changes).
    snapshot: Arc<HashMap<Entity, D::View>>,
}

impl<D: Data> Keeping<D> {
    /// Knowing each brush type's reach; other kinds have `others`.
    pub fn new(reach: HashMap<Arc<str>, u32>, others: u32) -> Self {
        Self { reach, others, kept: HashMap::new(), snapshot: Arc::default() }
    }

    /// Whether it has heard of `source`'s data.
    pub fn knows(&self, source: Entity) -> bool {
        self.kept.contains_key(&source)
    }

    /// `source`'s data is `now`; its brushes last heard of it as `heard`.
    /// `adopted`: what they made is there already.
    pub fn hear(&mut self, source: Entity, now: &D::View, heard: Option<&D::View>, adopted: bool, out: &mut DataChanges<D>) {
        // New to this keeper with nothing made: another's brushes may have
        // heard of it and still be waiting for their brush set (the
        // editor's, as Play begins), so all is made here.
        let known = self.kept.insert(source, now.clone()).is_some() || adopted;
        match heard.filter(|_| known) {
            Some(before) => {
                let changes = D::diff(before, now);
                self.trigger(source, Some(before), now, &changes, &mut out.triggers);
                if !changes.is_empty() {
                    out.deltas.push((source, DataDelta::Items(changes)));
                }
            }
            None if adopted => {}
            None => {
                let all: Vec<_> = D::numbered(now).into_iter().map(|(item, now)| ItemChange { item, was: 0, now }).collect();
                self.trigger(source, None, now, &all, &mut out.triggers);
                out.deltas.push((source, DataDelta::All));
            }
        }
    }

    /// `source` has no such data (any more). `adopted`: as [`hear`](Self::hear)'s.
    pub fn gone(&mut self, source: Entity, adopted: bool, out: &mut DataChanges<D>) {
        if self.kept.remove(&source).is_some() || adopted {
            out.deltas.push((source, DataDelta::Gone));
        }
    }

    /// The override of what has `key` on `source` came or went: what made it
    /// makes it again (a trigger, or `again`), if it isn't to already.
    pub fn overridden(&self, source: Entity, key: &MadeKey, out: &mut DataChanges<D>) {
        let Some(now) = self.kept.get(&source) else { return };
        let delta = out.deltas.iter().find(|(of, _)| *of == source).map(|(_, delta)| delta);
        if delta == Some(&DataDelta::All) || !D::made(key) {
            return;
        }
        if let Some((generator, chunk)) = key.chunk() {
            out.again.push((source, generator.clone(), chunk));
        } else if let Some(item) = D::item(key)
            && !matches!(delta, Some(DataDelta::Items(changes)) if changes.iter().any(|c| c.item == item))
            && let Some(kind) = D::brushes(now).kind(D::number(now, item))
        {
            out.triggers.push(Trigger { source, item, kind: kind.clone(), cause: Cause::Created });
        }
    }

    /// `out` finished: in order, with every entity's data as it is now.
    /// `heard`: whether any was heard of (or gone) since the last.
    pub fn finish(&mut self, out: &mut DataChanges<D>, heard: bool) {
        if heard {
            out.deltas.sort_by_key(|(source, _)| *source);
            self.snapshot = Arc::new(self.kept.clone());
        }
        out.now = self.snapshot.clone();
    }

    /// The set brushes `changes` triggers (docs/design/data-and-brushes.md
    /// §3): the changed items', and those of items within their own type's
    /// reach of one. `before`: the data `was` is of (none: nothing was).
    fn trigger(
        &self,
        source: Entity,
        before: Option<&D::View>,
        now: &D::View,
        changes: &[ItemChange<D::Item>],
        out: &mut Vec<Trigger<D>>,
    ) {
        let changed: HashSet<D::Item> = changes.iter().map(|c| c.item).collect();
        let brushes = D::brushes(now);
        let reach = |kind: &Arc<str>| self.reach.get(kind).copied().unwrap_or(self.others);
        let furthest = brushes.iter().map(|(_, kind)| reach(kind)).max().unwrap_or(0).min(MAX_REACH);
        for &change in changes {
            let ItemChange { item, was, now: number } = change;
            // What it was, by the set it was numbered with.
            let (old, new) = (before.and_then(|b| D::brushes(b).brush(was)), brushes.brush(number));
            if let Some(brush) = new.filter(|_| old == new) {
                out.push(Trigger { source, item, kind: brush.kind.clone(), cause: Cause::Changed });
            } else {
                if let Some(brush) = old {
                    out.push(Trigger { source, item, kind: brush.kind.clone(), cause: Cause::Removed { by: number } });
                }
                if let Some(brush) = new {
                    out.push(Trigger { source, item, kind: brush.kind.clone(), cause: Cause::Created });
                }
            }
            if furthest == 0 {
                continue;
            }
            let any = Cell::new(false);
            let mut touch = |near: D::Item, distance: u32| {
                any.set(true);
                if changed.contains(&near) {
                    return;
                }
                let Some(kind) = brushes.kind(D::number(now, near)) else { return };
                if distance <= reach(kind) {
                    out.push(Trigger { source, item: near, kind: kind.clone(), cause: Cause::Touched(change) });
                }
            };
            D::near(now, item, furthest, &mut touch);
            if !any.get() && let Some(before) = before {
                // Gone: its neighbours are those it had.
                D::near(before, item, furthest, &mut touch);
            }
        }
    }
}

/// Every item within `reach` steps of `item`, but itself, each once, nearest first:
/// `beside` gives those a step away.
pub(crate) fn walk<'a, I: Copy + Eq + Hash + 'a>(item: I, reach: u32, beside: impl Fn(I) -> &'a [I], visit: &mut dyn FnMut(I, u32)) {
    let mut seen = HashSet::from([item]);
    let mut edge = vec![item];
    for distance in 1..=reach {
        let mut next = Vec::new();
        for &near in edge.iter().flat_map(|&at| beside(at)) {
            if seen.insert(near) {
                visit(near, distance);
                next.push(near);
            }
        }
        edge = next;
    }
}

/// `item`'s values in `channels`, but its brush's number (none: they've no other).
pub(crate) fn channel_values(channels: &Channels, item: u32) -> Option<Channels> {
    if channels.iter().all(|(name, _)| &**name == BRUSH) {
        return None;
    }
    let mut row = Channels::gathered(&[channels], &[(0, item)]);
    row.remove(BRUSH);
    Some(row)
}

/// What each [`BrushOverride`] is of, as its keeper last saw (one gone can't be asked).
#[derive(Debug, Default)]
pub(crate) struct Overridden(HashMap<Entity, (Entity, MadeKey)>);

impl Overridden {
    /// What the overrides that came or went this step are of, each once.
    pub fn changed(&mut self, changed: &Changed<BrushOverride>, overrides: &OverrideQuery) -> Vec<(Entity, MadeKey)> {
        let mut of = Vec::new();
        of.extend(changed.removed().iter().filter_map(|e| self.0.remove(e)));
        let overrides = overrides.view();
        for &entity in changed.set() {
            let Some((o, parent, made)) = overrides.get(entity) else { continue };
            let now = (parent.get(), o.key.clone());
            let was = self.0.insert(entity, now.clone());
            if made.is_some_and(|m| m.grid == now.0 && m.key == now.1 && m.name == o.name) {
                continue; // it's what the brush made: Play's, a world gone back to
            }
            of.extend(was.filter(|was| *was != now));
            of.push(now);
        }
        let mut seen = HashSet::new();
        of.retain(|key| seen.insert(key.clone()));
        of
    }
}

/// The entities something on data `D` made is under: those adopted, if
/// their keeper hasn't seen them.
pub fn adopted<D: Data>(made: &Query<EvenDisabled<(BrushMade,)>>) -> HashSet<Entity> {
    made.view().iter().filter(|(_, (m,))| D::made(&m.key)).map(|(_, (m,))| m.grid).collect()
}

// (What a disabled grid makes is seen too.)
type GridQuery<D> = Query<EvenDisabled<(Grid<D>, Option<BrushSets>)>>;
pub(crate) type OverrideQuery = Query<EvenDisabled<(BrushOverride, Parent, Option<BrushMade>)>>;

/// Keeps every grid with its [`BrushSets`], and says what changed in either and which brushes that
/// triggers: see the [module docs](super). Data it hasn't seen whose made
/// entities are there already (`BrushMade`: the editor made them before
/// Play, or a dump) is taken as it is, not made again. For data that's in the
/// world; what's worked out in the step it's used in has a keeper of its own
/// ([`FaceKeeper`](crate::csg::FaceKeeper)) over the same [`Keeping`].
///
/// A [`BrushOverride`] that comes, or goes, has its item's brush (or its
/// chunk) make again: `Created`, as the item's own; into the override, or
/// without it. (Not one that's what its brush made already.)
#[derive(Ports)]
pub struct DataKeeper<D: Dim> {
    #[input]
    pub changed: In<Changed<Grid<D>>>,
    #[input]
    pub sets_changed: In<Changed<BrushSets>>,
    #[input]
    pub data: In<GridQuery<D>>,
    #[input]
    pub made: In<Query<EvenDisabled<(BrushMade,)>>>,
    #[input]
    pub heard: In<Query<EvenDisabled<(Heard<D>,)>>>,
    #[input]
    pub overrides_changed: In<Changed<BrushOverride>>,
    #[input]
    pub overrides: In<OverrideQuery>,
    #[output(provides = <D as Data>::CHANGES)]
    pub changes: Out<DataChanges<D>>,
    /// Those whose brushes heard something this step.
    #[output(name = "heard", initial = Store::derived())]
    pub write_heard: Out<Store<Heard<D>>>,
    #[state]
    keeping: Keeping<D>,
    #[state]
    overridden: Overridden,
}

impl<D: Dim> DataKeeper<D> {
    /// Knowing each brush type's reach.
    pub fn new(reach: HashMap<Arc<str>, u32>) -> Self {
        Self {
            changed: In::default(),
            sets_changed: In::default(),
            data: In::default(),
            made: In::default(),
            heard: In::default(),
            overrides_changed: In::default(),
            overrides: In::default(),
            changes: Out::default(),
            write_heard: Out::default(),
            keeping: Keeping::new(reach, 0),
            overridden: Overridden::default(),
        }
    }

    /// Kinds no brush type has (content brushes') reach `others` items.
    pub fn with_others(mut self, others: u32) -> Self {
        self.keeping.others = others;
        self
    }
}

#[okami_block::block]
impl<D: Dim> Block for DataKeeper<D> {
    fn process(&mut self, io: &Io) {
        let (changed, sets) = (io.read(self.changed), io.read(self.sets_changed));
        let (data, heard) = (io.read(self.data), io.read(self.heard));
        let (data, heard) = (data.view(), heard.view());
        let mut out = DataChanges::<D>::default();
        // Those whose brushes changed and not their cells, after the rest.
        // (Most entities with brushes have no grid of this kind.)
        let cells: HashSet<Entity> = changed.set().iter().copied().collect();
        let brushes = sets.set().iter().chain(sets.removed()).filter(|e| !cells.contains(e) && data.get(**e).is_some());
        let set: Vec<Entity> = changed.set().iter().chain(brushes).copied().collect();
        let any = !(set.is_empty() && changed.removed().is_empty());
        if any {
            let adopted = adopted::<D>(&io.read(self.made));
            for &source in changed.removed() {
                self.keeping.gone(source, adopted.contains(&source), &mut out);
            }
            let mut store = io.write(self.write_heard);
            for source in set {
                let Some((grid, brushes)) = data.get(source) else { continue };
                let now = Painted::new(grid, brushes);
                let before = heard.get(source).map(|(Heard(before),)| before);
                self.keeping.hear(source, &now, before, adopted.contains(&source), &mut out);
                store.set(source, Heard(now));
            }
        }
        for (source, key) in self.overridden.changed(&io.read(self.overrides_changed), &io.read(self.overrides)) {
            self.keeping.overridden(source, &key, &mut out);
        }
        self.keeping.finish(&mut out, any);
        *io.write(self.changes) = out;
    }
}
