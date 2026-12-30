//! [`BrushSet`]: which brush each number means (docs/design/data-and-brushes.md §3);
//! and [`BrushSets`], the component that has an entity's.

use std::{collections::BTreeMap, num::NonZeroU32, sync::Arc};

use okami_ecs::Component;
use okami_visual::okami_asset::import::is_content_set;
use serde::{Deserialize, Serialize};

use crate::csg::FaceBrush;

/// One brush of a [`BrushSet`]: what an item with its number is.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Brush<P = FaceBrush> {
    /// Its brush type (the game's, or a content brush), by name.
    pub kind: Arc<str>,
    /// What this brush of its type is like (in [`BrushSets`], the whole
    /// brush as its file has it: a [`FaceBrush`]).
    pub properties: P,
}

/// A brush set: a brush per nonzero number ([`BrushSets::palette`]:
/// `{ 1 = "wall" }`). Items hold the numbers, 0 none; what the set makes is
/// what each of its brushes makes of the items with its number, together.
/// Brushes are compared by value: another number for the same brush
/// changes nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct BrushSet<P = FaceBrush> {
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

    /// `number` is a brush of type `kind`, as the type's defaults have it
    /// (0 can't be: it's none).
    pub fn set(&mut self, number: u32, kind: &str) {
        self.set_with(number, kind, FaceBrush::of(kind));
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

/// The brushes an entity's data is painted with: which **brush sets** it
/// takes them from, and its **palette**, which of them each number in the
/// data means. On the entity with the data: a [`VoxelGrid`](super::VoxelGrid),
/// a [`PixelGrid`](super::PixelGrid) or a CSG object ([`Csg`](crate::Csg)).
///
/// ```toml
/// [entity.BrushSets]
/// sets = ["maze"]                          # those the editor offers (none: every one)
/// palette = { 1 = "wall", 2 = "crate" }
///
/// [entity.BrushSets]                       # a CSG object's
/// sets = ["lamps"]
/// palette.1 = { type = "material", material = "#stone.material" }
/// palette.2 = { type = "lamp", intensity = 4.0 }
/// ```
///
/// A set is the game's, by the name its types were given
/// ([`BrushType::set`](super::BrushType::set), [`FaceBrushType::set`](crate::csg::FaceBrushType::set)),
/// or one made in content, by its path (`platformer/tiles.brushes.toml`). A
/// CSG object has one more, [`MATERIAL_BRUSHES`], never written here.
///
/// Cloning is cheap (the palette is shared).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrushSets {
    /// The brush sets by name, in the order the editor shows them. For the
    /// game's an editing aid (what's in the palette is made, whatever its set);
    /// a content set's brushes are found only if it's here.
    pub sets: Vec<String>,
    /// The brush each number means.
    #[serde(with = "shared_palette")]
    pub palette: Arc<BrushSet>,
}

/// The set a CSG object always has: the `material` brushes of its palette.
/// The engine's: a person neither adds nor removes it.
pub const MATERIAL_BRUSHES: &str = "material brushes";

impl Component for BrushSets {}

impl BrushSets {
    /// Painted in the editor with the brushes of `set` (and any others given).
    pub fn with_set(mut self, set: &str) -> Self {
        if !self.sets.iter().any(|s| s == set) {
            self.sets.push(set.to_owned());
        }
        self
    }

    /// With a brush of type `kind` as number `id`.
    pub fn with_kind(mut self, id: u32, kind: &str) -> Self {
        Arc::make_mut(&mut self.palette).set(id, kind);
        self
    }

    /// Whether the editor may paint with `kind`, in the sets `kind_sets`
    /// (its brush type's): yes if no sets are named or one is shared.
    pub fn allows(&self, kind_sets: &[String]) -> bool {
        self.sets.is_empty() || self.sets.iter().any(|s| kind_sets.contains(s))
    }

    /// Those of its sets made in content (`file#gen.out`, `tiles.brushes.toml`).
    pub fn content_sets(&self) -> impl Iterator<Item = &String> {
        self.sets.iter().filter(|s| is_content_set(s))
    }

    /// `kind`'s number, given the next free one if it has none yet.
    pub fn id_for(&mut self, kind: &str) -> u32 {
        if let Some(id) = self.palette.id_of(kind) {
            return id;
        }
        let id = self.palette.iter().map(|(id, _)| id).max().unwrap_or(0) + 1;
        Arc::make_mut(&mut self.palette).set(id, kind);
        id
    }

    /// Its palette as its file writes it, an inline table: `{ 1 = "block" }`.
    pub fn palette_text(&self) -> String {
        let brush = |brush: &Brush| toml::Value::try_from(&brush.properties).map_or_else(|_| "\"\"".to_owned(), |v| v.to_string());
        let brushes: Vec<String> = self.palette.brushes.iter().map(|(id, b)| format!("{id} = {}", brush(b))).collect();
        if brushes.is_empty() { "{}".to_owned() } else { format!("{{ {} }}", brushes.join(", ")) }
    }
}

/// [`BrushSets::palette`] in a file: a [`Palette`].
mod shared_palette {
    use super::*;

    pub fn serialize<S: serde::Serializer>(set: &BrushSet, to: S) -> Result<S::Ok, S::Error> {
        Palette(set.brushes.iter().map(|(number, brush)| (number.get(), brush.properties.clone())).collect()).serialize(to)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Arc<BrushSet>, D::Error> {
        let mut set = BrushSet::default();
        for (number, brush) in Palette::<FaceBrush>::deserialize(from)?.0 {
            let kind = brush.kind().to_owned();
            set.set_with(number, &kind, brush);
        }
        Ok(Arc::new(set))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_kind_gets_the_next_number_and_the_palette_reads_as_a_file_writes_it() {
        let mut brushes = BrushSets::default().with_kind(1, "block").with_kind(4, "wall");
        assert_eq!(brushes.id_for("wall"), 4);
        assert_eq!(brushes.id_for("crate"), 5);
        assert_eq!(brushes.palette_text(), r#"{ 1 = "block", 4 = "wall", 5 = "crate" }"#);
        let read: BrushSets = toml::from_str(&format!("palette = {}", brushes.palette_text())).unwrap();
        assert_eq!(read, brushes);
    }

    #[test]
    fn brushes_with_properties_and_without_share_a_palette() {
        let text = r#"
            sets = ["lamps"]
            palette = { 1 = "wall", 2 = { type = "lamp", intensity = 4.0 }, 3 = { type = "wall" }, 7 = { type = "material", emit = false } }
        "#;
        let read: BrushSets = toml::from_str(text).unwrap();
        assert_eq!(read.palette.brush(1), read.palette.brush(3), "a name alone is a type with nothing said of it");
        assert_eq!(read.palette.kind(2).map(|k| &**k), Some("lamp"));
        assert!(matches!(&read.palette.brush(7).unwrap().properties, FaceBrush::Material(m) if !m.emit));
        let back: BrushSets = toml::from_str(&toml::to_string(&read).unwrap()).unwrap();
        assert_eq!(back, read);
        let back: BrushSets = toml::from_str(&format!("sets = [\"lamps\"]\npalette = {}", read.palette_text())).unwrap();
        assert_eq!(back, read, "{}", read.palette_text());
        for bad in ["palette = { 0 = \"wall\" }", "palette = { 1 = 2 }", "palette = { 1 = \"\" }", "brushes = 1"] {
            assert!(toml::from_str::<BrushSets>(bad).is_err(), "{bad}");
        }
    }
}
