//! [`BrushSet`]: which brush each number means (docs/design/data-and-brushes.md §3).

use std::{collections::BTreeMap, num::NonZeroU32, sync::Arc};

/// One brush of a [`BrushSet`]: what an item with its number is.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Brush<P = ()> {
    /// Its brush type (the game's, or a content brush), by name.
    pub kind: Arc<str>,
    /// What this brush of its type is like (a grid's have none of their
    /// own; a face's is its [`FaceBrush`](crate::FaceBrush)).
    pub properties: P,
}

/// A brush set: a brush per nonzero number (a grid's `palette`:
/// `{ 1 = "wall" }`). Items hold the numbers, 0 none; what the set makes is
/// what each of its brushes makes of the items with its number, together.
/// Brushes are compared by value: another number for the same brush
/// changes nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct BrushSet<P = ()> {
    brushes: BTreeMap<NonZeroU32, Brush<P>>,
}

// (Not derived: that would ask for a default `P`.)
impl<P> Default for BrushSet<P> {
    fn default() -> Self {
        Self { brushes: BTreeMap::new() }
    }
}

impl BrushSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// `number` is a brush of type `kind` (0 can't be: it's none).
    pub fn set(&mut self, number: u32, kind: &str) {
        self.set_with(number, kind, ());
    }
}

impl<P> BrushSet<P> {
    /// `number`'s brush (`None` for 0 or a number it doesn't have).
    pub fn brush(&self, number: u32) -> Option<&Brush<P>> {
        self.brushes.get(&NonZeroU32::new(number)?)
    }

    /// `number`'s brush type.
    pub fn kind(&self, number: u32) -> Option<&Arc<str>> {
        self.brush(number).map(|b| &b.kind)
    }

    /// The number of the brush of type `kind`.
    pub fn id_of(&self, kind: &str) -> Option<u32> {
        self.iter().find(|(_, k)| &***k == kind).map(|(number, _)| number)
    }

    /// `number` is a brush of type `kind`, with `properties` (0 can't be:
    /// it's none).
    pub fn set_with(&mut self, number: u32, kind: &str, properties: P) {
        if let Some(number) = NonZeroU32::new(number) {
            self.brushes.insert(number, Brush { kind: kind.into(), properties });
        }
    }

    /// The numbers and their brush types, in order.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &Arc<str>)> {
        self.brushes.iter().map(|(number, brush)| (number.get(), &brush.kind))
    }

    /// `number` no longer a brush (free again). Whether it was one.
    pub fn remove(&mut self, number: u32) -> bool {
        NonZeroU32::new(number).is_some_and(|n| self.brushes.remove(&n).is_some())
    }
}
