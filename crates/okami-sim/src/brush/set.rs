//! [`BrushSet`]: which brush each number means (docs/design/data-and-brushes.md §3).

use std::{collections::BTreeMap, num::NonZeroU32, sync::Arc};

use serde::{Deserialize, Serialize};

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

/// A brush set as files write it: each brush whole, by number
/// (`palette.1 = { type = ... }`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    try_from = "BTreeMap<String, B>",
    into = "BTreeMap<String, B>",
    bound(serialize = "B: Serialize + Clone", deserialize = "B: Deserialize<'de>")
)]
pub struct Palette<B>(BTreeMap<u32, B>);

// (Not derived: that would ask for a default `B`.)
impl<B> Default for Palette<B> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<B> Palette<B> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The brush numbered `number` (0 is none's).
    pub fn get(&self, number: u32) -> Option<&B> {
        self.0.get(&number)
    }

    /// `brush` under `number`; false if it's 0, which means no brush.
    pub fn set(&mut self, number: u32, brush: B) -> bool {
        if number > 0 {
            self.0.insert(number, brush);
        }
        number > 0
    }

    /// Its numbers and brushes, in order.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &B)> {
        self.0.iter().map(|(&number, brush)| (number, brush))
    }
}

impl<B> TryFrom<BTreeMap<String, B>> for Palette<B> {
    type Error = String;

    fn try_from(written: BTreeMap<String, B>) -> Result<Self, String> {
        let mut palette = Self::default();
        for (key, brush) in written {
            // (`01` isn't: it'd be `1` again.)
            let number = key.parse().ok().filter(|n: &u32| n.to_string() == key);
            if !number.is_some_and(|number| palette.set(number, brush)) {
                return Err(format!("a palette's keys are numbers from 1, not `{key}`"));
            }
        }
        Ok(palette)
    }
}

impl<B> From<Palette<B>> for BTreeMap<String, B> {
    fn from(palette: Palette<B>) -> Self {
        palette.0.into_iter().map(|(number, brush)| (number.to_string(), brush)).collect()
    }
}
