//! A world written as a scene file ([`dump_world`]): to keep the state a
//! bug left the game in, and load it again to see the bug again.

use std::collections::{HashMap, HashSet};

use crate::{
    Children, ComponentRegistry, Entity, Name, Parent, World, animation::Animator, behaviour::Behaviour,
    prefab::Unexpanded,
};

/// A world as a `.scene.toml` ([`dump_world`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Dump {
    /// The file's text.
    pub text: String,
    /// What couldn't be written (a component its `Serialize` failed on,
    /// behaviours and animations, which live in the file they came from);
    /// also at the top of the text, as comments.
    pub warnings: Vec<String>,
}

/// Write `world` as a scene file: every entity `keep` takes, with every
/// registered component it has ([`ComponentRegistry::writers`]), as it is
/// now.
///
/// - **Flat:** entities made by a `PrefabInstance` are written themselves, and the
///   `PrefabInstance` is left out (loading the file would make them twice); one
///   whose scene wasn't there yet keeps its `PrefabInstance`. Components that make
///   entities of their own are left out for the same reason
///   ([`ComponentRegistry::set_generates`]).
/// - **The hierarchy by name:** each entity's `name` is its [`Name`]
///   (made unique: `wall`, `wall.2`, ...; `entity.<n>` without one), its
///   `parent` its parent's, if `keep` takes the parent (else it's a top
///   entity). Parents come before their children.
/// - An entity with nothing to write and no children written is left out.
/// - **Not written:** what isn't a registered component: transforms worked
///   out from others (`WorldTransform`), behaviours, animations and state
///   machines (they name the file they came from).
pub fn dump_world(world: &World, registry: &ComponentRegistry, keep: impl Fn(&World, Entity) -> bool) -> Dump {
    let kept: HashSet<Entity> = world.entities().filter(|&e| keep(world, e)).collect();
    let parent_of = |e: Entity| world.get::<Parent>(e).map(|p| p.get()).filter(|p| kept.contains(p));
    let children_of =
        |e: Entity| -> Vec<Entity> { world.get::<Children>(e).map(|c| c.iter().filter(|c| kept.contains(c)).collect()).unwrap_or_default() };

    // Parents first: depth first from the top entities, in the world's order.
    let mut order = Vec::new();
    let mut stack: Vec<Entity> = world.entities().filter(|e| kept.contains(e) && parent_of(*e).is_none()).collect();
    stack.reverse();
    while let Some(e) = stack.pop() {
        order.push(e);
        stack.extend(children_of(e).into_iter().rev());
    }

    let writers = registry.writers();
    let mut warnings = Vec::new();
    let mut tables: HashMap<Entity, toml::Table> = HashMap::new();
    for &e in &order {
        let expanded = world.get::<Unexpanded>(e).is_none();
        let mut table = toml::Table::new();
        for &(name, write) in &writers {
            if name == "PrefabInstance" && expanded {
                continue;
            }
            // Only that nobody's looking at the scene (a hidden tab's).
            if name == "Disabled" && world.get::<Parent>(e).is_none() {
                continue;
            }
            match write(world, e) {
                None => {}
                Some(Ok(value)) => {
                    table.insert(name.to_owned(), tidy(value));
                }
                Some(Err(err)) => warnings.push(format!("{}: `{name}` left out: {err}", label(world, e))),
            }
        }
        if world.get::<Behaviour>(e).is_some() {
            warnings.push(format!("{}: its behaviours left out", label(world, e)));
        }
        if world.get::<Animator>(e).is_some() {
            warnings.push(format!("{}: its animations left out", label(world, e)));
        }
        tables.insert(e, table);
    }

    // Left out: nothing written, nothing below written (children first).
    let mut written: HashSet<Entity> = HashSet::new();
    for &e in order.iter().rev() {
        if !tables[&e].is_empty() || children_of(e).iter().any(|c| written.contains(c)) {
            written.insert(e);
        }
    }

    let mut names: HashMap<Entity, String> = HashMap::new();
    let mut taken: HashSet<String> = HashSet::new();
    let mut entities = Vec::new();
    for (i, &e) in order.iter().filter(|e| written.contains(e)).enumerate() {
        let base = world.get::<Name>(e).map(|n| n.as_str().to_owned()).unwrap_or_else(|| format!("entity.{}", i + 1));
        let mut name = base.clone();
        let mut n = 1;
        while !taken.insert(name.clone()) {
            n += 1;
            name = format!("{base}.{n}");
        }
        let mut entry = toml::Table::new();
        entry.insert("name".into(), toml::Value::String(name.clone()));
        if let Some(parent) = parent_of(e).and_then(|p| names.get(&p)) {
            entry.insert("parent".into(), toml::Value::String(parent.clone()));
        }
        entry.extend(tables.remove(&e).unwrap_or_default());
        names.insert(e, name);
        entities.push(toml::Value::Table(entry));
    }

    let mut file = toml::Table::new();
    file.insert("entity".into(), toml::Value::Array(entities));
    let mut text = String::from("# A dump of a running world (okami_ecs::dump_world).\n");
    for warning in &warnings {
        text.push_str(&format!("# {}\n", warning.replace('\n', " ")));
    }
    text.push('\n');
    text.push_str(&toml::to_string(&file).unwrap_or_else(|err| format!("# not written: {err}\n")));
    Dump { text, warnings }
}

/// How an entity is called in a warning.
fn label(world: &World, e: Entity) -> String {
    match world.get::<Name>(e) {
        Some(name) => format!("entity `{}`", name.as_str()),
        None => format!("entity {e:?}"),
    }
}

/// Floats an `f32` held written as the `f32` (`0.3`, not
/// `0.30000001192092896`): read back as an `f32` it's the same number.
/// Others (an `f64` field's) stay exact.
fn tidy(value: toml::Value) -> toml::Value {
    match value {
        toml::Value::Float(f) if f.is_finite() && (f as f32) as f64 == f => {
            toml::Value::Float(format!("{}", f as f32).parse().unwrap_or(f))
        }
        toml::Value::Array(list) => toml::Value::Array(list.into_iter().map(tidy).collect()),
        toml::Value::Table(table) => toml::Value::Table(table.into_iter().map(|(k, v)| (k, tidy(v))).collect()),
        other => other,
    }
}
