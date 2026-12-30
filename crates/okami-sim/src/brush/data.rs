//! What brushes run on (docs/design/data-and-brushes.md §3): [`Data`], of
//! items (a grid's cells) with a brush number each; [`DataDelta`], what
//! changed in it; and [`DataKeeper`], one for every kind of data, which
//! says what changed and which items' brushes that triggers.

use std::{
    collections::{HashMap, HashSet},
    fmt::Debug,
    hash::Hash,
    sync::Arc,
};

use okami_block::{Block, In, Io, Out, Ports, Tag};
use okami_ecs::{Changed, Component, Entity, Query, Store};

use super::{BrushMade, BrushSet, MadeKey};

/// The furthest a brush looks, whatever its type's reach says.
const MAX_REACH: u32 = 8;

/// A kind of data brushes run on. Implemented by a marker ([`Voxels`](super::Voxels),
/// [`Pixels`](super::Pixels)); an entity's data is its [`View`](Self::View).
pub trait Data: Copy + Debug + Send + Sync + 'static {
    /// The component holding it, cheap to clone (its arrays shared).
    type View: Component + Clone;
    /// What names one of its items: a grid's cell.
    type Item: Copy + Eq + Hash + Debug + Send + Sync + 'static;
    /// The keeper's output.
    const CHANGES: Tag<DataChanges<Self>>;

    /// Its brush set.
    fn brushes(view: &Self::View) -> &BrushSet;
    /// `item`'s number (0: no brush).
    fn number(view: &Self::View, item: Self::Item) -> u32;
    /// Every item with a number, in a fixed order.
    fn numbered(view: &Self::View) -> Vec<(Self::Item, u32)>;
    /// The items that differ (their brush, compared by value, or a value in a
    /// channel), in a fixed order.
    /// One that must be made again though its number didn't change (it
    /// moved) goes and comes back: two changes, to 0 and from 0.
    fn diff(before: &Self::View, now: &Self::View) -> Vec<ItemChange<Self::Item>>;
    /// Every item within `reach` of `item`, but itself, and how far.
    fn near(view: &Self::View, item: Self::Item, reach: u32, visit: &mut dyn FnMut(Self::Item, u32));
    /// The key of what `item`'s brush makes.
    fn key(item: Self::Item) -> MadeKey;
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
    /// Its item was given its number.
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
    /// The data of every entity the keeper keeps.
    pub now: Arc<HashMap<Entity, D::View>>,
}

impl<D: Data> Default for DataChanges<D> {
    fn default() -> Self {
        Self { deltas: Vec::new(), triggers: Vec::new(), now: Arc::default() }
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

/// Keeps every entity's data, and says what changed and which brushes that
/// triggers: see the [module docs](super). Data it hasn't seen whose made
/// entities are there already (`BrushMade`: the editor made them before
/// Play, or a dump) is taken as it is, not made again.
#[derive(Ports)]
pub struct DataKeeper<D: Data> {
    #[input]
    pub changed: In<Changed<D::View>>,
    #[input]
    pub data: In<Query<(D::View,)>>,
    #[input]
    pub made: In<Query<(BrushMade,)>>,
    #[input]
    pub heard: In<Query<(Heard<D>,)>>,
    #[output(provides = D::CHANGES)]
    pub changes: Out<DataChanges<D>>,
    /// Those whose brushes heard something this step.
    #[output(name = "heard", initial = Store::derived())]
    pub write_heard: Out<Store<Heard<D>>>,
    /// Each brush type's reach (none: `others`).
    #[state]
    reach: HashMap<Arc<str>, u32>,
    /// The reach of kinds no brush type has (content brushes').
    #[state]
    others: u32,
    /// Every entity's data, as it is: a copy, to hand out.
    #[state]
    kept: HashMap<Entity, D::View>,
    /// `kept` as last output (shared, not copied, while nothing changes).
    #[state]
    snapshot: Arc<HashMap<Entity, D::View>>,
}

impl<D: Data> DataKeeper<D> {
    /// Knowing each brush type's reach.
    pub fn new(reach: HashMap<Arc<str>, u32>) -> Self {
        Self {
            changed: In::default(),
            data: In::default(),
            made: In::default(),
            heard: In::default(),
            changes: Out::default(),
            write_heard: Out::default(),
            reach,
            others: 0,
            kept: HashMap::new(),
            snapshot: Arc::default(),
        }
    }

    /// Kinds no brush type has (content brushes') reach `others` items.
    pub fn with_others(mut self, others: u32) -> Self {
        self.others = others;
        self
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
        let furthest = self.reach.values().copied().chain([self.others]).max().unwrap_or(0).min(MAX_REACH);
        let brushes = D::brushes(now);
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
            D::near(now, item, furthest, &mut |near, distance| {
                if changed.contains(&near) {
                    return;
                }
                let Some(kind) = brushes.kind(D::number(now, near)) else { return };
                if distance <= self.reach.get(kind).copied().unwrap_or(self.others) {
                    out.push(Trigger { source, item: near, kind: kind.clone(), cause: Cause::Touched(change) });
                }
            });
        }
    }
}

#[okami_block::block]
impl<D: Data> Block for DataKeeper<D> {
    fn process(&mut self, io: &Io) {
        let changed = io.read(self.changed);
        let mut out = DataChanges::<D>::default();
        if changed.set().is_empty() && changed.removed().is_empty() {
            out.now = self.snapshot.clone();
            *io.write(self.changes) = out;
            return;
        }
        for &source in changed.removed() {
            if self.kept.remove(&source).is_some() {
                out.deltas.push((source, DataDelta::Gone));
            }
        }
        let data = io.read(self.data);
        let data = data.view();
        let heard = io.read(self.heard);
        let heard = heard.view();
        let made = io.read(self.made);
        let adopted: HashSet<Entity> = made.view().iter().map(|(_, (m,))| m.grid).collect();
        let mut store = io.write(self.write_heard);
        for &source in changed.set() {
            let Some((now,)) = data.get(source) else { continue };
            // New to this keeper with nothing made: another's brushes may have
            // heard of it and still be waiting for their brush set (the
            // editor's, as Play begins), so all is made here.
            let known = self.kept.insert(source, now.clone()).is_some() || adopted.contains(&source);
            match heard.get(source).filter(|_| known) {
                Some((Heard(before),)) => {
                    let changes = D::diff(before, now);
                    self.trigger(source, Some(before), now, &changes, &mut out.triggers);
                    if !changes.is_empty() {
                        out.deltas.push((source, DataDelta::Items(changes)));
                    }
                }
                None if adopted.contains(&source) => {}
                None => {
                    let all: Vec<_> =
                        D::numbered(now).into_iter().map(|(item, now)| ItemChange { item, was: 0, now }).collect();
                    self.trigger(source, None, now, &all, &mut out.triggers);
                    out.deltas.push((source, DataDelta::All));
                }
            }
            store.set(source, Heard(now.clone()));
        }
        out.deltas.sort_by_key(|(source, _)| *source);
        self.snapshot = Arc::new(self.kept.clone());
        out.now = self.snapshot.clone();
        *io.write(self.changes) = out;
    }
}
