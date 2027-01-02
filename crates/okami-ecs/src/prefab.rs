//! Scenes (docs/design/scenes.md): a TOML file of entities and their
//! components, loaded through content as an asset ([`Prefab`], data a
//! [`DynamicDelta`]), kept by the sim ([`PrefabUploader`], [`PrefabBackend`]),
//! and instantiated into a world: an entity with a [`PrefabInstance`] gets the
//! scene's entities as its children, made by database store
//! ([`Instantiate`], or a `PrefabInstance` set any other way).

use std::sync::Arc;

use okami_asset::{
    PoseClip, SoundClip,
    Asset, LoadRequest, Loaded, Release, Resource,
    import::{ContentError, Importer, LoadContext},
};
use okami_block::{Block, Inbox, Io, Out, Ports, Tag};
use serde::{Deserialize, Serialize};

use crate::{
    AssetStore, Component, ComponentRegistry, DynamicDelta, Entity, Name, Parent,
    MakeFn,
    animation::{Animator, AnimatorData, Group, TimedClip, TimedSound},
    behaviour::SetComponent,
    behaviour::{Behaviour, RunStart, SceneBehaviours},
};
use okami_behaviour::Graph;
use okami_animation::{Animation, ClipCue, Machines, SoundCue, Track, Tracks};

/// A scene as everyone sees it: its entities, in file order, with their
/// names and parents (by index). Its data, the entities' components, is a
/// [`DynamicDelta`] ([`PrefabBackend`] keeps it in the sim).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Prefab {
    pub entities: Vec<PrefabEntity>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PrefabEntity {
    pub name: Option<String>,
    /// Its parent's index (`None`: a top entity of the scene:
    /// see [`PrefabInstance`]).
    pub parent: Option<usize>,
}

impl Prefab {
    /// The index of the entity named `name`.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.entities.iter().position(|e| e.name.as_deref() == Some(name))
    }
}

impl Asset for Prefab {
    type Data = DynamicDelta;
    const KIND: &'static str = "scene";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_ecs::prefab::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_ecs::prefab::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_ecs::prefab::release");
}

// ---- the file ------------------------------------------------------------------------

/// Scenes: `.scene.toml` files.
///
/// ```toml
/// [[entity]]
/// name = "ring"                   # optional; unique in the file
/// [entity.Transform]              # components, by registered name
/// translation = [0.0, 0.4, 0.0]
///
/// [[entity]]
/// name = "cube"
/// parent = "ring"                 # by name
/// [entity.MeshDraw]
/// mesh = "#cube.mesh"             # assets by path (here one of the scene's generators' outputs)
///
/// [[entity]]
/// [entity.PrefabInstance]                 # another scene, instantiated here
/// scene = "scenes/tree.scene.toml"
///
/// [[animation]]                   # tracks played together (okami_animation::Animation)
/// name = "turn"
/// loop = true
///
/// [[track]]                       # a field of an entity's component, or its Transform, in an animation (okami_animation::Track)
/// animation = "turn"
/// entity = "ring"
/// field = "Transform"             # the parts its keys have; rotations slerp, so at most 180° a key
/// keys = [
///   { time = 0, rotation_degrees = [0, 0, 0], interpolation = "linear" },
///   { time = 2, rotation_degrees = [0, 180, 0], interpolation = "linear" },
///   { time = 4, rotation_degrees = [0, 360, 0] },
/// ]
///
/// [[sound]]                       # played when its animation gets to it (okami_animation::SoundCue)
/// animation = "turn"
/// time = 2
/// clip = "sounds/clunk.ogg"
///
/// [[clip]]                        # laid over a character's pose for a while (okami_animation::ClipCue)
/// animation = "turn"
/// entity = "person"
/// clip = "models/person.glb#anim.Wave"
/// time = 1
/// length = 1.5
///
/// [generators.cube.outputs.mesh]  # the scene's generators (okami_asset::graph): `#cube.mesh`
/// value = { op = "cube", size = 0.4 }
/// ```
///
/// Compiling checks the file's shape (names, parents, no cycles, tracks
/// naming its entities) and keeps its entities and tracks as TOML (its generators are built apart, to
/// `<scene>.gen`, by the generator importer); loading reads the components through the
/// [`ComponentRegistry`] (the global one), so a component unknown to the
/// running program fails the load, naming the entity.
pub struct PrefabImporter;

/// Nothing to set: the file says everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PrefabParams {}

/// One `[[entity]]` of a file.
struct FileEntity {
    name: Option<String>,
    parent: Option<usize>,
    components: Vec<(String, toml::Value)>,
    /// The behaviours it runs (`[entity.Behaviour]`), in order.
    behaviours: Vec<FileRun>,
}

/// One behaviour an entity runs: its graph's name, and the variables it
/// starts with its own values of (each checked against the graph later).
struct FileRun {
    graph: String,
    values: Vec<(String, toml::Value)>,
}

/// An entity's `[entity.Behaviour]`: `run = [{ graph = "<name>", <variable>
/// = <value>, … }, …]`, or one behaviour written as the table itself
/// (`graph = "<name>"`, its variables' values beside it), or nothing yet.
fn read_runs(table: &toml::Table, here: &str) -> Result<Vec<FileRun>, ContentError> {
    let one = |item: &toml::Table, at: &str| -> Result<FileRun, ContentError> {
        let graph = match item.get("graph") {
            Some(toml::Value::String(graph)) => graph.clone(),
            _ => return Err(invalid(format!("{at} has `graph`, a behaviour's name"))),
        };
        let values = item.iter().filter(|(k, _)| *k != "graph").map(|(k, v)| (k.clone(), v.clone())).collect();
        Ok(FileRun { graph, values })
    };
    match table.get("run") {
        Some(toml::Value::Array(items)) if table.len() == 1 => items
            .iter()
            .enumerate()
            .map(|(n, item)| {
                let at = format!("{here}: [entity.Behaviour]'s behaviour {}", n + 1);
                let toml::Value::Table(item) = item else {
                    return Err(invalid(format!("{at}: write it as {{ graph = \"<name>\" }}")));
                };
                one(item, &at)
            })
            .collect(),
        Some(_) => Err(invalid(format!("{here}: [entity.Behaviour] has `run`, a list of {{ graph = \"<name>\" }}, and nothing else"))),
        None if table.is_empty() => Ok(Vec::new()),
        None => Ok(vec![one(table, &format!("{here}: [entity.Behaviour]"))?]),
    }
}

fn invalid(message: impl Into<String>) -> ContentError {
    ContentError::Invalid(message.into())
}

/// One `[[track]]` of a file, checked: the index of the entity it animates.
struct FileTrack {
    track: Track,
    entity: usize,
}

/// A file's animations, their tracks and sounds, and its state machines.
#[derive(Default)]
struct FileAnimations {
    animations: Vec<Animation>,
    tracks: Vec<FileTrack>,
    sounds: Vec<SoundCue>,
    /// Each with its entity (an index into the file's).
    poses: Vec<(ClipCue, usize)>,
    machines: Machines,
}

impl FileAnimations {
    /// The animations as they play: with those only tracks, sounds or clips name.
    fn clips(&self) -> Vec<okami_animation::Clip> {
        let tracks = self.tracks.iter().map(|t| t.track.clone()).collect();
        Tracks { timeline: None, animations: self.animations.clone(), tracks, sounds: self.sounds.clone(), poses: self.poses.iter().map(|(cue, _)| cue.clone()).collect() }.clips()
    }
}

/// A file's behaviours (`[behaviours.<name>]`), in name order.
type FileBehaviours = Vec<(String, Graph)>;

/// The file's entities, tracks and behaviours, checked, and the file's text
/// without anything else (its generators, built by the generator importer).
fn read(bytes: &[u8]) -> Result<FileScene, ContentError> {
    let text = std::str::from_utf8(bytes).map_err(|err| invalid(format!("not UTF-8: {err}")))?;
    read_table(toml::from_str(text).map_err(|err| invalid(err.message()))?)
}

/// What a scene file says ([`read`]): its own tables, entities, animations and behaviours.
type FileScene = (toml::Table, Vec<FileEntity>, FileAnimations, FileBehaviours);

/// [`read`], of a file parsed already.
fn read_table(mut table: toml::Table) -> Result<FileScene, ContentError> {
    // A scene's own tables (shared with the generator file's reader, which skips them).
    let own = okami_asset::graph::GeneratorFile::SCENE_KEYS;
    if let Some(key) = table.keys().find(|k| !own.contains(&k.as_str()) && !matches!(k.as_str(), "generators" | "parameters")) {
        return Err(invalid(format!(
            "`{key}`: a scene file has [[entity]], [[animation]], [[track]], [[sound]], [[machine]], [[state]] and [[transition]] tables, a [timeline], [behaviours], and its generators' [generators] and [parameters]"
        )));
    }
    // The timeline's frame rate is the editor's (checked, not kept).
    table.retain(|k, _| own.contains(&k));
    let list = match table.get("entity") {
        None => &Vec::new(),
        Some(toml::Value::Array(list)) => list,
        Some(_) => return Err(invalid("`entity`: write each as [[entity]]")),
    };

    let label = |i: usize, name: Option<&str>| match name {
        Some(name) => format!("entity `{name}`"),
        None => format!("entity {}", i + 1),
    };
    // Names first, so a parent may come later in the file.
    let mut names: Vec<Option<String>> = Vec::new();
    for (i, entry) in list.iter().enumerate() {
        let toml::Value::Table(entry) = entry else { return Err(invalid(format!("entity {}: not a table", i + 1))) };
        let name = match entry.get("name") {
            None => None,
            Some(toml::Value::String(name)) => Some(name.clone()),
            Some(_) => return Err(invalid(format!("entity {}: `name` is a string", i + 1))),
        };
        if name.is_some() && names.contains(&name) {
            return Err(invalid(format!("{}: the name is taken", label(i, name.as_deref()))));
        }
        names.push(name);
    }

    let mut entities = Vec::new();
    for (i, entry) in list.iter().enumerate() {
        let entry = entry.as_table().expect("checked above");
        let here = label(i, names[i].as_deref());
        let parent = match entry.get("parent") {
            None => None,
            Some(toml::Value::String(parent)) => {
                let found = names.iter().position(|n| n.as_deref() == Some(parent.as_str()));
                Some(found.ok_or_else(|| invalid(format!("{here}: no entity is named `{parent}`")))?)
            }
            Some(_) => return Err(invalid(format!("{here}: `parent` is an entity's name"))),
        };
        let mut components = Vec::new();
        let mut behaviours = Vec::new();
        for (key, value) in entry.iter().filter(|(k, _)| *k != "name" && *k != "parent") {
            if !value.is_table() {
                return Err(invalid(format!("{here}: `{key}` isn't a component (write it as [entity.{key}])")));
            }
            if key == "Behaviour" {
                // Not a registered component: it names a graph of this file.
                behaviours = read_runs(value.as_table().expect("checked above"), &here)?;
                continue;
            }
            components.push((key.clone(), value.clone()));
        }
        entities.push(FileEntity { name: names[i].clone(), parent, components, behaviours });
    }

    // No cycles: from each entity, its parents run out.
    for (i, start) in entities.iter().enumerate() {
        let mut at = start.parent;
        for _ in 0..entities.len() {
            match at {
                Some(p) if p == i => {
                    return Err(invalid(format!("{}: it is its own ancestor", label(i, start.name.as_deref()))));
                }
                Some(p) => at = entities[p].parent,
                None => break,
            }
        }
    }
    let animations = read_animations(&table, &entities)?;
    let behaviours = read_behaviours(&table, &entities, &animations)?;
    table.remove("timeline");
    Ok((table, entities, animations, behaviours))
}

/// The file's `[behaviours.<name>]` tables, each read and checked against
/// the file: the entities it names, the animations it plays, the machines
/// and triggers it fires; and every entity's `Behaviour` naming one.
fn read_behaviours(
    table: &toml::Table,
    entities: &[FileEntity],
    animations: &FileAnimations,
) -> Result<FileBehaviours, ContentError> {
    let empty = toml::Table::new();
    let list = match table.get("behaviours") {
        None => &empty,
        Some(toml::Value::Table(list)) => list,
        Some(_) => return Err(invalid("`behaviours`: write each as [behaviours.<name>]")),
    };
    let (clips, machines) = (animations.clips(), &animations.machines);
    let mut out = Vec::new();
    for (name, value) in list {
        let here = format!("behaviour `{name}`");
        let toml::Value::Table(value) = value else { return Err(invalid(format!("{here}: write it as [behaviours.{name}]"))) };
        // A game's own blocks may be unknown here: said when it's loaded.
        let graph = Graph::read_open(value).map_err(|err| invalid(format!("{here}: {err}")))?;
        for entity in graph.names_used() {
            if !entities.iter().any(|e| e.name.as_deref() == Some(entity)) {
                return Err(invalid(format!("{here}: no entity is named `{entity}`")));
            }
        }
        let (played, fired) = graph.animations_used();
        for animation in played {
            if !clips.iter().any(|c| c.animation.name == animation) {
                return Err(invalid(format!("{here}: no animation is named `{animation}`")));
            }
        }
        for (machine, trigger) in fired {
            if !machines.machines.iter().any(|m| m.name == machine) {
                return Err(invalid(format!("{here}: no state machine is named `{machine}`")));
            }
            if !machines.transitions.iter().any(|t| t.machine == machine && t.trigger.as_deref() == Some(trigger)) {
                return Err(invalid(format!("{here}: no transition of `{machine}` waits for `{trigger}`")));
            }
        }
        for (machine, state) in graph.states_used() {
            if !machines.machines.iter().any(|m| m.name == machine) {
                return Err(invalid(format!("{here}: no state machine is named `{machine}`")));
            }
            if !machines.states.iter().any(|s| s.machine == machine && s.name == state) {
                return Err(invalid(format!("{here}: `{machine}` has no state `{state}`")));
            }
        }
        out.push((name.clone(), graph));
    }
    for (i, entity) in entities.iter().enumerate() {
        let who = entity.name.as_ref().map_or(format!("entity {}", i + 1), |n| format!("entity `{n}`"));
        for run in &entity.behaviours {
            let graph = &run.graph;
            let Some((_, read)) = out.iter().find(|(name, _)| name == graph) else {
                return Err(invalid(format!("{who}: no behaviour is named `{graph}` ([behaviours.{graph}])")));
            };
            run_values(read, run).map_err(|err| invalid(format!("{who}, behaviour `{graph}`: {err}")))?;
        }
    }
    Ok(out)
}

/// The variables `run` starts with its own values of, as indices into
/// `graph`'s: each must be one of its variables, of the same kind (a number
/// for a number…).
fn run_values(graph: &Graph, run: &FileRun) -> Result<Vec<(usize, okami_behaviour::Value<()>)>, String> {
    run.values
        .iter()
        .map(|(name, value)| {
            let Some(i) = graph.variables().iter().position(|(n, _)| n == name) else {
                return Err(format!("it has no variable `{name}`"));
            };
            let start = &graph.variables()[i].1;
            match okami_behaviour::Value::from_toml(value) {
                Some(v) if std::mem::discriminant(&v) == std::mem::discriminant(start) => Ok((i, v)),
                // A variable with no starting value (only its nodes name it): any.
                Some(v) if matches!(start, okami_behaviour::Value::None) => Ok((i, v)),
                _ => {
                    use okami_behaviour::Value as V;
                    let kind = match start {
                        V::Bool(_) => "true or false",
                        V::Number(_) => "a number",
                        V::Vec3(_) => "3 numbers",
                        V::Vec4(_) => "4 numbers",
                        V::Text(_) => "text",
                        _ => "its variable's kind",
                    };
                    Err(format!("`{name}` is {kind}"))
                }
            }
        })
        .collect()
}

/// The file's `[[animation]]` tables and `[timeline]`, its `[[track]]` tables,
/// each naming one of `entities`, its `[[sound]]` tables and its state
/// machines, all checked.
fn read_animations(table: &toml::Table, entities: &[FileEntity]) -> Result<FileAnimations, ContentError> {
    let only = |keys: &[&str]| {
        let there = keys.iter().filter_map(|&key| Some((key.to_owned(), table.get(key)?.clone())));
        toml::Value::Table(there.collect())
    };
    let bad = |err: toml::de::Error| invalid(err.message());
    let settings: Tracks = only(&["animation", "timeline"]).try_into().map_err(bad)?;
    settings.check().map_err(invalid)?;
    let machines: Machines = only(&["machine", "state", "transition"]).try_into().map_err(bad)?;
    let list = |key: &str| match table.get(key) {
        None => Ok(&[][..]),
        Some(toml::Value::Array(list)) => Ok(&list[..]),
        Some(_) => Err(invalid(format!("`{key}`: write each as [[{key}]]"))),
    };
    let mut tracks = Vec::new();
    for (i, value) in list("track")?.iter().enumerate() {
        let track: Track =
            value.clone().try_into().map_err(|err: toml::de::Error| invalid(format!("track {}: {}", i + 1, err.message())))?;
        let here = format!("track {} ({})", i + 1, track.label());
        track.check().map_err(|err| invalid(format!("{here}: {err}")))?;
        let entity = entities
            .iter()
            .position(|e| e.name.as_deref() == Some(track.entity.as_str()))
            .ok_or_else(|| invalid(format!("{here}: no entity is named `{}`", track.entity)))?;
        tracks.push(FileTrack { track, entity });
    }
    let mut sounds = Vec::new();
    for (i, value) in list("sound")?.iter().enumerate() {
        let sound: SoundCue =
            value.clone().try_into().map_err(|err: toml::de::Error| invalid(format!("sound {}: {}", i + 1, err.message())))?;
        sound.check().map_err(|err| invalid(format!("sound {} ({}): {err}", i + 1, sound.label())))?;
        sounds.push(sound);
    }
    let mut poses = Vec::new();
    for (i, value) in list("clip")?.iter().enumerate() {
        let cue: ClipCue =
            value.clone().try_into().map_err(|err: toml::de::Error| invalid(format!("clip {}: {}", i + 1, err.message())))?;
        let here = format!("clip {} ({})", i + 1, cue.label());
        cue.check().map_err(|err| invalid(format!("{here}: {err}")))?;
        let entity = entities
            .iter()
            .position(|e| e.name.as_deref() == Some(cue.entity.as_str()))
            .ok_or_else(|| invalid(format!("{here}: no entity is named `{}`", cue.entity)))?;
        poses.push((cue, entity));
    }
    let animations = FileAnimations { animations: settings.animations, tracks, sounds, poses, machines };
    animations.machines.check(&animations.clips()).map_err(invalid)?;
    Ok(animations)
}

impl Importer for PrefabImporter {
    type Params = PrefabParams;
    type Asset = Prefab;

    const KIND: &'static str = "scene";
    const CONFIG: &'static str = "scenes.toml";
    const EXTENSIONS: &'static [&'static str] = okami_asset::import::SCENE_EXTENSIONS;
    const OUTPUT: &'static str = "scene";
    const VERSION: u32 = 1;

    fn compile(source: &[u8], _params: &PrefabParams) -> Result<Vec<u8>, ContentError> {
        let (table, ..) = read(source)?;
        Ok(toml::to_string(&table).map_err(|err| invalid(err.to_string()))?.into_bytes())
    }

    fn load(compiled: &[u8], cx: &LoadContext) -> Result<(Prefab, DynamicDelta), ContentError> {
        load_scene(read(compiled)?, cx, false).map(|(scene, delta, _)| (scene, delta))
    }
}

impl PrefabImporter {
    /// [`load`](Importer::load), skipping the components the running
    /// program doesn't know (a game's, in a tool that has only the
    /// engine's: thumbnails); their names, in file order, without repeats.
    pub fn load_known(compiled: &[u8], cx: &LoadContext) -> Result<(Prefab, DynamicDelta, Vec<String>), ContentError> {
        load_scene(read(compiled)?, cx, true)
    }

    /// [`load`](Importer::load), of a scene that's no text (the scene
    /// editor's, being edited): the table a file of it would parse to.
    pub fn load_table(scene: toml::Table, cx: &LoadContext) -> Result<(Prefab, DynamicDelta), ContentError> {
        load_scene(read_table(scene)?, cx, false).map(|(scene, delta, _)| (scene, delta))
    }
}

/// A compiled scene, loaded; with `skip_unknown`, components nobody
/// registered skipped (named) rather than failing it.
fn load_scene((_, file, animations, behaviours): FileScene, cx: &LoadContext, skip_unknown: bool) -> Result<(Prefab, DynamicDelta, Vec<String>), ContentError> {
    {
        let mut skipped: Vec<String> = Vec::new();
        let mut delta = DynamicDelta::new();
        let ids: Vec<Entity> = file.iter().map(|_| delta.spawn()).collect();
        let registry = ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner());
        cx.enter(|| {
            for (entity, (&id, item)) in ids.iter().zip(&file).enumerate() {
                if let Some(name) = &item.name {
                    delta.set(id, Name::new(name.clone()));
                }
                if let Some(parent) = item.parent {
                    delta.set(id, Parent::new(ids[parent]));
                }
                for (component, value) in &item.components {
                    if skip_unknown && !registry.contains(component) {
                        if !skipped.contains(component) {
                            skipped.push(component.clone());
                        }
                        continue;
                    }
                    registry.set(&mut delta, id, component, value.clone()).map_err(|err| {
                        let who =
                            item.name.as_ref().map_or(format!("entity {}", entity + 1), |n| format!("entity `{n}`"));
                        invalid(format!("{who}: {err}"))
                    })?;
                }
            }
            Ok::<_, ContentError>(())
        })?;
        let load = (cx.clone(), LoadContext::current_within());
        if file.iter().any(|e| !e.behaviours.is_empty()) {
            if !skip_unknown {
                for (name, graph) in &behaviours {
                    if let Some((node, op)) = graph.unknown().first() {
                        return Err(invalid(format!("behaviour `{name}`: node `{node}`: no node does `{op}`")));
                    }
                    if let Some(signals) = okami_behaviour::declared_signals() {
                        let known: Vec<&str> = signals.iter().map(|s| s.name).collect();
                        graph.check_signals(&known).map_err(|err| invalid(format!("behaviour `{name}`: {err}")))?;
                    }
                    if let Some(words) = okami_behaviour::declared_game_enums() {
                        let known: Vec<(&str, &str)> = words.iter().map(|(what, word)| (*what, word.name)).collect();
                        graph.check_game_enums(&known).map_err(|err| invalid(format!("behaviour `{name}`: {err}")))?;
                    }
                    if let Some(err) = graph.tags_used().into_iter().find_map(|t| crate::check_tag(t).err()) {
                        return Err(invalid(format!("behaviour `{name}`: {err}")));
                    }
                    for (component, field) in graph.fields_set() {
                        if !registry.contains(component) {
                            return Err(invalid(format!("behaviour `{name}`: no component type is registered as `{component}`")));
                        }
                        if !registry.has_field(component, field) {
                            return Err(invalid(format!(
                                "behaviour `{name}`: `{component}` has no field `{field}` to set (or its type doesn't `#[derive(Component)]`)"
                            )));
                        }
                    }
                }
            }
            let sets = set_components(&behaviours, &file, &registry, &load);
            let scene = Arc::new(SceneBehaviours {
                graphs: behaviours,
                names: file.iter().map(|e| e.name.clone()).collect(),
                sets,
                load: Some(load.clone()),
            });
            for (i, entity) in file.iter().enumerate() {
                if entity.behaviours.is_empty() {
                    continue;
                }
                let runs: Vec<RunStart> = entity
                    .behaviours
                    .iter()
                    .map(|run| {
                        let graph = scene.graphs.iter().position(|(name, _)| *name == run.graph).expect("checked by read");
                        (graph, run_values(&scene.graphs[graph].1, run).expect("checked by read"))
                    })
                    .collect();
                delta.set(ids[i], Behaviour::new(scene.clone(), &runs, i, ids.clone()));
            }
        }
        if let Some(animator) = animator(&file, animations, &ids, &registry, skip_unknown, load)? {
            let id = delta.spawn();
            delta.set(id, Name::new("animation"));
            delta.set(id, animator);
        }
        // One top entity: the scene is that entity, wherever it's placed
        // (but for one placing another scene: an entity has one `PrefabInstance`).
        let mut tops = file.iter().enumerate().filter(|(_, e)| e.parent.is_none());
        if let (Some((top, entity)), None) = (tops.next(), tops.next())
            && !entity.components.iter().any(|(c, _)| c == "PrefabInstance")
        {
            delta.set_root(ids[top]);
        }
        let front =
            Prefab { entities: file.into_iter().map(|e| PrefabEntity { name: e.name, parent: e.parent }).collect() };
        Ok((front, delta, skipped))
    }
}

/// The components the scene's behaviours set fields of (those registered), and each entity's as the
/// file has it: read here, once, so that setting a field reads no TOML.
fn set_components(
    behaviours: &[(String, okami_behaviour::Graph)],
    file: &[FileEntity],
    registry: &ComponentRegistry,
    (cx, path): &(LoadContext, Option<String>),
) -> Vec<SetComponent> {
    let mut sets: Vec<SetComponent> = Vec::new();
    for (name, _) in behaviours.iter().flat_map(|(_, graph)| graph.fields_set()) {
        // (The sim sets a `Transform` itself.)
        if name == "Transform" || sets.iter().any(|set| set.name == name) {
            continue;
        }
        let (Some(component), Some(edit), Some(make)) = (registry.type_of(name), registry.editor(name), registry.maker(name)) else {
            continue; // a tool that knows only the engine's
        };
        let read = |value: toml::Value| cx.reenter(path.as_deref(), || make(value)).ok().map(Arc::from);
        let defaults = read(toml::Value::Table(toml::Table::new()));
        let of = |entity: &FileEntity| {
            let written = entity.components.iter().find(|(c, _)| c == name);
            written.and_then(|(_, value)| read(value.clone())).or_else(|| defaults.clone())
        };
        sets.push(SetComponent { name: name.into(), component, edit, bases: file.iter().map(of).collect(), said: Default::default() });
    }
    sets
}

/// An animated component: the entity it's on, its registered name, what reads it, and its tracks (each the
/// field it sets).
type Tracked = (usize, String, MakeFn, Vec<(usize, Option<String>)>);

/// The scene's animations as an [`Animator`] for its entities `ids`
/// (`None`: it has no tracks, sounds, clips nor state machines); each animated component read here, once, and
/// its tracks checked against it, and its sounds and clips asked for. With `skip_unknown`, tracks of components nobody
/// registered are left out, and the sounds and clips (nobody hears or sees them there).
fn animator(
    file: &[FileEntity],
    FileAnimations { animations, tracks, sounds, poses, machines }: FileAnimations,
    ids: &[Entity],
    registry: &ComponentRegistry,
    skip_unknown: bool,
    (cx, path): (LoadContext, Option<String>),
) -> Result<Option<Animator>, ContentError> {
    let mut kept: Vec<Track> = Vec::new();
    let mut groups: Vec<Tracked> = Vec::new();
    for FileTrack { track, entity } in tracks {
        let (component, field) = track.target().map(|(c, f)| (c.to_owned(), f.map(str::to_owned))).expect("checked by read");
        let Some(make) = registry.maker(&component) else {
            if skip_unknown {
                continue;
            }
            return Err(invalid(format!("track `{}`: no component type is registered as `{component}`", track.label())));
        };
        let index = kept.len();
        match groups.iter_mut().find(|(target, name, ..)| *target == entity && *name == component) {
            Some((.., tracks)) => tracks.push((index, field)),
            None => groups.push((entity, component, make, vec![(index, field)])),
        }
        kept.push(track);
    }
    // A machine animating nothing still runs: behaviours fire and ask it.
    if kept.is_empty() && sounds.is_empty() && poses.is_empty() && machines.machines.is_empty() {
        return Ok(None);
    }
    let file_tracks = Tracks { timeline: None, animations, tracks: kept, sounds, poses: poses.iter().map(|(cue, _)| cue.clone()).collect() };
    let mut clips = file_tracks.clips();
    let (mut sounds, mut timed) = (Vec::new(), Vec::new());
    if skip_unknown {
        clips.iter_mut().for_each(|clip| {
            clip.sounds.clear();
            clip.poses.clear();
        });
    } else {
        for (cue, target) in poses {
            let clip = cx.load::<PoseClip>(&cue.clip).map_err(|err| invalid(format!("clip `{}`: {err}", cue.label())))?;
            timed.push(Arc::new(TimedClip { cue, clip, target }));
        }
        for cue in file_tracks.sounds {
            let clip = cx.load::<SoundClip>(&cue.clip).map_err(|err| invalid(format!("sound `{}`: {err}", cue.label())))?;
            sounds.push(TimedSound::new(cue, clip));
        }
    }
    let mut clip_of = vec![0; file_tracks.tracks.len()];
    for (c, clip) in clips.iter().enumerate() {
        for &t in &clip.tracks {
            clip_of[t] = c;
        }
    }
    // Checked when read; built against the animations as they play here.
    let machines = machines.build(&clips).map_err(invalid)?;
    let mut owned = vec![false; clips.len()];
    for machine in &machines {
        let states = machine.states.iter().flat_map(|s| s.animations.iter().copied());
        for c in states.chain(machine.transitions.iter().filter_map(|t| t.animation.map(|(c, _)| c))) {
            owned[c] = true;
        }
    }
    // Each animated component is read here, once: playing sets fields of it.
    let read = |(target, component, make, tracks): Tracked| {
        let entity = &file[target];
        let table = entity.components.iter().find(|(name, _)| *name == component).and_then(|(_, value)| value.as_table().cloned());
        let read = || Group::read(target, component.clone(), table.unwrap_or_default(), make, tracks, &file_tracks.tracks);
        cx.reenter(path.as_deref(), read)
            .map_err(|err| invalid(format!("the tracks of `{}`'s {component}: {err}", entity.name.as_deref().unwrap_or("?"))))
    };
    let groups = groups.into_iter().map(read).collect::<Result<_, _>>()?;
    let data = AnimatorData { tracks: file_tracks.tracks, sounds, poses: timed, clips, clip_of, groups, machines, owned, of_file: true };
    Ok(Some(Animator::new(data, ids.to_vec())))
}

// ---- in a world ------------------------------------------------------------------------

/// An instance of a scene, once the scene's data is in the world ([`PrefabBackend`]). Database store does it, at the
/// end of the step the `PrefabInstance` is set, or of the step the data comes.
/// Holding it keeps the scene loaded.
///
/// - **A scene with one top entity is that entity:** the one with the
///   `PrefabInstance` becomes it. It keeps the components it has itself (its
///   `Transform`, its name: the placement's win, whole), gets the rest from
///   the scene, and its tags are both's. So its parent is whatever the
///   prefab was placed under, and its children are the top entity's.
/// - **A scene with several** (a level), one whose top entity has a
///   `PrefabInstance` itself, and a glTF file's: its top entities become children.
///
/// In a scene file, `[entity.PrefabInstance] prefab = "scenes/tree.scene.toml"`
/// nests one scene in another. Setting a `PrefabInstance` with another scene on
/// the same entity adds that scene's entities; it doesn't take the old
/// ones away.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Component)]
#[serde(deny_unknown_fields)]
pub struct PrefabInstance {
    pub prefab: Resource<Prefab>,
}

impl PrefabInstance {
    pub fn new(prefab: Resource<Prefab>) -> Self {
        Self { prefab }
    }
}


/// Where an entity of a scene instance came from: the scene's `[[entity]]`
/// `index` (file order; the scene's tracks' entity after them), of the
/// instance whose [`PrefabInstance`] is on `instance`. Put on by prefab expansion;
/// an entity a scene's root becomes (the entity with the `PrefabInstance` itself)
/// keeps the one it had, from the scene placing it. The scene editor finds
/// the file's entities by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrefabIndex {
    pub instance: Entity,
    pub index: u32,
}

impl Component for PrefabIndex {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.instance = map(self.instance);
    }
}

/// An entity whose [`PrefabInstance`] isn't expanded yet (kept by the world), and
/// how deep in nested scenes it is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Unexpanded {
    pub depth: u32,
}

impl Component for Unexpanded {}

/// Scenes nested deeper than this aren't expanded (a scene that holds
/// itself would never end).
pub const MAX_PREFAB_DEPTH: u32 = 32;

/// A scene's data in a world's asset section, by the scene's key: what
/// instances are made from. [`PrefabUploader`] keeps them.
#[derive(Debug, Clone)]
pub enum PrefabBackend {
    Loaded(Arc<DynamicDelta>),
    /// It failed to load: its instances stay empty.
    Failed(Arc<str>),
}

impl Component for PrefabBackend {}

/// Keeps the scenes that content loads (`.scene.toml` files), so the
/// world can make instances of them: a block in the Parallel phase of a
/// workstream with an ECS (the sim's).
///
/// - Each [`Loaded<Scene>`] mailed by content becomes a [`PrefabBackend`]
///   in the world's asset section, a failed load too (its instances stay
///   empty rather than the show stopping).
/// - Each [`Release<Scene>`] (nothing uses the scene any more) removes it.
///
/// An entity with a `PrefabInstance` naming a scene gets the scene's entities as
/// children once the scene is here (database store does that). It does
/// for scenes what `GpuUploader` does for the renderer's assets.
#[derive(Ports, Default)]
pub struct PrefabUploader {
    #[inbox(capacity = 64, requests = Prefab::LOADED)]
    pub loaded: Inbox<Loaded<Prefab>>,
    #[inbox(capacity = 64, requests = Prefab::RELEASE)]
    pub released: Inbox<Release<Prefab>>,
    #[output]
    pub backends: Out<AssetStore<PrefabBackend>>,
}

#[okami_block::block]
impl Block for PrefabUploader {
    fn process(&mut self, io: &Io) {
        let mut backends = io.write(self.backends);
        for loaded in io.receive(self.loaded) {
            let backend = match loaded.result {
                Ok(contents) => PrefabBackend::Loaded(contents.data),
                Err(err) => PrefabBackend::Failed(err),
            };
            backends.set(loaded.key, backend);
        }
        for release in io.receive(self.released) {
            backends.remove(release.key);
        }
    }
}
