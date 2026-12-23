//! Collision layers (docs/design/collision.md §12): the project names its
//! layers and says which pairs hit each other, in `config/engine.toml`:
//!
//! ```toml
//! [modules.sim.collision_layers]
//! level  = { hits = ["player", "crate"] }
//! player = { hits = ["level", "crate", "pickup"] }
//! crate  = { hits = ["level", "player", "crate"] }
//! pickup = {}                 # hits the player (it says so), nothing else
//! ```
//!
//! - **Files write layers by name** ([`CollisionLayers`]: `layers =
//!   ["player"]`, or `"all"`); the bits are the run's own, never saved, so
//!   adding or renaming a layer moves nothing in a file.
//! - **The matrix is symmetric**: two layers hit if either names the other.
//! - **A collider's `mask`, unless it sets one, is its layers' row of the
//!   matrix** ([`default_mask`]): a collider picks only what it is.
//! - **Declared once, before any scene loads** ([`declare_collision_layers`],
//!   by the sim module, as tags are): a name not declared doesn't read.
//!   Nothing declared (a tool without the project's config, or a project
//!   with no layers): any name reads as every layer, and everything hits
//!   everything, as before layers.

use std::{collections::BTreeMap, fmt, sync::RwLock};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
};

/// The most layers a project has: one per bit of a `u32`.
pub const MAX_COLLISION_LAYERS: usize = 32;

/// One layer's row in `[modules.sim.collision_layers]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct LayerSettings {
    /// The layers it hits (it needn't name those that name it).
    pub hits: Vec<String>,
}

/// The project's layers: names by bit, and each one's row of the matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Declared {
    names: Vec<String>,
    hits: Vec<u32>,
}

/// `None`: nothing declared.
static DECLARED: RwLock<Option<Declared>> = RwLock::new(None);

/// Say which layers there are and which hit which, replacing any said
/// before (from `[modules.sim.collision_layers]`). An empty table declares
/// none: everything hits everything. An error for a name that can't be a
/// layer (letters, digits, `_`, `-`; not `all`), a `hits` naming none of
/// them, or more than [`MAX_COLLISION_LAYERS`].
pub fn declare_collision_layers(layers: &BTreeMap<String, LayerSettings>) -> Result<(), String> {
    *DECLARED.write().unwrap_or_else(|p| p.into_inner()) = declared_from(layers)?;
    Ok(())
}

fn declared_from(layers: &BTreeMap<String, LayerSettings>) -> Result<Option<Declared>, String> {
    if layers.is_empty() {
        return Ok(None);
    }
    if layers.len() > MAX_COLLISION_LAYERS {
        return Err(format!("collision_layers: {} layers, at most {MAX_COLLISION_LAYERS}", layers.len()));
    }
    let names: Vec<String> = layers.keys().cloned().collect();
    for name in &names {
        if name.is_empty() || name == "all" || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err(format!("collision layer {name:?}: a layer is letters, digits, `_` and `-` (and not `all`)"));
        }
    }
    let mut hits = vec![0u32; names.len()];
    for (i, (name, settings)) in layers.iter().enumerate() {
        for other in &settings.hits {
            let Some(j) = names.iter().position(|n| n == other) else {
                return Err(format!(
                    "collision layer `{name}` hits `{other}`, which isn't a layer: the layers are {}",
                    names.join(", ")
                ));
            };
            hits[i] |= 1 << j;
            hits[j] |= 1 << i;
        }
    }
    Ok(Some(Declared { names, hits }))
}

/// The project's layers ([`declare_collision_layers`]), by bit: empty if
/// none were declared.
pub fn declared_collision_layers() -> Vec<String> {
    DECLARED.read().unwrap_or_else(|p| p.into_inner()).as_ref().map_or_else(Vec::new, |d| d.names.clone())
}

/// The layers a collider on `layers` hits, by the project's matrix: what
/// its `mask` is unless it sets one. Every layer if none were declared, or
/// for `layers` holding a bit no declared layer has (set from Rust).
pub fn default_mask(layers: CollisionLayers) -> CollisionLayers {
    let declared = DECLARED.read().unwrap_or_else(|p| p.into_inner());
    let Some(declared) = declared.as_ref() else { return CollisionLayers::ALL };
    let known = if declared.names.len() == 32 { u32::MAX } else { (1u32 << declared.names.len()) - 1 };
    if layers.0 & !known != 0 {
        return CollisionLayers::ALL;
    }
    let mut mask = 0;
    for (bit, hits) in declared.hits.iter().enumerate() {
        if layers.0 & (1 << bit) != 0 {
            mask |= hits;
        }
    }
    CollisionLayers(mask)
}

/// A set of collision layers: what a collider is on, what it hits, what a
/// query looks for. A bit per layer while running; in files, the layers'
/// names (or `"all"`), declared by the project.
///
/// ```toml
/// [entity.Collider2D]
/// layers = ["player"]
/// mask = ["level", "crate"]   # leave out: the project's matrix says
/// ```
///
/// In Rust, by name ([`CollisionLayers::named`]) or by bits
/// ([`CollisionLayers::from_bits`], and `From<u32>`).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CollisionLayers(pub u32);

impl CollisionLayers {
    /// Every layer.
    pub const ALL: Self = Self(u32::MAX);
    /// None.
    pub const NONE: Self = Self(0);

    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    /// The project's layers `names`; an error naming one that isn't. With
    /// none declared, every layer.
    pub fn named<S: AsRef<str>>(names: impl IntoIterator<Item = S>) -> Result<Self, String> {
        let declared = DECLARED.read().unwrap_or_else(|p| p.into_inner());
        let Some(declared) = declared.as_ref() else { return Ok(Self::ALL) };
        let mut bits = 0;
        for name in names {
            let name = name.as_ref();
            if name == "all" {
                return Ok(Self::ALL);
            }
            match declared.names.iter().position(|n| n == name) {
                Some(bit) => bits |= 1 << bit,
                None => {
                    return Err(format!(
                        "there's no collision layer `{name}`: the project's are {} (`collision_layers` in config/engine.toml)",
                        declared.names.join(", ")
                    ));
                }
            }
        }
        Ok(Self(bits))
    }

    /// Its layers' names, by bit; `None` for every layer (`"all"`). A bit
    /// no declared layer has is left out.
    pub fn names(self) -> Option<Vec<String>> {
        if self == Self::ALL {
            return None;
        }
        let declared = DECLARED.read().unwrap_or_else(|p| p.into_inner());
        let names = declared.as_ref().map_or(&[][..], |d| &d.names[..]);
        Some(names.iter().enumerate().filter(|(bit, _)| self.0 & (1 << bit) != 0).map(|(_, n)| n.clone()).collect())
    }

    /// Whether it shares a layer with `other`.
    pub const fn meets(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

impl Default for CollisionLayers {
    fn default() -> Self {
        Self::ALL
    }
}

impl From<u32> for CollisionLayers {
    fn from(bits: u32) -> Self {
        Self(bits)
    }
}

impl fmt::Debug for CollisionLayers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.names() {
            None => f.write_str("CollisionLayers(all)"),
            Some(names) if names.is_empty() && self.0 != 0 => write!(f, "CollisionLayers({:#x})", self.0),
            Some(names) => write!(f, "CollisionLayers({})", names.join(", ")),
        }
    }
}

impl Serialize for CollisionLayers {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.names() {
            None => serializer.serialize_str("all"),
            Some(names) => names.serialize(serializer),
        }
    }
}

/// Read as a newtype named `CollisionLayers`, so editors can tell its
/// fields from others (`okami_ecs::field_types`): a list of names, or
/// `"all"`.
impl<'de> Deserialize<'de> for CollisionLayers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_newtype_struct(NAME, Outer)
    }
}

/// The type's name in serde: what editors look for.
pub const NAME: &str = "CollisionLayers";

struct Outer;

impl<'de> Visitor<'de> for Outer {
    type Value = CollisionLayers;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a list of collision layers' names, or \"all\"")
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(Inner)
    }

    // Formats that don't wrap newtypes hand the value straight here.
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Inner.visit_str(v)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        Inner.visit_seq(seq)
    }
}

struct Inner;

impl<'de> Visitor<'de> for Inner {
    type Value = CollisionLayers;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a list of collision layers' names, or \"all\"")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        CollisionLayers::named([v]).map_err(E::custom)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut names = Vec::new();
        while let Some(name) = seq.next_element::<String>()? {
            names.push(name);
        }
        CollisionLayers::named(&names).map_err(de::Error::custom)
    }
}

/// Tests that declare layers take this (the declaration is the process's).
#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn matrix() -> BTreeMap<String, LayerSettings> {
        let row = |hits: &[&str]| LayerSettings { hits: hits.iter().map(|s| s.to_string()).collect() };
        BTreeMap::from([
            ("crate".to_owned(), row(&["level", "player", "crate"])),
            ("level".to_owned(), row(&[])),
            ("pickup".to_owned(), row(&[])),
            ("player".to_owned(), row(&["level", "pickup"])),
        ])
    }

    #[test]
    fn names_read_and_write_and_the_matrix_is_symmetric() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        declare_collision_layers(&matrix()).unwrap();
        assert_eq!(declared_collision_layers(), ["crate", "level", "pickup", "player"]);
        let read = |text: &str| toml::from_str::<BTreeMap<String, CollisionLayers>>(text).map(|t| t["layers"]);
        let player = read(r#"layers = ["player"]"#).unwrap();
        assert_eq!(player.names().unwrap(), ["player"]);
        assert_eq!(read(r#"layers = "all""#).unwrap(), CollisionLayers::ALL);
        assert!(read(r#"layers = ["plyer"]"#).unwrap_err().to_string().contains("no collision layer `plyer`"));
        assert_eq!(toml::to_string(&BTreeMap::from([("layers", player)])).unwrap().trim(), r#"layers = ["player"]"#);
        // Level names nobody, but crate and player name it.
        let level = CollisionLayers::named(["level"]).unwrap();
        assert_eq!(default_mask(level).names().unwrap(), ["crate", "player"]);
        assert_eq!(default_mask(player).names().unwrap(), ["crate", "level", "pickup"]);
        assert_eq!(default_mask(CollisionLayers::named(["pickup"]).unwrap()).names().unwrap(), ["player"]);
        assert_eq!(default_mask(CollisionLayers::ALL), CollisionLayers::ALL, "a bit nobody declared hits everything");
        declare_collision_layers(&BTreeMap::new()).unwrap();
    }

    #[test]
    fn nothing_declared_reads_any_name_as_every_layer() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        declare_collision_layers(&BTreeMap::new()).unwrap();
        assert_eq!(CollisionLayers::named(["anything"]).unwrap(), CollisionLayers::ALL);
        assert_eq!(default_mask(CollisionLayers::from_bits(1)), CollisionLayers::ALL);
    }

    #[test]
    fn a_bad_matrix_says_why() {
        let row = |hits: &[&str]| LayerSettings { hits: hits.iter().map(|s| s.to_string()).collect() };
        let bad = BTreeMap::from([("level".to_owned(), row(&["players"]))]);
        assert!(declared_from(&bad).unwrap_err().contains("hits `players`, which isn't a layer"));
        assert!(declared_from(&BTreeMap::from([("all".to_owned(), row(&[]))])).is_err());
        let many: BTreeMap<String, LayerSettings> = (0..33).map(|i| (format!("l{i}"), LayerSettings::default())).collect();
        assert!(declared_from(&many).unwrap_err().contains("at most 32"));
    }
}
