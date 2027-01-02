//! Inside a scene or a generator library, as the content browser shows it
//! (owner, 2026-12-07: "go inside a scene and see all of the generators
//! and assets that the scene references"): read from the file's text, so
//! it's right before anything is built.

use std::collections::BTreeSet;

/// What a scene (`.scene.toml`) or library (`.gen.toml`) holds and names.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Inside {
    /// Its generators' outputs, in file order: (`<generator>.<output>`,
    /// kind: `texture`, `material`, `mesh`, ...: [`kind_of_op`]).
    pub outputs: Vec<(String, String)>,
    /// Other assets it names, in file order, once each: files of the
    /// content folder (`textures/checker.png`, `scenes/tree.scene.toml`)
    /// and other files' outputs (`textures.gen.toml#rock.albedo`).
    pub references: Vec<String>,
    /// A scene's animations (its `[[animation]]`s, then those only its
    /// tracks name: `main` when a track names none), state machines and
    /// behaviours, by name, in file order: [`PartKind`].
    pub animations: Vec<String>,
    pub machines: Vec<String>,
    pub behaviours: Vec<String>,
}

/// What a scene holds by name, besides entities and generators: shown
/// inside it in the content browser, chosen by name in the Properties view
/// (an entity's behaviour, the animation a node plays…).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PartKind {
    Animation,
    Machine,
    Behaviour,
}

impl PartKind {
    pub const ALL: [PartKind; 3] = [PartKind::Animation, PartKind::Machine, PartKind::Behaviour];

    /// As tiles and messages say it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Animation => "animation",
            Self::Machine => "state machine",
            Self::Behaviour => "behaviour",
        }
    }

    /// Its key in a part's path ([`part_path`]) and the extension's messages.
    pub fn key(self) -> &'static str {
        match self {
            Self::Animation => "animation",
            Self::Machine => "machine",
            Self::Behaviour => "behaviour",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    /// The tab that edits it.
    pub fn tab(self) -> &'static str {
        match self {
            Self::Animation => "Timeline",
            Self::Machine => "State Machines",
            Self::Behaviour => "Behaviours",
        }
    }
}

impl Inside {
    pub fn parts(&self, kind: PartKind) -> &[String] {
        match kind {
            PartKind::Animation => &self.animations,
            PartKind::Machine => &self.machines,
            PartKind::Behaviour => &self.behaviours,
        }
    }
}

/// The path a part's tile goes by (never written into a file: a part is
/// named by its name): `scenes/main.scene.toml#behaviour:door`.
pub fn part_path(file: &str, kind: PartKind, name: &str) -> String {
    format!("{file}#{}:{name}", kind.key())
}

/// A [`part_path`]'s file, kind and name.
pub fn split_part_path(path: &str) -> Option<(&str, PartKind, &str)> {
    let (file, part) = path.split_once('#')?;
    let (key, name) = part.split_once(':')?;
    Some((file, PartKind::from_key(key)?, name))
}

/// What `text` (a scene or library) holds and names; `exists` says which
/// paths are files of the content folder (a string naming none isn't a
/// reference). An error if it isn't TOML.
pub fn inside(text: &str, exists: impl Fn(&str) -> bool) -> Result<Inside, String> {
    let doc = text.parse::<toml_edit::DocumentMut>().map_err(|err| err.message().to_owned())?;
    let mut found = Inside::default();
    if let Some(generators) = doc.get("generators").and_then(|g| g.as_table_like()) {
        for (generator, table) in generators.iter() {
            let Some(outputs) = table.as_table_like().and_then(|t| t.get("outputs")).and_then(|o| o.as_table_like()) else {
                continue;
            };
            for (output, fields) in outputs.iter() {
                let nodes = table.as_table_like().and_then(|t| t.get("nodes")).and_then(|n| n.as_table_like());
                let kind = saved(fields, nodes, outputs, 0);
                found.outputs.push((format!("{generator}.{output}"), kind.to_owned()));
            }
        }
    }
    let names = |key: &str| -> Vec<String> {
        doc.get(key).and_then(|a| a.as_array_of_tables()).map_or(Vec::new(), |list| {
            list.iter().filter_map(|t| t.get("name")?.as_str().map(str::to_owned)).collect()
        })
    };
    found.animations = names("animation");
    for own in ["track", "sound", "clip"] {
        for table in doc.get(own).and_then(|a| a.as_array_of_tables()).into_iter().flatten() {
            let name = table.get("animation").and_then(|a| a.as_str()).unwrap_or(okami_animation::MAIN);
            if !found.animations.iter().any(|a| a == name) {
                found.animations.push(name.to_owned());
            }
        }
    }
    found.machines = names("machine");
    if let Some(behaviours) = doc.get("behaviours").and_then(|b| b.as_table_like()) {
        found.behaviours = behaviours.iter().filter(|(_, b)| b.is_table_like()).map(|(name, _)| name.to_owned()).collect();
    }
    let mut seen = BTreeSet::new();
    let mut strings = Vec::new();
    strings_in(doc.as_item(), &mut strings);
    for s in strings {
        if is_reference(&s, &exists) && seen.insert(s.clone()) {
            found.references.push(s);
        }
    }
    Ok(found)
}

/// The kind of asset an output wired to a node of op `op` saves
/// (okami-asset's `OutputKind::of_op`, which this can't use, as the web
/// builds have no okami-asset; a test checks they agree).
pub fn kind_of_op(op: &str) -> &'static str {
    match op {
        "material" => "material",
        "particles" => "particles",
        "cube" | "quad" | "sphere" | "tube" | "tuft" | "pipe" | "ribbon" => "mesh",
        "brush_set" | "tileset" => "brushes",
        "entity" | "prefab" | "scene" | "combine" | "attach" | "place" | "repeat" | "scatter" | "on_points" | "on_lines"
        | "with_billboard" => "scene",
        // (Not saved themselves: the build says so.)
        "lines" | "numbered" | "curve" | "resample" => "scene",
        _ => "texture",
    }
}

/// What an output wired to `value` saves: the op of the node it names, in
/// `nodes`, or is; or another of `outputs`.
fn saved(value: &toml_edit::Item, nodes: Option<&dyn toml_edit::TableLike>, outputs: &dyn toml_edit::TableLike, depth: usize) -> &'static str {
    if depth > 16 {
        return "texture";
    }
    if let Some(table) = value.as_table_like() {
        return match (table.get("op").and_then(|op| op.as_str()), table.get("value")) {
            (Some(op), _) => kind_of_op(op),
            (None, Some(value)) => saved(value, nodes, outputs, depth + 1),
            (None, None) => "texture",
        };
    }
    let base = value.as_str().and_then(|name| name.split('.').next());
    match base.and_then(|base| nodes.and_then(|n| n.get(base)).or_else(|| outputs.get(base))) {
        Some(value) => saved(value, nodes, outputs, depth + 1),
        None => "texture",
    }
}

/// Whether `s` names another asset: a file of the content folder, or an
/// output of one (`file#gen.out`). `#gen.out` alone is the file's own.
fn is_reference(s: &str, exists: &impl Fn(&str) -> bool) -> bool {
    match s.split_once('#') {
        Some((file, part)) => !file.is_empty() && !part.is_empty() && exists(file),
        None => exists(s),
    }
}

/// Every string value under `item`, in file order.
fn strings_in(item: &toml_edit::Item, out: &mut Vec<String>) {
    match item {
        toml_edit::Item::Value(value) => strings_in_value(value, out),
        toml_edit::Item::Table(table) => table.iter().for_each(|(_, item)| strings_in(item, out)),
        toml_edit::Item::ArrayOfTables(tables) => {
            tables.iter().for_each(|t| t.iter().for_each(|(_, item)| strings_in(item, out)))
        }
        toml_edit::Item::None => {}
    }
}

fn strings_in_value(value: &toml_edit::Value, out: &mut Vec<String>) {
    match value {
        toml_edit::Value::String(s) => out.push(s.value().clone()),
        toml_edit::Value::Array(array) => array.iter().for_each(|v| strings_in_value(v, out)),
        toml_edit::Value::InlineTable(table) => table.iter().for_each(|(_, v)| strings_in_value(v, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The build decides what an output saves by its value's type; the
    /// browser says the same from the text alone.
    #[test]
    fn an_outputs_kind_is_as_the_build_says() {
        use okami_asset::graph::{OutputKind, ops::OPS};
        for op in OPS.iter().map(|op| op.name).chain(["material", "particles", "functions/x"]) {
            assert_eq!(kind_of_op(op), OutputKind::of_op(op).name(), "{op}");
        }
        let text = r##"
[generators.g.nodes]
ball = { op = "sphere", radius = 1.0 }
look = { op = "material", domain = "mesh", color = [1.0, 0.0, 0.0] }
lamp = { op = "entity", name = "lamp" }
grey = { op = "add", a = 0.1, b = 0.2 }
[generators.g.outputs]
mesh = "ball"
look = "look"
lamp = "lamp"
again = "lamps"
lamps = { op = "repeat", prefab = "lamp", count = 2, step = [1.0, 0.0, 0.0] }
grey = { value = "grey.x", srgb = false }
flat = 0.5
"##;
        let found = inside(text, |_| false).unwrap();
        let kinds: Vec<&str> = found.outputs.iter().map(|(_, kind)| kind.as_str()).collect();
        assert_eq!(kinds, ["mesh", "material", "scene", "scene", "scene", "texture", "texture"]);
    }

    const SCENE: &str = r##"
[[entity]]
name = "rock"
[entity.MeshDraw]
mesh = "#rock.mesh"
material = "textures.gen.toml#rock.material"

[[entity]]
[entity.PrefabInstance]
scene = "scenes/tree.scene.toml"

[generators.rock.nodes]
grain = { op = "sample", texture = "textures/checker.png", uv = "uv" }
again = { op = "sample", texture = "textures/checker.png", uv = "uv" }
[generators.rock.outputs.mesh]
value = { op = "sphere" }
[generators.rock.outputs.albedo]
value = "grain"
[generators.bare.outputs.thing]
value = 1.0
"##;

    #[test]
    fn a_scenes_outputs_and_what_it_names() {
        let files = ["textures.gen.toml", "scenes/tree.scene.toml", "textures/checker.png"];
        let found = inside(SCENE, |p| files.contains(&p)).unwrap();
        assert_eq!(
            found.outputs,
            [("rock.mesh".into(), "mesh".into()), ("rock.albedo".into(), "texture".into()), ("bare.thing".into(), "texture".into())]
        );
        assert_eq!(found.references, ["textures.gen.toml#rock.material", "scenes/tree.scene.toml", "textures/checker.png"]);
        // Only files that are there: "rock", "uv", "#rock.mesh" aren't.
        assert!(inside(SCENE, |_| false).unwrap().references.is_empty());
        assert!(inside("[[entity]\n", |_| true).is_err());
    }

    #[test]
    fn a_scenes_animations_machines_and_behaviours() {
        let text = r#"
[[animation]]
name = "spin"
[[track]]
animation = "spin"
entity = "a"
field = "Transform"
[[track]]
entity = "a"
field = "MeshDraw.color"
[[machine]]
name = "show"
[behaviours.door.nodes]
[behaviours.lamp]
"#;
        let found = inside(text, |_| false).unwrap();
        assert_eq!(found.animations, ["spin", "main"]);
        assert_eq!(found.parts(PartKind::Machine), ["show"]);
        assert_eq!(found.behaviours, ["door", "lamp"]);
        let path = part_path("scenes/a.scene.toml", PartKind::Behaviour, "door");
        assert_eq!(path, "scenes/a.scene.toml#behaviour:door");
        assert_eq!(split_part_path(&path), Some(("scenes/a.scene.toml", PartKind::Behaviour, "door")));
        assert_eq!(split_part_path("scenes/a.scene.toml#rock.mesh"), None);
    }
}
