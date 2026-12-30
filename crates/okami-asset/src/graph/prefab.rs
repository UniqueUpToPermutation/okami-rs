//! Prefabs made by a graph (docs/design/scene-generators.md): what the
//! prefab ops (`entity`, `prefab`, `combine`, `attach`, `place`, `repeat`,
//! `scatter`) make of what they read, entities as a scene file has them.
//! [`build`](super::build) runs them, a block per node; a prefab output's
//! entities are saved as a scene.
//!
//! ```toml
//! [generators.camp.nodes.lamp]
//! op = "entity"
//! name = "lamp"
//! [generators.camp.nodes.lamp.components]
//! MeshDraw = { mesh = "#bulb", material = "materials/glow.material.toml" }   # `#bulb`: an output beside it
//! PointLight = { range = 4.0 }
//!
//! [generators.camp.nodes]
//! row = { op = "repeat", prefab = "lamp", count = 5, step = [2.0, 0.0, 0.0] }
//!
//! [generators.camp.outputs]
//! lamps = "row"          # a prefab: so a scene is saved
//! bulb = { op = "sphere", radius = 0.1 }
//! ```
//!
//! What a component holds is the game's to know: it's checked when the
//! scene loads, as a scene file's is.

use std::collections::BTreeSet;

use glam::Vec3;
use toml::{Table, Value as Toml};

use super::Value;

/// The most copies `repeat` or `scatter` makes.
const MAX_COPIES: f32 = 10_000.0;

/// Entities, each as its `[[entity]]` table (`name`, `parent` by name, its
/// components).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entities(pub Vec<Table>);

/// Whether `value` can be `op`'s setting `name`, or why not.
pub(super) fn check_setting(op: &str, name: &str, value: &Toml) -> Result<(), String> {
    match (op, name) {
        ("tileset", _) => value.as_table().map(drop).ok_or_else(|| {
            "a tileset's `tiles` is a table: `{ 0 = { name = \"ground\", type = \"collider\" } }`".into()
        }),
        ("entity", "components") => {
            let table = value.as_table().ok_or("`components` is a table: a component by its name")?;
            for (component, fields) in table {
                if matches!(component.as_str(), "name" | "parent") || !fields.is_table() {
                    return Err(format!("`{component}` isn't a component (`{{ MeshDraw = {{ mesh = \"#ball\" }} }}`)"));
                }
                if component == "Behaviour" {
                    return Err("`Behaviour` runs one of a scene file's own behaviours: write that entity in a scene, and use the scene here with `prefab`".into());
                }
            }
            Ok(())
        }
        ("prefab", "path") => match value.as_str() {
            Some(path) if !path.is_empty() => Ok(()),
            _ => Err("a scene's path (`\"prefabs/rock.prefab.toml\"`), or an output (`\"#rock.prefab\"`)".into()),
        },
        ("brush_set", "material") => match value.as_str() {
            Some(m) if super::is_identifier(m) || super::GeneratorFile::is_library(m) => Ok(()),
            Some(m) => super::Part::parse(m).map(drop),
            None => Err("names a material: an output beside it (`\"tile\"`), or one by its path (`\"materials/tile.material.toml\"`)".into()),
        },
        _ => value.as_str().map(drop).ok_or_else(|| format!("`{name}` is text")),
    }
}

/// Every string in `value`, tables and lists gone into, given to `f`.
pub(super) fn strings_mut(value: &mut Toml, f: &mut dyn FnMut(&mut String)) {
    match value {
        Toml::String(s) => f(s),
        Toml::Array(items) => items.iter_mut().for_each(|v| strings_mut(v, f)),
        Toml::Table(table) => table.iter_mut().for_each(|(_, v)| strings_mut(v, f)),
        _ => {}
    }
}

impl Entities {
    /// What op `op` makes: `settings` written on its node, and its inputs,
    /// each a number or entities.
    pub(super) fn make(
        op: &str,
        settings: &Table,
        number: &dyn Fn(&str) -> Result<Value, String>,
        entities: &dyn Fn(&str) -> Result<Entities, String>,
    ) -> Result<Entities, String> {
        let count = || -> Result<u32, String> {
            let n = scalar(number("count")?);
            if !(0.0..=MAX_COPIES).contains(&n) || n.fract() != 0.0 {
                return Err(format!("count: a whole number up to {MAX_COPIES}, not {n}"));
            }
            Ok(n as u32)
        };
        Ok(match op {
            "entity" => {
                let mut table = Table::new();
                if let Some(name) = settings.get("name") {
                    table.insert("name".into(), name.clone());
                }
                if let Some(Toml::Table(components)) = settings.get("components") {
                    table.extend(components.clone());
                }
                Entities(vec![table])
            }
            "prefab" => {
                let path = settings.get("path").and_then(|p| p.as_str()).ok_or("no `path`: the scene it places")?;
                Self::instance(path)
            }
            "combine" => entities("a")?.and(entities("b")?),
            "attach" => entities("to")?.with_children(entities("prefab")?),
            "place" => {
                let at = vector(number("at")?);
                entities("prefab")?.placed(at, scalar(number("turn")?), scalar(number("scale")?))
            }
            "repeat" => {
                let (one, step) = (entities("prefab")?, vector(number("step")?));
                (0..count()?).fold(Self::default(), |all, i| all.and(one.clone().placed(step * i as f32, 0.0, 1.0)))
            }
            "scatter" => {
                let (one, area) = (entities("prefab")?, vector(number("area")?));
                let mut random = Random(u64::from(scalar(number("seed")?).to_bits()));
                (0..count()?).fold(Self::default(), |all, _| {
                    let at = Vec3::from_array(std::array::from_fn(|_| random.next() - 0.5)) * area;
                    all.and(one.clone().placed(at, random.next() * 360.0, 1.0))
                })
            }
            other => return Err(format!("`{other}` makes no prefab")),
        })
    }

    /// One entity, placing the scene (or output) `path`.
    fn instance(path: &str) -> Self {
        let mut table = Table::new();
        // Named by its file, or its generator (`#rock.prefab`: rock).
        let named = match path.split_once('#') {
            Some((_, part)) => part.split('.').next(),
            None => path.rsplit('/').next().and_then(|file| file.split('.').next()),
        };
        table.insert("name".into(), Toml::String(named.unwrap_or("prefab").to_owned()));
        table.insert("PrefabInstance".into(), Toml::Table(Table::from_iter([("prefab".to_owned(), Toml::String(path.to_owned()))])));
        Self(vec![table])
    }

    fn name(entity: &Table) -> Option<&str> {
        entity.get("name")?.as_str()
    }

    /// These, then `other`'s: one of a name taken here gets another
    /// (`lamp 2`), its children's `parent` with it.
    fn and(mut self, mut other: Entities) -> Entities {
        let mut taken: BTreeSet<String> = self.0.iter().filter_map(Self::name).map(str::to_owned).collect();
        let own: BTreeSet<String> = other.0.iter().filter_map(Self::name).map(str::to_owned).collect();
        let mut renamed = Vec::new();
        for name in &own {
            let mut free = name.clone();
            if taken.contains(name) {
                // (`lamp 2` counts on from `lamp`, not `lamp 2 2`.)
                let base = name.rsplit_once(' ').filter(|(_, n)| n.parse::<u32>().is_ok()).map_or(name.as_str(), |(base, _)| base);
                let mut n = 2;
                while { free = format!("{base} {n}"); taken.contains(&free) || own.contains(&free) } {
                    n += 1;
                }
                renamed.push((name.clone(), free.clone()));
            }
            taken.insert(free);
        }
        for entity in &mut other.0 {
            for key in ["name", "parent"] {
                if let Some(Toml::String(name)) = entity.get_mut(key)
                    && let Some((_, to)) = renamed.iter().find(|(from, _)| from == name)
                {
                    name.clone_from(to);
                }
            }
        }
        self.0.append(&mut other.0);
        self
    }

    /// These, with `children`'s top entities made children of the first.
    fn with_children(mut self, mut children: Entities) -> Entities {
        let Some(first) = self.0.first_mut() else { return children };
        // A name of its own, for `children` to go by; one they have too is theirs to change.
        let name = Self::name(first).unwrap_or("parent").to_owned();
        first.insert("name".into(), Toml::String(name.clone()));
        const TOP: &str = "\0top";
        for child in &mut children.0 {
            child.entry("parent").or_insert_with(|| Toml::String(TOP.into()));
        }
        let mut all = self.and(children);
        for entity in &mut all.0 {
            if entity.get("parent").and_then(|p| p.as_str()) == Some(TOP) {
                entity.insert("parent".into(), Toml::String(name.clone()));
            }
        }
        all
    }

    /// These, moved: children of an entity there.
    fn placed(self, at: Vec3, turn: f32, scale: f32) -> Entities {
        let mut transform = Table::new();
        if at != Vec3::ZERO {
            transform.insert("translation".into(), triple(at));
        }
        if turn != 0.0 {
            transform.insert("rotation_degrees".into(), triple(Vec3::new(0.0, turn, 0.0)));
        }
        if scale != 1.0 {
            transform.insert("scale".into(), float(scale));
        }
        let name = self.0.first().and_then(Self::name).unwrap_or("prefab");
        let place = Table::from_iter([
            ("name".to_owned(), Toml::String(format!("{name} place"))),
            ("Transform".to_owned(), Toml::Table(transform)),
        ]);
        Entities(vec![place]).with_children(self)
    }

    /// As a scene's file.
    pub fn to_scene(&self) -> Result<String, String> {
        let list = self.0.iter().cloned().map(Toml::Table).collect();
        toml::to_string(&Table::from_iter([("entity".to_owned(), Toml::Array(list))])).map_err(|err| err.to_string())
    }
}

fn scalar(value: Value) -> f32 {
    vector(value).x
}

fn vector(value: Value) -> Vec3 {
    let mut out = [0.0; 3];
    out.iter_mut().zip(value.floats()).for_each(|(to, from)| *to = *from);
    Vec3::from_array(out)
}

/// As a file would write it (`0.1`, not `0.10000000149011612`).
fn float(v: f32) -> Toml {
    Toml::Float(v.to_string().parse().unwrap_or(f64::from(v)))
}

fn triple(v: Vec3) -> Toml {
    Toml::Array(v.to_array().map(float).to_vec())
}

/// Numbers from 0 to 1 (splitmix64), the same for the same seed on every machine.
struct Random(u64);

impl Random {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(name: &str) -> Entities {
        Entities(vec![Table::from_iter([("name".to_owned(), Toml::String(name.into()))])])
    }

    fn named(all: &Entities) -> Vec<(&str, Option<&str>)> {
        all.0.iter().map(|e| (Entities::name(e).unwrap(), e.get("parent").and_then(|p| p.as_str()))).collect()
    }

    #[test]
    fn copies_keep_their_own_names_and_parents() {
        let lamp = one("post").with_children(one("lamp"));
        assert_eq!(named(&lamp), [("post", None), ("lamp", Some("post"))]);
        let two = lamp.clone().and(lamp);
        assert_eq!(named(&two), [("post", None), ("lamp", Some("post")), ("post 2", None), ("lamp 2", Some("post 2"))]);
        let four = two.clone().and(two);
        let names: BTreeSet<&str> = four.0.iter().filter_map(Entities::name).collect();
        assert_eq!(names.len(), 8, "{names:?}");
        // A child of its parent's own name.
        assert_eq!(named(&one("a").with_children(one("a"))), [("a", None), ("a 2", Some("a"))]);
    }

    #[test]
    fn a_place_moves_what_is_under_it() {
        let moved = one("rock").placed(Vec3::new(0.1, 0.0, 2.0), 90.0, 1.0);
        assert_eq!(named(&moved), [("rock place", None), ("rock", Some("rock place"))]);
        let text = moved.to_scene().unwrap();
        assert!(text.contains("translation = [0.1, 0.0, 2.0]") && text.contains("rotation_degrees") && !text.contains("scale"), "{text}");
    }
}
