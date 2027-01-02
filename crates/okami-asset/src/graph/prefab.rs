//! Prefabs made by a graph (docs/design/scene-generators.md): what the
//! prefab ops (`entity`, `prefab`, `scene`, `combine`, `attach`, `place`, `repeat`,
//! `scatter`, `on_points`, `on_lines`) make of what they read, entities as a scene file has them.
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

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use glam::{Affine3A, Quat, Vec3};
use toml::{Table, Value as Toml};

use super::{Lines, Value, lines::{degrees, placement}};
use crate::{Transform, import::{SCENE_EXTENSIONS, Views, has_extension}};

/// The most copies an op makes.
pub(super) const MAX_COPIES: f32 = 10_000.0;

/// Entities, each as its `[[entity]]` table (`name`, `parent` by name, its
/// components).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entities(pub Vec<Table>);

/// Under this key an entity asks for a card (no file can: not a name).
const CARD: &str = "\0card";

/// A `with_billboard`'s card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BillboardAsked {
    pub views: Views,
    /// And from above.
    pub top: bool,
    /// From how far away it's seen, in metres.
    pub from: f32,
    /// Texels along a view's longer side.
    pub size: u32,
}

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
        ("scene", "path") => match value.as_str() {
            Some(path) if has_extension(path, SCENE_EXTENSIONS) => Ok(()),
            _ => Err("a scene's path (`\"scenes/paths.scene.toml\"`); left out, the scene this is in".into()),
        },
        ("scene", "entity") => match value.as_str() {
            Some(name) if !name.is_empty() => Ok(()),
            _ => Err("names one of the scene's entities: only it, and what's under it".into()),
        },
        ("with_billboard", "views") => match value.as_str().and_then(Views::named) {
            Some(_) => Ok(()),
            None => Err("how many sides it shows: `\"front\"`, `\"four\"` or `\"eight\"`".into()),
        },
        ("with_billboard", "top") => value.as_bool().map(drop).ok_or_else(|| "`top` is `true` (a view from above too) or `false`".into()),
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
        lines: &dyn Fn(&str) -> Result<Arc<Lines>, String>,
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
                let (at, turn, scale) = (vector(number("at")?), scalar(number("turn")?), scalar(number("scale")?));
                entities("prefab")?.copies([turned(at, turn).with_uniform_scale(scale)])
            }
            "repeat" => {
                let step = vector(number("step")?);
                entities("prefab")?.copies((0..count()?).map(|i| Transform::from_translation(step * i as f32)))
            }
            "scatter" => {
                let area = vector(number("area")?);
                let mut random = Random(u64::from(scalar(number("seed")?).to_bits()));
                entities("prefab")?.copies((0..count()?).map(|_| {
                    let at = Vec3::from_array(std::array::from_fn(|_| random.next() - 0.5)) * area;
                    turned(at, random.next() * 360.0)
                }))
            }
            "on_points" => {
                let places = lines("lines")?.point_places(scalar(number("turn")?), scalar(number("scale")?))?;
                entities("prefab")?.copies(places)
            }
            "with_billboard" => {
                let (from, size) = (scalar(number("from")?), scalar(number("size")?));
                if !(from.is_finite() && from > 0.0) {
                    return Err(format!("from: how many metres away the card starts, more than 0, not {from}"));
                }
                if !(16.0..=1024.0).contains(&size) || size.fract() != 0.0 {
                    return Err(format!("size: a whole number of texels, 16 to 1024, not {size}"));
                }
                let views = settings.get("views").and_then(Toml::as_str).and_then(Views::named).unwrap_or(Views::Four);
                let top = settings.get("top").and_then(Toml::as_bool).unwrap_or(false);
                entities("prefab")?.with_card(BillboardAsked { views, top, from, size: size as u32 })
            }
            "on_lines" => entities("prefab")?.copies(lines("lines")?.edge_places(scalar(number("length")?))?),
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

    /// These seen only nearer than a card of them starts, and that card beside them: asked for, and
    /// drawn once the whole prefab is made (import/billboard.rs).
    fn with_card(self, asked: BillboardAsked) -> Entities {
        let name = self.0.first().and_then(Self::name).unwrap_or("prefab").to_owned();
        let entity = |name: String, key: &str, value: Table| {
            let components = [("name".to_owned(), Toml::String(name)), ("Transform".to_owned(), Toml::Table(Table::new())), (key.to_owned(), Toml::Table(value))];
            Entities(vec![Table::from_iter(components)])
        };
        let range = |key: &str| Table::from_iter([(key.to_owned(), float(asked.from))]);
        let model = entity(format!("{name} model"), "VisibleRange", range("to")).with_children(self);
        let mut card = entity(format!("{name} card"), "VisibleRange", range("from"));
        let wanted = [("views", Toml::String(asked.views.name().into())), ("top", Toml::Boolean(asked.top)), ("from", float(asked.from)), ("size", Toml::Integer(asked.size.into()))];
        card.0[0].insert(CARD.into(), Toml::Table(wanted.map(|(key, value)| (key.to_owned(), value)).into_iter().collect()));
        entity(format!("{name} or card"), "Transform", Table::new()).with_children(model.and(card))
    }

    /// The cards asked for, each with the entities it's to show, as their parent has them.
    pub(crate) fn cards(&self) -> Result<Vec<(usize, BillboardAsked, Entities)>, String> {
        let asked: Vec<usize> = (0..self.0.len()).filter(|&i| self.0[i].contains_key(CARD)).collect();
        if asked.is_empty() {
            return Ok(Vec::new());
        }
        let parents = self.parents()?;
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); self.0.len()];
        for (i, parent) in parents.iter().enumerate() {
            children[parent.unwrap_or(i)].extend(parent.map(|_| i));
        }
        let card = |at: usize| {
            let wanted = self.0[at].get(CARD)?;
            let asked = BillboardAsked {
                views: Views::named(wanted.get("views")?.as_str()?)?,
                top: wanted.get("top")?.as_bool()?,
                from: wanted.get("from")?.as_float()? as f32,
                size: wanted.get("size")?.as_integer()? as u32,
            };
            // What's beside it, and all under that, named by number: copies are the same card.
            let mut shown: Vec<(usize, Option<usize>)> = children[parents[at]?].iter().filter(|&&i| i != at).map(|&i| (i, None)).collect();
            let mut next = 0;
            while let Some(&(i, _)) = shown.get(next) {
                shown.extend(children[i].iter().map(|&child| (child, Some(next))));
                next += 1;
            }
            let entities = shown.iter().enumerate().map(|(k, &(i, parent))| {
                let mut entity = self.0[i].clone();
                entity.insert("name".into(), Toml::String(k.to_string()));
                entity.remove("parent");
                entity.extend(parent.map(|p| ("parent".to_owned(), Toml::String(p.to_string()))));
                entity
            });
            Some((at, asked, Entities(entities.collect())))
        };
        asked.into_iter().map(|at| card(at).ok_or_else(|| "a card with nothing beside it".to_owned())).collect()
    }

    /// Card `at` as it's drawn.
    pub(crate) fn set_card(&mut self, at: usize, sprite: Table) {
        self.0[at].remove(CARD);
        self.0[at].insert("SpriteDraw".into(), Toml::Table(sprite));
    }

    /// What's to be seen close by: each entity that is, and where (not what's hidden, nor what's only
    /// seen from further away: a card).
    pub(crate) fn near(&self) -> Result<Vec<(&Table, Affine3A)>, String> {
        let parents = self.parents()?;
        let away = |e: &Table| {
            let from = e.get("VisibleRange").and_then(|r| r.get("from")).and_then(|f| f.as_float().or(f.as_integer().map(|i| i as f64)));
            e.contains_key(CARD) || e.contains_key("Hidden") || from.is_some_and(|from| from > 0.0)
        };
        let shown = |i: usize| !std::iter::successors(Some(i), |&p| parents[p]).take(self.0.len()).any(|i| away(&self.0[i]));
        Ok(self.0.iter().zip(self.placements()?).enumerate().filter(|&(i, _)| shown(i)).map(|(_, seen)| seen).collect())
    }

    /// These, then `other`'s: one of a name taken here gets another
    /// (`lamp 2`), its children's `parent` with it.
    fn and(self, other: Entities) -> Entities {
        let mut all = Gathered::default();
        all.add(self);
        all.add(other);
        all.entities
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

    /// These once per place, each copy moved: children of an entity there.
    fn copies(self, places: impl IntoIterator<Item = Transform>) -> Entities {
        let mut all = Gathered::default();
        places.into_iter().for_each(|place| all.add(self.clone().placed(place)));
        all.entities
    }

    /// These, moved: children of an entity there.
    fn placed(self, at: Transform) -> Entities {
        let mut transform = Table::new();
        if at.translation != Vec3::ZERO {
            transform.insert("translation".into(), triple(at.translation));
        }
        let turn = degrees(at.rotation);
        if turn != Vec3::ZERO {
            transform.insert("rotation_degrees".into(), triple(turn));
        }
        if at.scale != Vec3::ONE {
            let even = at.scale == Vec3::splat(at.scale.x);
            transform.insert("scale".into(), if even { float(at.scale.x) } else { triple(at.scale) });
        }
        let name = self.0.first().and_then(Self::name).unwrap_or("prefab");
        let place = Table::from_iter([
            ("name".to_owned(), Toml::String(format!("{name} place"))),
            ("Transform".to_owned(), Toml::Table(transform)),
        ]);
        Entities(vec![place]).with_children(self)
    }

    /// The `[[entity]]` tables of the scene file `text`, as written: its
    /// placed prefabs not gone into. `path`: its own, for what it names of
    /// itself (`#rock.mesh`) to be named from elsewhere (`None`: the file
    /// the graph is in, whose names say the same there).
    pub fn of_scene(text: &str, path: Option<&str>) -> Result<Entities, String> {
        let mut table: Table = toml::from_str(text).map_err(|err| err.message().to_owned())?;
        let list = match table.remove("entity") {
            None => Vec::new(),
            Some(Toml::Array(list)) => list,
            Some(_) => return Err("`entity`: write each as [[entity]]".into()),
        };
        let mut entities = Vec::new();
        for (i, entity) in list.into_iter().enumerate() {
            let Toml::Table(mut entity) = entity else { return Err(format!("entity {}: not a table", i + 1)) };
            if let Some(path) = path {
                let components = entity.iter_mut().filter(|(key, _)| !matches!(key.as_str(), "name" | "parent"));
                for (_, value) in components {
                    strings_mut(value, &mut |s| {
                        if s.starts_with('#') && super::Part::parse(s).is_ok() {
                            s.insert_str(0, path);
                        }
                    });
                }
            }
            entities.push(entity);
        }
        Ok(Entities(entities))
    }

    /// The place of each one's parent here, or why it has none.
    fn parents(&self) -> Result<Vec<Option<usize>>, String> {
        let names: HashMap<&str, usize> = self.0.iter().enumerate().filter_map(|(i, e)| Some((Self::name(e)?, i))).collect();
        let parent = |entity: &Table| match entity.get("parent").and_then(Toml::as_str) {
            Some(parent) => names.get(parent).copied().map(Some).ok_or_else(|| format!("no entity is named `{parent}`")),
            None => Ok(None),
        };
        self.0.iter().map(parent).collect()
    }

    /// Only the entity named `name` and those under it, where they are:
    /// under its parents, which keep nothing but their places.
    pub(super) fn only(&self, name: &str) -> Result<Entities, String> {
        let parents = self.parents()?;
        let at = self.0.iter().position(|e| Self::name(e) == Some(name)).ok_or_else(|| format!("no entity is named `{name}`"))?;
        // (Parents that go round would never end.)
        let above = |from: usize| std::iter::successors(parents[from], |&p| parents[p]).take(self.0.len());
        let over: Vec<usize> = above(at).collect();
        let mut out = Vec::new();
        for (i, entity) in self.0.iter().enumerate() {
            if i == at || above(i).any(|p| p == at) {
                out.push(entity.clone());
            } else if over.contains(&i) {
                let mut bare = entity.clone();
                bare.retain(|key, _| matches!(key, "name" | "parent" | "Transform"));
                out.push(bare);
            }
        }
        Ok(Entities(out))
    }

    /// Where each is, in their scene.
    pub(super) fn placements(&self) -> Result<Vec<Affine3A>, String> {
        let parents = self.parents()?;
        let own = self.0.iter().map(placement).collect::<Result<Vec<_>, _>>()?;
        let world = |i: usize| {
            let above = std::iter::successors(parents[i], |&p| parents[p]).take(own.len());
            above.fold(own[i], |at, p| own[p] * at)
        };
        Ok((0..own.len()).map(world).collect())
    }

    /// Whether one of them places `part` (an output, as its own file names it).
    pub(crate) fn places(&self, part: &str) -> bool {
        let placed = |entity: &Table| entity.get("PrefabInstance")?.get("prefab")?.as_str().map(|path| path == part);
        self.0.iter().any(|entity| placed(entity) == Some(true))
    }

    /// As a scene's file.
    pub fn to_scene(&self) -> Result<String, String> {
        // (Only a `scene` node's can have one: see `check_setting`.)
        if let Some(entity) = self.0.iter().find(|e| e.contains_key("Behaviour")) {
            let who = Self::name(entity).unwrap_or("an entity without a name");
            return Err(format!("`{who}` runs a behaviour of its own scene's, which a copy hasn't: place that scene whole, with `prefab`"));
        }
        let list = self.0.iter().cloned().map(Toml::Table).collect();
        toml::to_string(&Table::from_iter([("entity".to_owned(), Toml::Array(list))])).map_err(|err| err.to_string())
    }
}

/// Entities put together, each name once.
#[derive(Default)]
struct Gathered {
    entities: Entities,
    taken: HashSet<String>,
    /// Per name numbered (`lamp`), the number to try next.
    next: HashMap<String, u32>,
}

impl Gathered {
    fn add(&mut self, mut more: Entities) {
        let own: BTreeSet<String> = more.0.iter().filter_map(Entities::name).map(str::to_owned).collect();
        let mut renamed: HashMap<String, String> = HashMap::new();
        for name in &own {
            let mut free = name.clone();
            if self.taken.contains(name) {
                // (`lamp 2` counts on from `lamp`, not `lamp 2 2`.)
                let base = name.rsplit_once(' ').filter(|(_, n)| n.parse::<u32>().is_ok()).map_or(name.as_str(), |(base, _)| base);
                let n = self.next.entry(base.to_owned()).or_insert(2);
                while { free = format!("{base} {n}"); self.taken.contains(&free) || own.contains(&free) } {
                    *n += 1;
                }
                renamed.insert(name.clone(), free.clone());
            }
            self.taken.insert(free);
        }
        for entity in &mut more.0 {
            for key in ["name", "parent"] {
                if let Some(Toml::String(name)) = entity.get_mut(key)
                    && let Some(to) = renamed.get(name)
                {
                    name.clone_from(to);
                }
            }
        }
        self.entities.0.append(&mut more.0);
    }
}

/// At `at`, turned `turn` degrees about +y.
fn turned(at: Vec3, turn: f32) -> Transform {
    Transform::from_translation(at).with_rotation(Quat::from_rotation_y(turn.to_radians()))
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
        let moved = one("rock").placed(turned(Vec3::new(0.1, 0.0, 2.0), 90.0));
        assert_eq!(named(&moved), [("rock place", None), ("rock", Some("rock place"))]);
        let text = moved.to_scene().unwrap();
        assert!(text.contains("translation = [0.1, 0.0, 2.0]") && text.contains("rotation_degrees") && !text.contains("scale"), "{text}");
    }
}
